use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use mijia_service::{Error, inventory::Inventory, ports::*};
use serde_json::{Value, json};

#[derive(Default)]
struct Fake {
    now: AtomicU64,
    lists: AtomicU64,
    reads: AtomicU64,
    looked_up: Mutex<Vec<String>>,
    pause: tokio::sync::Notify,
    release: tokio::sync::Notify,
    pause_first: bool,
    mismatch_first: bool,
}

const MODEL: &str = "urn:miot-spec-v2:device:light:0000A001:fixture:1";
const MISSING: &str = "urn:miot-spec-v2:device:light:0000A001:missing:1";

impl Clock for Fake {
    fn millis(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }
}

impl HubReader for Fake {
    fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            match method {
                ReadMethod::GetDevList => {
                    self.lists.fetch_add(1, Ordering::Relaxed);
                    Ok(json!({"devList":{
                        "a":{"name":"Lamp","online":false,"urn":MODEL,"modelName":"  ","model":"example.light.v1"},
                        "b":{"name":"Other","online":1,"specV2Access":1,"pushAvailable":0,"urn":MODEL},
                        "c":{"name":"Unknown model","online":true,"urn":MISSING,"modelName":"Custom model"},
                        "d":{"name":"No URN","online":null,"urn":"","model":"example.other.v1"}
                    }}))
                }
                ReadMethod::GetGraphList => {
                    Ok(json!([{"id":"demo","userData":{"lastUpdateTime":1}},{"id":"bad"}]))
                }
                ReadMethod::GetGraph if params["id"] == "demo" => {
                    let previous = self.reads.fetch_add(1, Ordering::Relaxed);
                    if self.mismatch_first && previous == 0 {
                        return Ok(
                            json!({"id":"demo","nodes":[],"cfg":{"userData":{"lastUpdateTime":2}}}),
                        );
                    }
                    if self.pause_first && previous == 0 {
                        self.pause.notify_one();
                        self.release.notified().await;
                    }
                    Ok(json!({"id":"demo","nodes":[]}))
                }
                ReadMethod::GetGraph => Ok(json!({"id":"bad","nodes":null})),
                _ => Err(Error::Invalid("unexpected read")),
            }
        })
    }
}

impl Hub for Fake {
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
        panic!("read-only corpus")
    }
}

impl Models for Fake {
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        Box::pin(async move {
            self.looked_up.lock().unwrap().push(urn.clone());
            tokio::task::yield_now().await;
            if urn == MISSING {
                return Err(Error::Unavailable("synthetic failure"));
            }
            assert_eq!(urn, MODEL);
            Ok(Arc::new(
                json!({"services":[{"iid":2,"description":"Light","properties":[
                {"iid":1,"description":"Power","access":["read","write","notify"],"format":"bool"}
            ],"events":[{"iid":2,"description":"Toggle","arguments":[1]}]}]}),
            ))
        })
    }
}

fn inventory(fake: &Arc<Fake>, generation: u64) -> Inventory {
    Inventory::new(
        Lease {
            hub: fake.clone(),
            generation,
        },
        fake.clone(),
        fake.clone(),
    )
}

#[tokio::test]
async fn missing_offline_and_failed_definitions_are_distinct() {
    let fake = Arc::new(Fake::default());
    let cache = inventory(&fake, 1);
    let ids = ["a".into(), "b".into(), "absent".into(), "c".into()];
    let (details, definition) = tokio::join!(cache.detail(&ids), cache.definition(MODEL));
    assert!(definition.is_ok());
    let rows = details.unwrap();
    assert_eq!(rows[0]["found"], true);
    assert_eq!(rows[0]["online"], false);
    assert_eq!(rows[1]["events"][0]["arguments"][0]["piid"], 1);
    assert_eq!(rows[2], json!({"did":"absent","found":false}));
    assert!(rows[3]["specError"].is_string());
    assert_eq!(
        fake.lists.load(Ordering::Relaxed),
        1,
        "a cold miss needs one request"
    );
    cache.detail(&ids).await.unwrap();
    assert_eq!(fake.lists.load(Ordering::Relaxed), 2);
    fake.now.store(30_001, Ordering::Relaxed);
    cache.devices(&["Lamp".into()]).await.unwrap();
    assert_eq!(fake.lists.load(Ordering::Relaxed), 3);
    let seen = fake.looked_up.lock().unwrap();
    assert_eq!(seen.iter().filter(|urn| urn.as_str() == MODEL).count(), 1);
    assert_eq!(seen.iter().filter(|urn| urn.as_str() == MISSING).count(), 2);
}

