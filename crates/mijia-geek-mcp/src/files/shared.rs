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
    read_evidence::{Source, error_code, outcome},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

mod routes;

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
    record_reads(&page, &did, &mut readable)?;
    // Older servers share a time budget across the whole device. Make one
    // bounded follow-up read for explicit budget failures only. An omitted
    // row, a timeout or an error for the entire device is not a retry hint.
    readable.retain(|item| item["local"]["read"] == "budget_exhausted");
    readable.truncate(32);
    if readable.is_empty() || page["devices"][0].get("error").is_some() {
        return Ok(());
    }
    let mut properties = Vec::with_capacity(readable.len());
    for item in &mut readable {
        properties.push(format!("{}/{}", item["siid"], item["piid"]));
        item["local"]["readRetried"] = json!(true);
    }
    if let Ok(page) = client
        .call(
            "mijia_get_properties",
            json!({
                "device":did,"properties":properties,"allowHa":false,"maxAgeSeconds":0
            }),
        )
        .await
    {
        record_reads(&page, &did, &mut readable)?;
    }
    Ok(())
}

fn record_reads(page: &Value, did: &str, readable: &mut [&mut Value]) -> Result<()> {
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
                .insert(address(row).ok_or_else(invalid)?, row)
                .is_some()
        {
            return Err(invalid());
        }
    }
    for item in readable {
        let status = if let Some(reason) = device.get("error") {
            error_code(reason)
        } else if let Some(row) = results.get(&address(item).ok_or_else(invalid)?) {
            outcome(Source::Shared, row, &item["spec"])
        } else {
            "missing"
        };
        item["local"]["read"] = json!(status);
    }
    Ok(())
}

