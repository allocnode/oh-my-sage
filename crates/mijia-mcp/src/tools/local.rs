//! Optional LAN evidence. The MCP surface cannot supply addresses to write,
//! change access grants or select a different home.
use super::{Arc, Connected, Error, Operations, Result, Value, json};
use mijia_service::ports::{HubIdentity, Operation};
use std::collections::HashMap;
mod bridge;
pub use bridge::Binding;

pub trait LocalHub: Send + Sync {
    fn identity(&self) -> HubIdentity;
    fn fetch(&self, request: Value) -> Operation<'_, Value>;
    fn set(&self, address: Value, value: Value, epoch: String) -> Operation<'_, Value>;
}

fn key(item: &Value, id: &str) -> Option<(String, u64, u64)> {
    Some((
        item["did"].as_str()?.to_owned(),
        item["siid"].as_u64()?,
        item[id].as_u64()?,
    ))
}

fn index(page: &Value, id: &str) -> HashMap<(String, u64, u64), Value> {
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((key(r, id)?, r.clone())))
        .collect()
}

impl Operations {
    pub fn with_local(mut self, local: Arc<dyn LocalHub>) -> Self {
        self.local = Some(local);
        self
    }
    fn pinned(&self, session: &Arc<Connected>) -> Result<&dyn LocalHub> {
        let hub = self
            .local
            .as_deref()
            .ok_or(Error::Unavailable("MIJIA_MIPS_IDENTITY_DIR"))?;
        if !Arc::ptr_eq(session, &self.connected()?)
            || session.inventory.lease().hub.identity() != Some(hub.identity())
        {
            return Err(Error::Replaced);
        }
        Ok(hub)
    }

    pub(super) async fn local_evidence(&self, args: &Value) -> Result<Value> {
        if args["evidence"] != true {
            return Err(Error::Invalid("local requires evidence=true"));
        }
        let session = self.connected()?;
        let local = self.pinned(&session)?;
        let mut query = args.clone();
        query["local"] = json!(false);
        let mut result = self.read("mijia_get_device", &query).await?;
        let (routes, events, signals) = tokio::try_join!(
            local.fetch(json!({"op":"routes"})),
            local.fetch(json!({"op":"events"})),
            local.fetch(json!({"op":"signals"}))
        )?;
        let events = index(&events, "piid");
        let signals = index(&signals, "eiid");
        let mut requests = vec![];
        let mut seen = std::collections::HashSet::new();
        for device in result["devices"].as_array_mut().into_iter().flatten() {
            let Some(did) = device["did"].as_str().map(str::to_owned) else {
                continue;
            };
            let route = routes["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["did"] == did);
            let can_read = route.is_some_and(|r| r["hubRead"] == true);
            let can_push = route.is_some_and(|r| r["hubPush"] == true);
            if device.get("evidence").is_none() {
                continue;
            }
            for item in device["evidence"]["items"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                let mut info = json!({"transport":"native_mips","hubRead":can_read,"hubPush":can_push,
                    "subscriptionsVerified":routes["subscriptionsVerified"],"certificateExpiresAt":routes["certificateExpiresAt"]});
                let Some(siid) = item["siid"].as_u64() else {
                    continue;
                };
                if let Some(piid) = item["piid"].as_u64() {
                    let key = (did.clone(), siid, piid);
                    if let Some(e) = events.get(&key) {
                        info["lastReportAt"] = e["observedAt"].clone();
                    }
                    if item["spec"]["access"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == "read"))
                    {
                        if !can_read {
                            info["read"] = json!("no_route");
                        } else if seen.insert(key) {
                            requests.push(json!({"did":did,"siid":siid,"piid":piid}));
                        }
                    }
                } else if let Some(eiid) = item["eiid"].as_u64()
                    && let Some(e) = signals.get(&(did.clone(), siid, eiid))
                {
                    info["lastEventAt"] = e["observedAt"].clone();
                }
                item["local"] = info;
            }
        }
        if requests.len() > 256 {
            return Err(Error::Invalid(
                "select fewer devices or services (256 reads)",
            ));
        }
        let mut rows = HashMap::new();
        for batch in requests.chunks(32) {
            self.pinned(&session)?;
            let page = local.fetch(json!({"op":"read","items":batch})).await?;
            rows.extend(index(&page, "piid"));
        }
        self.pinned(&session)?;
        for device in result["devices"].as_array_mut().into_iter().flatten() {
            if device.get("evidence").is_none() {
                continue;
            }
            let Some(did) = device["did"].as_str().map(str::to_owned) else {
                continue;
            };
            for item in device["evidence"]["items"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if let (Some(s), Some(p)) = (item["siid"].as_u64(), item["piid"].as_u64())
                    && let Some(r) = rows.get(&(did.clone(), s, p))
                {
                    item["local"]["read"] = if let Some(reason) = r.get("error") {
                        reason.clone()
                    } else if r["source"] == "hub" && !r["value"].is_null() {
                        match item["spec"]["format"].as_str() {
                            Some(format)
                                if mijia_rules::validation::valid_property_value(
                                    &r["value"],
                                    format,
                                ) =>
                            {
                                json!("received")
                            }
                            Some(format) if mijia_rules::validation::supported_format(format) => {
                                json!("value_type_mismatch")
                            }
                            _ => json!("format_unknown"),
                        }
                    } else {
                        json!("unconfirmed")
                    };
                    // Scans never expose raw household values.
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_keeps_namespace_and_device_boundaries() {
        let page = json!({"items":[{"did":"a","siid":10,"piid":2},{"did":"a","siid":10,"eiid":2},{"did":"b","siid":10,"piid":2}]});
        assert_eq!(index(&page, "piid").len(), 2);
        assert_eq!(index(&page, "eiid").len(), 1);
    }
}
