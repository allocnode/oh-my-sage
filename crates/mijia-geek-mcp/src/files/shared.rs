//! Opt-in scanner for an older MCP server. Reuse its authenticated read
//! tools and this build's editor projection, model cache and graph checks.
//! The adapter cannot write, log in, disconnect, or open an MQTT session.
use super::scan::invalid;
use mijia_gateway::miot::Miot;
use mijia_mcp::client::Tools;
use mijia_service::{
    Error, Result,
    inventory::Inventory,
    ports::{Hub, HubReader, Lease, Models, Operation, ReadMethod, WallClock, WriteMethod},
    query,
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

pub(super) struct Reader {
    peer: Arc<dyn Tools>,
    models: Arc<dyn Models>,
}

impl Reader {
    pub(super) fn new(peer: impl Tools + 'static) -> Result<Self> {
        let root = mijia_state::paths::state_directory()?;
        Ok(Self {
            peer: Arc::new(peer),
            models: Arc::new(Miot::new()?.with_cache(root)),
        })
    }
}

struct SharedHub {
    peer: Arc<dyn Tools>,
    ids: Vec<String>,
}

impl SharedHub {
    async fn devices(&self) -> Result<Value> {
        let mut list = serde_json::Map::new();
        for batch in self.ids.chunks(4) {
            let page = self
                .peer
                .call(
                    "mijia_get_device",
                    json!({
                        "dids":batch,"detail":"full","response_format":"json"
                    }),
                )
                .await?;
            let rows = page["devices"]
                .as_array()
                .filter(|r| r.len() == batch.len())
                .ok_or_else(invalid)?;
            if page["count"].as_u64() != Some(batch.len() as u64) || page["truncated"] == true {
                return Err(invalid());
            }
            for (id, row) in batch.iter().zip(rows) {
                if row["did"] != *id || !row["found"].is_boolean() {
                    return Err(invalid());
                }
                if row["found"] == false {
                    continue;
                }
                // A missing access/push flag is unknown, even for an online device.
                let mut device = json!({});
                for key in [
                    "name",
                    "roomName",
                    "model",
                    "modelName",
                    "urn",
                    "online",
                    "specV2Access",
                    "pushAvailable",
                ] {
                    if let Some(v) = row.get(key) {
                        device[key] = v.clone();
                    }
                }
                list.insert(id.clone(), device);
            }
        }
        Ok(json!({"devList":list}))
    }
}

impl HubReader for SharedHub {
    fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            match method {
                ReadMethod::GetDevList => self.devices().await,
                ReadMethod::GetGraphList => {
                    let mut page = self
                        .peer
                        .call("mijia_get_graphs", json!({"response_format":"json"}))
                        .await?;
                    let rows = page["graphs"].as_array().ok_or_else(invalid)?;
                    if page["count"].as_u64() != Some(rows.len() as u64)
                        || page["truncated"] == true
                    {
                        return Err(invalid());
                    }
                    Ok(page["graphs"].take())
                }
                ReadMethod::GetGraph => {
                    let mut page = self
                        .peer
                        .call(
                            "mijia_get_graph",
                            json!({
                                "id":params["id"],"detail":"full","response_format":"json"
                            }),
                        )
                        .await?;
                    if page["graph"]["id"] != params["id"] || page["truncated"] == true {
                        return Err(invalid());
                    }
                    Ok(page["graph"].take())
                }
                _ => Err(Error::Invalid("shared read request")),
            }
        })
    }
}

impl Hub for SharedHub {
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async { Err(Error::NotSent("read-only scan")) })
    }
}

fn outcome(row: &Value) -> &str {
    if let Some(reason) = row["error"].as_str() {
        reason
    } else if row["cached"] == true {
        "cached"
    } else if row["stale"] == true {
        "stale"
    } else if row["transport"] != "native_mips" || row["source"] != "hub" {
        "other_source"
    } else if row["value"].is_null() {
        "missing"
    } else {
        "received"
    }
}

async fn attach_reads(client: &dyn Tools, device: &mut Value) -> Result<()> {
    let did = device["did"].as_str().ok_or_else(invalid)?.to_owned();
    if device["found"] != true || device.get("specError").is_some() {
        return Ok(());
    }
    let items = device["evidence"]["items"]
        .as_array_mut()
        .ok_or_else(invalid)?;
    let mut readable = vec![];
    for item in items {
        item["local"] = json!({"transport":"shared_mcp"});
        if item["spec"]["access"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "read"))
        {
            readable.push(item);
        }
    }
    if readable.is_empty() {
        return Ok(());
    }
    let page = client
        .call(
            "mijia_get_properties",
            json!({
                "device":did,"allProperties":true,"allowHa":false,"maxAgeSeconds":0
            }),
        )
        .await?;
    let Some([device]) = page["devices"].as_array().map(Vec::as_slice) else {
        return Err(invalid());
    };
    if device["did"] != did || page["truncated"] == true {
        return Err(invalid());
    }
    let address = |row: &Value| -> Option<(u64, u64)> {
        Some((row["siid"].as_u64()?, row["piid"].as_u64()?))
    };
    let mut results = HashMap::new();
    for row in device["properties"].as_array().into_iter().flatten() {
        if row["did"] != did
            || results
                .insert(address(row).ok_or_else(invalid)?, outcome(row))
                .is_some()
        {
            return Err(invalid());
        }
    }
    for item in readable {
        let status = device["error"]
            .as_str()
            .or_else(|| results.get(&address(item)?).copied())
            .unwrap_or("missing");
        item["local"]["read"] = json!(status);
    }
    Ok(())
}