impl Tools for Reader {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> Operation<'a, Value> {
        Box::pin(async move {
            if matches!(name, "mijia_get_devices" | "mijia_get_log") {
                return self.peer.call(name, args).await;
            }
            if name != "mijia_get_device" || args["evidence"] != true {
                return Err(invalid());
            }
            let ids = query::strings(&args["dids"])?;
            let routes = if args["local"] == true {
                routes::Routes::snapshot(self.peer.as_ref()).await
            } else {
                None
            };
            let lease = Lease {
                generation: 1,
                hub: Arc::new(SharedHub {
                    peer: self.peer.clone(),
                    ids: ids.clone(),
                }),
            };
            let inventory = Inventory::new(lease, Arc::new(WallClock), self.models.clone());
            let mut result =
                query::device_evidence(&inventory, &ids, &[], args["detail"] == "full").await?;
            if args["local"] == true {
                let devices = result["devices"].as_array_mut().ok_or_else(invalid)?;
                for device in &mut *devices {
                    attach_reads(self.peer.as_ref(), device).await?;
                }
                if let Some(routes) = routes {
                    routes.annotate(self.peer.as_ref(), devices).await?;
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
        checks: AtomicUsize,
        snapshots: AtomicUsize,
        routes: Option<Value>,
        switch: bool,
        budget: bool,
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
                    "mijia_status" => {
                        assert_eq!(args, json!({"verify":true}));
                        let second = self.checks.fetch_add(1, Ordering::Relaxed) > 0;
                        let key = if self.switch && second { "b" } else { "a" };
                        Ok(json!({"hubKey":key.repeat(64),"connected":true,"responsive":true}))
                    }
                    "mijia_get_data_sources" => {
                        assert_eq!(args, json!({}));
                        self.snapshots.fetch_add(1, Ordering::Relaxed);
                        self.routes.clone().ok_or(Error::Invalid("older catalog"))
                    }
                    "mijia_get_devices" => Ok(json!({"count":1,"devices":[{"did":"d"}]})),
                    "mijia_get_device" => {
                        assert_eq!(args["detail"], "full");
                        assert_eq!(args["response_format"], "json");
                        assert!(args.get("evidence").is_none() && args.get("local").is_none());
                        self.batches.fetch_add(1, Ordering::Relaxed);
                        let ids = args["dids"].as_array().unwrap();
                        assert!((1..=4).contains(&ids.len()));
                        let devices=ids.iter().map(|id|json!({"did":id,"found":true,"model":"fixture","online":true,"urn":"urn:test:camera"})).collect::<Vec<_>>();
                        Ok(json!({"count":devices.len(),"devices":devices}))
                    }
                    "mijia_get_graphs" => Ok(json!({"count":1,"graphs":[{"id":"g"}]})),
                    "mijia_get_log" => {
                        assert_eq!(args["graph"], "g");
                        assert_eq!(args["summary"], false);
                        assert_eq!(args["nodes"], json!(["a", "e", "p"]));
                        Ok(
                            json!({"total":2,"lines":"2026-03-02 00:00:00.000 p = success\n2026-03-02 00:00:00.001 a = private-fixture"}),
                        )
                    }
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
                        let read = self.reads.fetch_add(1, Ordering::Relaxed);
                        if self.budget && read > 0 {
                            assert_eq!(read, 1);
                            assert_eq!(
                                args,
                                json!({"device":did,"maxAgeSeconds":0,"allowHa":false,"properties":["10/1","10/2"]})
                            );
                            return Ok(json!({"count":1,"devices":[{"did":did,"properties":[
                                {"did":did,"siid":10,"piid":2,"error":"budget_exhausted"},
                                {"did":did,"siid":10,"piid":1,"value":"fixture","transport":"native_mips","source":"hub"}
                            ]}]}));
                        }
                        assert_eq!(
                            args,
                            json!({"device":did,"maxAgeSeconds":0,"allowHa":false,"allProperties":true})
                        );
                        if self.budget {
                            return Ok(json!({"count":1,"devices":[{"did":did,"properties":[
                                {"did":did,"siid":10,"piid":1,"error":"budget_exhausted"},
                                {"did":did,"siid":10,"piid":2,"error":"budget_exhausted"},
                                {"did":did,"siid":10,"piid":3,"error":"timeout"}
                            ]}]}));
                        }
                        Ok(json!({"count":1,"devices":[{"did":did,"properties":[
                            {"did":did,"siid":10,"piid":1,"value":"private-fixture","transport":"native_mips","source":"hub"},
                            {"did":did,"siid":10,"piid":2,"value":2,"transport":"ha_adapter","source":"hub"},
                            {"did":did,"siid":10,"piid":3,"error":"unsupported_format"},
                            {"did":did,"siid":7,"piid":1,"error":"private-fixture"}
                        ]}]}))
                    }
                    _ => panic!("unexpected request {name}"),
                }
            })
        }
    }

    #[tokio::test]
    async fn verification_distinguishes_card_kinds_and_leaves_device_reads_opt_in() {
        let server = Arc::new(OlderServer::default());
        let reader = Reader {
            peer: server.clone(),
            models: server.clone(),
        };
        let report = scan::run(&reader, &[], false, true, false, true)
            .await
            .unwrap();
        assert_eq!(server.reads.load(Ordering::Relaxed), 0);
        assert_eq!(report["verification"]["history"]["unavailable"], json!([]));
        let items = report["devices"][0]["evidence"]["items"]
            .as_array()
            .unwrap();
        let prop = items.iter().find(|p| p["piid"] == 2).unwrap();
        assert_eq!(prop["stored"][0]["activity"]["success"], 1);
        let act = items.iter().find(|p| p["aiid"] == 2).unwrap();
        assert!(act["stored"][0].get("activity").is_none());
        assert!(
            prop["validation"]["passed"]
                .as_array()
                .unwrap()
                .contains(&json!("deviceGet"))
        );
        assert!(!report.to_string().contains("private-fixture"));
    }

    #[tokio::test]
    async fn scan_shares_one_graph_pass_and_one_public_model_across_all_batches() {
        let server = Arc::new(OlderServer::default());
        let reader = Reader {
            peer: server.clone(),
            models: server.clone(),
        };
        let ids: Vec<_> = (0..65).map(|n| format!("fixture{n}")).collect();
        let result = scan::run(&reader, &ids, true, true, false, false)
            .await
            .unwrap();
        assert_eq!(result["count"], 65);
        assert_eq!(server.graphs.load(Ordering::Relaxed), 1);
        assert_eq!(server.batches.load(Ordering::Relaxed), 17);
        assert_eq!(server.reads.load(Ordering::Relaxed), 65);
        assert_eq!(server.snapshots.load(Ordering::Relaxed), 1);
        assert_eq!(server.models.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn shared_reads_require_explicit_opt_in_and_proven_local_source() {
        let server = Arc::new(OlderServer::default());
        let reader = Reader {
            peer: server.clone(),
            models: server.clone(),
        };
        let report = scan::run(&reader, &[], false, true, false, false)
            .await
            .unwrap();
        assert_eq!(server.reads.load(Ordering::Relaxed), 0);
        assert_eq!(server.checks.load(Ordering::Relaxed), 0);
        assert_eq!(server.snapshots.load(Ordering::Relaxed), 0);
        assert_eq!(report["summary"]["stored"], 3);
        assert_eq!(report["summary"]["unknown"], 5);
        assert_eq!(report["summary"]["eligible"], 0);
        assert_eq!(report["complete"], true);
        let report = scan::run(&reader, &[], true, true, true, false)
            .await
            .unwrap();
        assert_eq!(server.reads.load(Ordering::Relaxed), 1);
        assert_eq!(report["complete"], false);
        assert_eq!(
            report["reads"],
            json!({"received":1,"other_source":1,"unsupported_format":1,"provider_error":1})
        );
        assert_eq!(report["devices"][0]["reads"]["10/1"], "received");
        assert_eq!(report["devices"][0]["reads"]["10/2"], "other_source");
        assert_eq!(
            report["devices"][0]["evidence"]["items"][1]["local"]["read"],
            "received"
        );
        assert!(!report.to_string().contains("private-fixture"));
        assert_eq!(report["devices"][0]["reads"]["7/1"], "provider_error");
    }

    fn sources() -> Value {
        json!({"hubConnected":true,"hubTransport":"native_mips","providerAvailable":true,
            "cloudReads":false,"subscriptions":1,"nativeHub":{"subscriptionsVerified":true,
            "connection":"ready","signalSubscriptions":1,"expectedSubscriptions":1},
            "count":1,"devices":[{"did":"d","online":true,"model":"fixture","route":"hub","hubRead":true,"hubPush":true}]})
    }

    async fn inspect(server: OlderServer) -> Result<Value> {
        let server = Arc::new(server);
        let reader = Reader {
            peer: server.clone(),
            models: server,
        };
        reader
            .call(
                "mijia_get_device",
                json!({"evidence":true,"local":true,"dids":["d"]}),
            )
            .await
    }

    #[tokio::test]
    async fn only_budget_failures_are_retried_once_and_routes_stay_separate() {
        let page = inspect(OlderServer {
            routes: Some(sources()),
            budget: true,
            ..Default::default()
        })
        .await
        .unwrap();
        let items = &page["devices"][0]["evidence"]["items"];
        let local = &items[1]["local"];
        assert_eq!(local["read"], "received");
        assert_eq!(local["readRetried"], true);
        assert_eq!(items[2]["local"]["read"], "budget_exhausted");
        assert_eq!(items[3]["local"]["read"], "timeout");
        assert!(items[3]["local"].get("readRetried").is_none());
        assert_eq!(local["routeSource"], "inferred_native_mips");
        assert_eq!(local["hubRead"], true);
        assert_eq!(local["hubPush"], true);
        assert_eq!(items[1]["editor"], "unknown");
        assert_eq!(items[1]["cards"], json!([]));
        assert!(!page.to_string().contains(&"a".repeat(64)));
    }

    #[tokio::test]
    async fn ambiguous_routes_do_not_upgrade_the_report() {
        for (path, value) in [
            ("/hubTransport", json!("ha_adapter")),
            ("/nativeHub/subscriptionsVerified", json!(false)),
            ("/subscriptions", json!(0)),
            ("/cloudReads", json!(true)),
            ("/devices/0/route", json!("ha_cache")),
            ("/devices/0/hubRead", json!(false)),
            ("/devices/0/online", json!(false)),
            ("/devices/0/model", json!("other")),
            ("/devices/0/did", json!("other")),
        ] {
            let mut data = sources();
            *data.pointer_mut(path).unwrap() = value;
            let page = inspect(OlderServer {
                routes: Some(data),
                ..Default::default()
            })
            .await
            .unwrap();
            let local = &page["devices"][0]["evidence"]["items"][1]["local"];
            assert!(local.get("routeSource").is_none(), "{path}");
            assert_eq!(local["read"], "received");
        }
        let mut data = sources();
        data["devices"][0]
            .as_object_mut()
            .unwrap()
            .shift_remove("hubPush");
        let page = inspect(OlderServer {
            routes: Some(data),
            ..Default::default()
        })
        .await
        .unwrap();
        let local = &page["devices"][0]["evidence"]["items"][1]["local"];
        assert!(local.get("hubPush").is_none());
        assert_eq!(local["hubRead"], true);
        let replaced = inspect(OlderServer {
            routes: Some(sources()),
            switch: true,
            ..Default::default()
        })
        .await;
        assert!(matches!(replaced, Err(Error::Replaced)));
    }
}
