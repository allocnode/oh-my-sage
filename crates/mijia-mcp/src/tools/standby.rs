//! Only local device tools may use this roster. It cannot impersonate a
//! logged-in Geek session or provide access to rules, variables or cameras.
use super::{
    Arc, Connected, Duration, Error, Models, Mutex, Operations, Reader, Result, Value, json,
};
use mijia_service::ports::{
    Document, Hub, HubIdentity, HubReader, Lease, Operation, ReadMethod, WriteMethod,
};

#[derive(Default)]
pub(super) struct Native {
    standby: Mutex<Option<Arc<Connected>>>,
    pub(super) climate: tokio::sync::RwLock<()>,
    pub(super) actions: tokio::sync::Mutex<()>,
}
struct DiskModels(Arc<dyn Models>);
impl Models for DiskModels {
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        self.0.cached(urn)
    }
}
struct Directory {
    reader: Arc<dyn Reader>,
    devices: Value,
}
impl HubReader for Directory {
    fn read(&self, method: ReadMethod, _params: Value, _timeout: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            if method != ReadMethod::GetDevList {
                return Err(Error::Disconnected);
            }
            let live = self.reader.fetch(json!({"op":"routes"})).await?;
            if live["connected"] != true || live["hubTransport"] != "native_mips" {
                return Err(Error::Disconnected);
            }
            let mut devices = json!({});
            for row in live["devices"]
                .as_array()
                .ok_or(Error::Protocol("native roster"))?
            {
                if let Some(key) = row["did"].as_str()
                    && let Some(raw) = self.devices.get(key)
                {
                    let mut d = raw.clone();
                    if row["model"].is_string()
                        && d["model"].is_string()
                        && d["model"] != row["model"]
                    {
                        continue;
                    }
                    if let Some(online) = row["online"].as_bool() {
                        d["online"] = json!(online)
                    }
                    devices[key] = d;
                }
            }
            Ok(json!({"devList":devices}))
        })
    }
}
impl Hub for Directory {
    fn identity(&self) -> Option<HubIdentity> {
        Some(self.reader.identity())
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(
        &self,
        _method: WriteMethod,
        _args: Value,
        _timeout: Duration,
    ) -> Operation<'_, Value> {
        Box::pin(async { Err(Error::NotSent("no offline Geek writes")) })
    }
}
fn sanitized(raw: &serde_json::Map<String, Value>) -> Result<Value> {
    if raw.is_empty() || raw.len() > 2048 {
        return Err(Error::Invalid("native roster size"));
    }
    let mut result = json!({});
    for (id, device) in raw {
        if id.is_empty() || id.len() > 256 || !device.is_object() {
            return Err(Error::Invalid("native roster"));
        }
        let mut row = json!({});
        for key in ["name", "roomName", "urn", "model", "modelName", "roomId"] {
            if let Some(s) = device[key].as_str().filter(|s| s.len() <= 1024) {
                row[key] = json!(s)
            }
        }
        result[id] = row;
    }
    Ok(result)
}
fn restore(record: &Value, id: HubIdentity) -> Result<Value> {
    if record["version"] != 1 || record["hub"] != json!(id) {
        return Err(Error::Disconnected);
    }
    sanitized(record["devices"].as_object().ok_or(Error::Disconnected)?)
}
impl Operations {
    pub(super) fn native_allowed(&self, reader: &dyn Reader) -> Result<()> {
        if self.connections.automatic_login() == Some("paused")
            || self
                .connections
                .active()
                .is_some_and(|s| s.hub.identity() != Some(reader.identity()))
        {
            return Err(Error::Conflict("native access paused or hub mismatch"));
        }
        Ok(())
    }
    pub(super) fn offline_session(&self, session: &Connected) -> bool {
        session.inventory.generation() == u64::MAX
    }
    pub(super) fn device_session(&self) -> Result<Arc<Connected>> {
        match self.connected() {
            Err(Error::Disconnected) => {
                let r = self
                    .reader
                    .as_deref()
                    .filter(|r| r.native_hub())
                    .ok_or(Error::Disconnected)?;
                self.native_allowed(r)?;
                self.native
                    .standby
                    .lock()
                    .map_err(|_| Error::Unavailable("native roster"))?
                    .clone()
                    .ok_or(Error::Disconnected)
            }
            result => result,
        }
    }
    pub(super) async fn watch_roster(self: Arc<Self>) {
        let Some(reader) = self.reader.clone().filter(|r| r.native_hub()) else {
            return;
        };
        let id = reader.identity();
        let mut saved = Value::Null;
        let install = |devices: &Value| {
            let lease = Lease {
                generation: u64::MAX,
                hub: Arc::new(Directory {
                    reader: reader.clone(),
                    devices: devices.clone(),
                }),
            };
            if let Ok(mut slot) = self.native.standby.lock() {
                *slot = Some(self.session_for(lease, Arc::new(DiskModels(self.models.clone()))))
            }
        };
        if let Ok(raw) = self.state.read(Document::LocalRoster).await
            && let Ok(devices) = restore(&raw, id)
        {
            install(&devices);
            saved = devices
        }
        let mut previous = None;
        let mut next_refresh = tokio::time::Instant::now();
        loop {
            let mut wait = 5;
            if let Ok(s) = self.connected()
                && s.inventory.lease().hub.identity() == Some(id)
            {
                let generation = s.inventory.generation();
                // Do not force a new hub read on every poll.
                if previous == Some(generation) && tokio::time::Instant::now() < next_refresh {
                    wait = 10
                } else if let Ok(raw) = s.inventory.devices(&[]).await
                    && let Ok(devices) = sanitized(&raw)
                    && self
                        .connected()
                        .is_ok_and(|current| Arc::ptr_eq(&s, &current))
                {
                    if saved != devices {
                        let doc = json!({"version":1,"hub":id,"devices":devices});
                        if self
                            .state
                            .update(
                                Document::LocalRoster,
                                Box::new(move |slot| {
                                    *slot = doc;
                                    Ok(Value::Null)
                                }),
                            )
                            .await
                            .is_ok()
                        {
                            install(&devices);
                            saved = devices.clone();
                        }
                    }
                    if saved == devices {
                        previous = Some(generation);
                        next_refresh = tokio::time::Instant::now() + Duration::from_secs(300);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cold_roster_drops_transient_and_private_data() {
        let record = json!({"version":1,"hub":HubIdentity([7;32]),"devices":{"1":{"name":"lamp","online":true,"token":"test","secret":56}}});
        assert_eq!(
            restore(&record, HubIdentity([7; 32])).unwrap(),
            json!({"1":{"name":"lamp"}})
        );
        assert!(restore(&record, HubIdentity([8; 32])).is_err());
    }
}