#[test]
fn editor_visibility_matches_the_shared_corpus() {
    use mijia_service::{inventory::normalize, query::describe_devices};
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../tests/fixtures/geek-editor.json")).unwrap();
    for case in cases {
        let mut header = case["flags"].clone();
        header["found"] = json!(true);
        header["urn"] = json!(MODEL);
        header["did"] = json!("d");
        let models = [(
            MODEL.to_owned(),
            Arc::new(Value::Object(normalize(&case["spec"]).unwrap())),
        )]
        .into();
        let services: Vec<_> = case["spec"]["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|service| service["iid"].as_u64().unwrap())
            .collect();
        for full in [false, true] {
            for selected in [&[][..], services.as_slice()] {
                let result = describe_devices(vec![header.clone()], &models, selected, full);
                assert_eq!(
                    result["devices"][0]["geek"], case["expected"],
                    "{}",
                    case["name"]
                );
            }
            let filtered = describe_devices(vec![header.clone()], &models, &[99], full);
            for role in ["trigger", "capture", "query", "set", "action"] {
                assert_eq!(filtered["devices"][0]["geek"][role], "unavailable");
            }
        }
    }
}

#[tokio::test]
async fn evidence_scans_once_and_keeps_editor_results_specific_to_each_device() {
    use mijia_service::query::device_evidence;

    let fake = Arc::new(Fake::default());
    let cache = inventory(&fake, 1);
    let ids = ["a".into(), "b".into(), "c".into(), "absent".into()];
    cache.catalog(&ids[..2]).await.unwrap();
    assert_eq!(fake.reads.load(Ordering::Relaxed), 0);
    let batch = device_evidence(&cache, &ids, &[2], false).await.unwrap();
    assert_eq!(
        batch["evidenceScan"],
        json!({"complete":false, "scanned":2, "skipped":["bad"]})
    );
    assert_eq!(fake.reads.load(Ordering::Relaxed), 1);
    let devices = &batch["devices"];
    assert_eq!(devices[0]["evidence"]["summary"]["unavailable"], 2);
    assert_eq!(
        devices[0]["evidence"]["items"][0]["reasons"],
        json!(["offline", "access_unknown", "push_unknown"])
    );
    let items = &devices[1]["evidence"]["items"];
    assert_eq!(items[0]["editor"], "available");
    assert_eq!(
        items[0]["cards"],
        json!(["deviceGet", "deviceGetSetVar", "deviceOutput"])
    );
    assert_eq!(items[0]["reasons"], json!(["no_push"]));
    assert_eq!(items[1]["editor"], "unavailable");
    assert_eq!(items[1]["cards"], json!([]));
    assert!(devices[2]["specError"].is_string());
    assert_eq!(devices[2]["evidence"]["items"], json!([]));
    assert_eq!(devices[3], json!({"did":"absent","found":false}));
    let filtered = device_evidence(&cache, &ids[..2], &[999], true)
        .await
        .unwrap();
    assert_eq!(filtered["devices"][0]["evidence"]["summary"]["declared"], 0);
    assert_eq!(fake.reads.load(Ordering::Relaxed), 1);
    assert_eq!(
        fake.looked_up
            .lock()
            .unwrap()
            .iter()
            .filter(|u| *u == MODEL)
            .count(),
        1
    );
}

#[tokio::test]
async fn per_device_evidence_stays_separate_on_shared_models_and_missing_specs() {
    use mijia_rules::validation::capabilities_with_models;
    use mijia_service::query::describe_devices;
    let fake = Arc::new(Fake::default());
    let cache = inventory(&fake, 1);
    let ids = ["a".into(), "b".into(), "d".into()];
    let (records, models) = cache.catalog(&ids).await.unwrap();
    assert_eq!(models.len(), 1);
    assert!(records.iter().all(|r| r.get("properties").is_none()));
    for full in [false, true] {
        let result = describe_devices(records.clone(), &models, &[], full);
        let rows = &result["devices"];
        assert_eq!(rows[0]["geek"]["query"], "unavailable");
        assert_eq!(rows[1]["geek"]["query"], "available");
        assert_eq!(rows[1]["geek"]["trigger"], "unavailable");
        assert_eq!(rows[1]["geek"]["reasons"], json!(["no_push"]));
        assert_eq!(rows[2]["geek"]["trigger"], "unknown");
        assert_eq!(
            rows[2]["geek"]["reasons"],
            json!([
                "online_unknown",
                "access_unknown",
                "push_unknown",
                "spec_unavailable"
            ])
        );
    }
    let devices = ids.into_iter().zip(records).collect();
    let nodes = [
        json!({"id":"notify","type":"deviceInput","cfg":{"urn":MODEL},"props":{"did":"b","siid":2,"piid":1,"operator":"=","v1":true}}),
        json!({"id":"on","type":"deviceOutput","cfg":{"urn":MODEL},"props":{"did":"b","siid":2,"piid":1,"value":true}}),
        json!({"id":"off","type":"deviceOutput","cfg":{"urn":MODEL},"props":{"did":"a","siid":2,"piid":1,"value":false}}),
    ];
    let issues = capabilities_with_models(&nodes, &devices, &models);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert_eq!(issues[0].node_id, "notify");
    assert_eq!(issues[1].node_id, "off");
    assert!(
        issues
            .iter()
            .all(|i| i.warning && i.kind == "geek_unavailable")
    );
}

#[tokio::test]
async fn fallback_labels_never_substitute_for_a_missing_device_spec() {
    use mijia_service::query::{device_detail, devices};
    let fake = Arc::new(Fake::default());
    let cache = inventory(&fake, 1);
    let all = devices(&cache).await.unwrap();
    let label = |id| {
        all["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["did"] == id)
            .unwrap()["modelName"]
            .as_str()
            .unwrap()
    };
    assert_eq!(label("a"), "light（型号 example.light.v1）");
    assert_eq!(label("b"), "设备类别 light");
    assert_eq!(label("c"), "Custom model");
    assert_eq!(label("d"), "型号 example.other.v1");
    assert!(fake.looked_up.lock().unwrap().is_empty());
    let details = cache.detail(&["c".into(), "d".into()]).await.unwrap();
    assert_eq!(*fake.looked_up.lock().unwrap(), [MISSING]);
    for full in [true, false] {
        let result = device_detail(details.clone(), &[], full);
        let rows = &result["devices"];
        assert_ne!(rows[0]["specError"], rows[1]["specError"]);
        assert_eq!(rows[1]["found"], true);
        assert_eq!(rows[1]["model"], "example.other.v1");
        assert!(rows[1].get("online").is_none());
        assert!(rows[1]["specError"].as_str().unwrap().contains("未提供"));
    }
}

#[tokio::test]
async fn missing_nodes_are_unreadable_and_scans_respect_expiry_and_generation() {
    let fake = Arc::new(Fake::default());
    let cache = inventory(&fake, 1);
    for _ in 0..2 {
        let rows = cache.scan(false).await.unwrap();
        assert!(rows[0].nodes.as_ref().unwrap().is_empty());
        assert!(rows[1].nodes.is_none());
    }
    assert_eq!(fake.reads.load(Ordering::Relaxed), 1);
    cache.scan(true).await.unwrap();
    fake.now.store(300_001, Ordering::Relaxed);
    cache.scan(false).await.unwrap();
    cache.invalidate(&"demo".parse().unwrap()).await;
    cache.scan(false).await.unwrap();
    inventory(&fake, 2).scan(false).await.unwrap();
    assert_eq!(fake.reads.load(Ordering::Relaxed), 5);
}

#[tokio::test]
async fn filtered_search_reads_only_selected_graphs_and_keeps_incomplete_results() {
    use mijia_service::query::{search, usage};
    let fake = Arc::new(Fake::default());
    let inventory = inventory(&fake, 1);
    let selected = search(&inventory, &json!({"graphs":["bad"],"nodeType":"onLoad"}))
        .await
        .unwrap();
    assert_eq!(
        selected,
        json!({"scanned":1,"hits":[],"unreadableGraphs":["bad"]})
    );
    assert_eq!(fake.reads.load(Ordering::Relaxed), 0);
    let report = usage(&inventory, &[" missing ".into(), "".into()], "Lamp")
        .await
        .unwrap();
    assert_eq!(report["unreadableGraphs"], json!(["bad"]));
    assert_eq!(report["devices"][0]["did"], "missing");
    assert_eq!(report["devices"][1]["found"], true);
}

#[tokio::test]
async fn split_scan_conflicts_are_unreadable_and_never_cached() {
    let fake = Arc::new(Fake {
        mismatch_first: true,
        ..Fake::default()
    });
    let cache = inventory(&fake, 1);
    assert!(cache.scan(true).await.unwrap()[0].nodes.is_none());
    assert!(cache.scan(false).await.unwrap()[0].nodes.is_some());
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn invalidation_also_applies_to_an_in_flight_scan() {
    let fake = Arc::new(Fake {
        pause_first: true,
        ..Default::default()
    });
    let cache = inventory(&fake, 1);
    let invalidate = async {
        fake.pause.notified().await;
        cache.invalidate(&"demo".parse().unwrap()).await;
        fake.release.notify_one();
    };
    let (first, _) = tokio::join!(cache.scan(false), invalidate);
    assert!(first.is_ok());
    cache.scan(false).await.unwrap();
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
}

#[test]
fn writes_require_input_definitions_on_the_same_service() {
    let model = json!({"services":[
        {"iid":2,"properties":[{"iid":1,"format":"bool"}],
         "events":[{"iid":1,"arguments":[2]}],
         "actions":[{"iid":1,"in":[1,2]},{"iid":2,"in":[1]},{"iid":3}]},
        {"iid":3,"properties":[{"iid":2,"format":"uint8"}]}
    ]});
    let capabilities = mijia_service::inventory::normalize(&model).unwrap();
    let actions = capabilities["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["aiid"], 2);
    assert_eq!(actions[0]["in"][0]["dtype"], "bool");
    assert_eq!(actions[1]["aiid"], 3);
    assert_eq!(
        capabilities["events"][0]["arguments"][0]["dtype"],
        "unknown"
    );
}

#[test]
fn missing_formats_are_local_and_urn_names_are_descriptions_only() {
    use mijia_service::{inventory::normalize, query::device_detail};
    let urn = "urn:miot-spec-v2:property:brightness:0000000D";
    let model = json!({"services":[
        {"iid":2,"type":"urn:miot-spec-v2:service:light:00007802","properties":[
            {"iid":1,"type":urn,"access":["read","write"],"value-range":[0,100,1]},
            {"iid":2,"format":"vendor-opaque","access":["write"]},
            {"iid":3,"description":"Power","format":"bool","access":["write"]}
        ],"events":[{"iid":1,"arguments":[4]}]},
        {"iid":3,"properties":[{"iid":4,"format":"uint8"}]}
    ]});
    let normalized = normalize(&model).unwrap();
    let mut row = json!({"did":"lamp","urn":MODEL,"found":true});
    row.as_object_mut().unwrap().extend(normalized);
    let properties = &row["properties"];
    assert_eq!(properties[0]["desc"], "light-brightness");
    assert_eq!(properties[0]["propertyUrn"], urn);
    assert_eq!(properties[0]["dtype"], "unknown");
    assert_eq!(properties[1]["dtype"], "vendor-opaque");
    assert!(properties[2].get("typeError").is_none());
    assert_eq!(row["actions"].as_array().unwrap().len(), 1);
    assert_eq!(row["actions"][0]["piid"], 3);
    let summary = device_detail(vec![row], &[2], false);
    let brief = &summary["devices"][0];
    assert_eq!(brief["properties"][0]["propertyUrn"], urn);
    assert!(brief["properties"][1]["typeError"].is_string());
    let unresolved = &brief["events"][0]["unresolvedInputs"][0];
    assert_eq!(unresolved["siid"], 2);
    assert_eq!(unresolved["piid"], 4);
    assert_eq!(unresolved["dtype"], "unknown");
}

#[test]
fn ambiguous_capability_ids_are_rejected() {
    for model in [
        json!({"services":[{"iid":2},{"iid":2}]}),
        json!({"services":[{"iid":2,"events":[{"iid":1},{"iid":1}]}]}),
        json!({"services":[{"iid":2,"actions":[{"iid":1},{"iid":1}]}]}),
    ] {
        assert!(mijia_service::inventory::normalize(&model).is_err());
    }
}

#[test]
fn broken_definition_constraints_are_not_silently_ignored() {
    for bad in [
        json!({"value-range":[1,100]}),
        json!({"value-range":[100,1,1]}),
        json!({"value-list":[{"value":1}]}),
    ] {
        let mut property = json!({"iid":1,"format":"uint8","access":["write"]});
        property
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let model = json!({"services":[{"iid":2,"properties":[property]}]});
        assert!(mijia_service::inventory::normalize(&model).is_err());
    }
}
