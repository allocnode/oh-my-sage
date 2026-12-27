//! Synthetic peer: no network, real household, tokens or device operations.
#[allow(dead_code)]
mod support;
use mijia_mcp::tools::{Binding, LocalHub, Operations};
use mijia_service::ports::{Clock, HubIdentity, Operation, WallClock};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

struct Lan {
    home: u8,
    writes: AtomicUsize,
    changed: std::sync::atomic::AtomicBool,
    reported: std::sync::atomic::AtomicU64,
}
impl LocalHub for Lan {
    fn identity(&self) -> HubIdentity {
        HubIdentity([self.home; 32])
    }
    fn is_current(&self, epoch: &str) -> bool {
        epoch == "s" && !self.changed.load(Ordering::Relaxed)
    }
    fn fetch(&self, q: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            Ok(match q["op"].as_str().unwrap() {
                "routes" => {
                    json!({"devices":[{"did":"lamp","hubRead":true,"hubPush":true}],"subscriptionsVerified":true})
                }
                "events" => {
                    json!({"items":[{"did":"lamp","siid":2,"piid":1,"value":true,"observedAt":self.reported.load(Ordering::Relaxed)}],"cursor":".1","gap":false})
                }
                "signals" => json!({"items":[],"cursor":"s.0","gap":false}),
                "read" => {
                    assert_eq!(q["items"], json!([{"did":"lamp","siid":2,"piid":1}]));
                    json!({"items":[{"did":"lamp","siid":2,"piid":1,"source":"hub","value":true}]})
                }
                _ => panic!("unexpected operation"),
            })
        })
    }
    fn set(&self, addr: Value, value: Value, epoch: String) -> Operation<'_, Value> {
        assert_eq!(epoch, "s");
        assert_eq!(addr, json!({"did":"lamp","siid":2,"piid":1}));
        assert_eq!(value, true);
        self.writes.fetch_add(1, Ordering::Relaxed);
        Box::pin(async { Ok(json!({"status":"accepted"})) })
    }
}
async fn fixture(home: u8) -> (Arc<Operations>, Arc<support::Fake>, Arc<Lan>) {
    let (ops, fake) = support::isolated(true);
    let lan = Arc::new(Lan {
        home,
        writes: AtomicUsize::new(0),
        changed: Default::default(),
        reported: std::sync::atomic::AtomicU64::new(14),
    });
    let ops = Arc::new(Arc::into_inner(ops).unwrap().with_local(lan.clone()));
    let login = ops
        .invoke("mijia_auth", json!({"passcode":"0".repeat(6)}))
        .await;
    assert_ne!(login.is_error, Some(true));
    (ops, fake, lan)
}
#[tokio::test]
async fn local_is_opt_in_bound_to_the_same_hub_and_never_writes() {
    for home in [8, 7] {
        let (ops, fake, lan) = fixture(home).await;
        let name = "mijia_get_device";
        let bad = ops
            .invoke(name, json!({"dids":["lamp"],"local":true}))
            .await;
        assert_eq!(bad.is_error, Some(true));
        let result = ops
            .invoke(name, json!({"dids":["lamp"],"local":true,"evidence":true}))
            .await;
        if home == 8 {
            assert_eq!(result.is_error, Some(true))
        } else {
            assert_ne!(result.is_error, Some(true), "{result:?}");
            let data = result.structured_content.unwrap();
            let item = &data["devices"][0]["evidence"]["items"][0];
            assert_eq!(item["local"]["read"], "received");
            assert_eq!(item["local"]["lastReportAt"], 14);
            assert!(item["local"].get("value").is_none());
            assert_eq!(item["editor"], "unavailable");
        }
        assert_eq!(lan.writes.load(Ordering::Relaxed), 0);
        assert!(fake.writes().is_empty());
    }
}
#[tokio::test(start_paused = true)]
async fn fixed_binding_skips_initial_value_then_reads_back_once() {
    let (ops, fake, lan) = fixture(7).await;
    fake.bridge_slot("request", 1);
    fake.bridge_slot("ack", 0);
    let graph = ops
        .invoke("mijia_get_graph", json!({"id":"demo","detail":"full"}))
        .await
        .structured_content
        .unwrap();
    let v = json!([{"hub":"1","graph":"demo","hash":graph["hash"],"variable":"request","feedback":"ack",
        "did":"lamp","urn":"urn:test:light","siid":2,"piid":1,"value":true}]);
    let bindings: Vec<Binding> = serde_json::from_value(v).unwrap();
    Binding::validate_all(&bindings, "1").unwrap();
    let worker = tokio::spawn(ops.clone().run_bridge(bindings));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(lan.writes.load(Ordering::Relaxed), 0);
    // The bridge checks wall time independently of the scheduler.
    let baseline = WallClock.millis();
    while WallClock.millis() <= baseline {
        std::thread::sleep(Duration::from_millis(1));
    }
    fake.bridge_slot("request", WallClock.millis());
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(lan.writes.load(Ordering::Relaxed), 1);
    let feedback = ops
        .invoke(
            "mijia_get_variable_value",
            json!({"scope":"Rdemo","id":"ack"}),
        )
        .await;
    assert_eq!(feedback.structured_content.unwrap()["value"], 1);
    worker.abort();
}

#[tokio::test(start_paused = true)]
async fn incoming_report_requires_live_epoch_at_variable_dispatch() {
    for changed in [true, false] {
        let (ops, fake, lan) = fixture(7).await;
        fake.bridge_slot("sample", 0);
        let graph = ops
            .invoke("mijia_get_graph", json!({"id":"demo","detail":"full"}))
            .await
            .structured_content
            .unwrap();
        let v = json!([{"hub":"1","graph":"demo","hash":graph["hash"],"variable":"sample",
            "did":"lamp","urn":"urn:test:light","siid":2,"piid":1}]);
        let bindings: Vec<Binding> = serde_json::from_value(v).unwrap();
        Binding::validate_all(&bindings, "1").unwrap();
        let worker = tokio::spawn(ops.clone().run_bridge(bindings));
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(fake.writes().is_empty());
        std::thread::sleep(Duration::from_millis(3));
        lan.reported.store(WallClock.millis(), Ordering::Relaxed);
        lan.changed.store(changed, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(7)).await;
        let feedback = ops
            .invoke(
                "mijia_get_variable_value",
                json!({"scope":"Rdemo","id":"sample"}),
            )
            .await;
        assert_eq!(
            feedback.structured_content.unwrap()["value"],
            u8::from(!changed)
        );
        assert_eq!(fake.writes().len(), usize::from(!changed));
        worker.abort();
    }
}
