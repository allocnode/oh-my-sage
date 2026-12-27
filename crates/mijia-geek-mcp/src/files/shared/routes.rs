//! Older servers omit the editor flags but may expose an independent native
//! route table. Keep inference separate from the editor and read receipts.
use super::{Error, HashMap, Result, Tools, Value, json};

// Same authenticated session guard as the private client's read-only workflow.
async fn identity(client: &dyn Tools) -> Option<String> {
    let value = client
        .call("mijia_status", json!({"verify":true}))
        .await
        .ok()?;
    if value["connected"] != true || value["responsive"] != true || value["truncated"] == true {
        return None;
    }
    value["hubKey"]
        .as_str()
        .filter(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
}

pub(super) struct Routes {
    hub: String,
    routes: HashMap<String, Value>,
}

impl Routes {
    pub(super) async fn snapshot(client: &dyn Tools) -> Option<Self> {
        let hub = identity(client).await?;
        let data = client
            .call("mijia_get_data_sources", json!({}))
            .await
            .ok()?;
        let native = &data["nativeHub"];
        let rows = data["devices"].as_array()?;
        let expected = native["expectedSubscriptions"].as_u64()?;
        if data["hubTransport"] != "native_mips"
            || data["hubConnected"] != true
            || data["providerAvailable"] != true
            || data["cloudReads"] != false
            || data["truncated"] == true
            || data.get("hubKey").is_some_and(|v| v != &hub)
            || data["count"].as_u64()? != rows.len() as u64
            || native["connection"] != "ready"
            || native["subscriptionsVerified"] != true
            || native["signalSubscriptions"].as_u64()? != expected
            || data["subscriptions"].as_u64()? != expected
        {
            return None;
        }
        let mut routes = HashMap::new();
        for row in rows {
            let did = row["did"].as_str().filter(|id| !id.is_empty())?;
            if routes.insert(did.to_owned(), row.clone()).is_some() {
                return None;
            }
        }
        Some(Self { hub, routes })
    }

    // A lost status capability drops hints. A confirmed identity switch
    // invalidates a scan spanning two homes.
    pub(super) async fn annotate(self, client: &dyn Tools, devices: &mut [Value]) -> Result<()> {
        let Some(hub) = identity(client).await else {
            return Ok(());
        };
        if self.hub != hub {
            return Err(Error::Replaced);
        }
        for device in devices {
            if let Some(hint) = self.hint(device) {
                for item in device["evidence"]["items"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    if let Some(local) = item["local"].as_object_mut() {
                        local.extend(hint.clone());
                    }
                }
            }
        }
        Ok(())
    }

    fn hint(&self, device: &Value) -> Option<serde_json::Map<String, Value>> {
        let row = self.routes.get(device["did"].as_str()?)?;
        let model = device["model"].as_str().filter(|s| !s.is_empty())?;
        let reasons = device["geek"]["reasons"].as_array()?;
        let missing = |flag: &str| reasons.iter().any(|v| v == flag);
        if device["online"] != true
            || row["online"] != true
            || row["model"] != model
            || row["route"] != "hub"
            || row["hubRead"] != true
            || missing("no_spec_access")
            || !(missing("access_unknown") || missing("push_unknown"))
        {
            return None;
        }
        let mut hint = serde_json::Map::new();
        hint.insert("routeSource".to_owned(), json!("inferred_native_mips"));
        hint.insert("hubRead".to_owned(), json!(true));
        hint.insert("subscriptionsVerified".to_owned(), json!(true));
        if missing("push_unknown")
            && let Some(push) = row["hubPush"].as_bool()
        {
            hint.insert("hubPush".to_owned(), json!(push));
        }
        Some(hint)
    }
}