impl Tools for Reader {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> Operation<'a, Value> {
        Box::pin(async move {
            if name == "mijia_get_devices" {
                return self.peer.call(name, args).await;
            }
            if name != "mijia_get_device" || args["evidence"] != true {
                return Err(invalid());
            }
            let ids = query::strings(&args["dids"])?;
            let lease = Lease {
                generation: 1,
                hub: Arc::new(SharedHub {
                    peer: self.peer.clone(),
                    ids: ids.clone(),
                }),
            };
            let inventory = Inventory::new(lease, Arc::new(WallClock), self.models.clone());
            let mut result = query::device_evidence(&inventory, &ids, &[], false).await?;
            if args["local"] == true {
                for device in result["devices"].as_array_mut().ok_or_else(invalid)? {
                    attach_reads(self.peer.as_ref(), device).await?;
                }
            }
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::scan;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct OlderServer {
        reads: AtomicUsize,
        graphs: AtomicUsize,
        batches: AtomicUsize,
        models: AtomicUsize,
    }

    impl Models for OlderServer {
        fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
            Box::pin(async move {
                assert_eq!(urn, "urn:test:camera");
                self.models.fetch_add(1, Ordering::Relaxed);
                let fixture: Value = serde_json::from_str(include_str!(
                    "../../../../tests/fixtures/geek-evidence.json"
                ))
                .unwrap();
                Ok(Arc::new(fixture["spec"].clone()))
            })
        }
    }

    impl Tools for OlderServer {
        fn call<'a>(&'a self, name: &'a str, args: Value) -> Operation<'a, Value> {
            Box::pin(async move {
                match name {
                    "mijia_get_devices" => Ok(json!({"count":1,"devices":[{"did":"d"}]})),
                    "mijia_get_device" => {
                        assert_eq!(args["detail"], "full");
                        assert_eq!(args["response_format"], "json");
                        assert!(args.get("evidence").is_none() && args.get("local").is_none());
                        self.batches.fetch_add(1, Ordering::Relaxed);
                        let ids = args["dids"].as_array().unwrap();
                        assert!((1..=4).contains(&ids.len()));
                        let devices=ids.iter().map(|id|json!({"did":id,"found":true,"online":true,"urn":"urn:test:camera"})).collect::<Vec<_>>();
                        Ok(json!({"count":devices.len(),"devices":devices}))
                    }
                    "mijia_get_graphs" => Ok(json!({"count":1,"graphs":[{"id":"g"}]})),
                    "mijia_get_graph" => {
                        self.graphs.fetch_add(1, Ordering::Relaxed);
                        assert_eq!(args["id"], "g");
                        assert_eq!(args["detail"], "full");
                        let fixture: Value = serde_json::from_str(include_str!(
                            "../../../../tests/fixtures/geek-evidence.json"
                        ))
                        .unwrap();
                        Ok(json!({"graph":fixture["graphs"][0]}))
                    }
                    "mijia_get_properties" => {
                        let did = &args["device"];
                        assert_eq!(
                            args,
                            json!({"device":did,"maxAgeSeconds":0,"allowHa":false,"allProperties":true})
                        );
                        self.reads.fetch_add(1, Ordering::Relaxed);
                        Ok(json!({"count":1,"devices":[{"did":did,"properties":[
                            {"did":did,"siid":10,"piid":1,"value":"private-fixture","transport":"native_mips","source":"hub"},
                            {"did":did,"siid":10,"piid":2,"value":2,"transport":"ha_adapter","source":"hub"},
                            {"did":did,"siid":10,"piid":3,"error":"unsupported_format"}
                        ]}]}))
                    }
                    _ => panic!("unexpected request {name}"),
                }
            })
        }
    }

    #[tokio::test]
    async fn scan_shares_one_graph_pass_and_one_public_model_across_all_batches() {
        let server = Arc::new(OlderServer::default());
        let reader = Reader {
            peer: server.clone(),
            models: server.clone(),
        };
        let ids: Vec<_> = (0..65).map(|n| format!("fixture{n}")).collect();
        let result = scan::run(&reader, &ids, true, true, false).await.unwrap();
        assert_eq!(result["count"], 65);
        assert_eq!(server.graphs.load(Ordering::Relaxed), 1);
        assert_eq!(server.batches.load(Ordering::Relaxed), 17);
        assert_eq!(server.reads.load(Ordering::Relaxed), 65);
        assert_eq!(server.models.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn shared_reads_require_explicit_opt_in_and_proven_local_source() {
        let server = Arc::new(OlderServer::default());
        let reader = Reader {
            peer: server.clone(),
            models: server.clone(),
        };
        let report = scan::run(&reader, &[], false, true, false).await.unwrap();
        assert_eq!(server.reads.load(Ordering::Relaxed), 0);
        assert_eq!(report["summary"]["stored"], 3);
        assert_eq!(report["summary"]["unknown"], 5);
        assert_eq!(report["summary"]["eligible"], 0);
        assert_eq!(report["complete"], true);
        let report = scan::run(&reader, &[], true, true, true).await.unwrap();
        assert_eq!(server.reads.load(Ordering::Relaxed), 1);
        assert_eq!(report["complete"], false);
        assert_eq!(
            report["reads"],
            json!({"received":1,"other_source":1,"unsupported_format":1,"missing":1})
        );
        assert_eq!(report["devices"][0]["reads"]["10/1"], "received");
        assert_eq!(report["devices"][0]["reads"]["10/2"], "other_source");
        assert_eq!(
            report["devices"][0]["evidence"]["items"][1]["local"]["read"],
            "received"
        );
        assert!(!report.to_string().contains("private-fixture"));
        assert_eq!(
            outcome(&json!({"transport":"native_mips","source":"hub","value":false,"stale":true})),
            "stale"
        );
        assert_eq!(
            outcome(&json!({"transport":"native_mips","source":"hub","value":false,"cached":true})),
            "cached"
        );
    }
}
