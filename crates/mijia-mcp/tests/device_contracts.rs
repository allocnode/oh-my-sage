//! Synthetic devices only. Reuse the in-process hub, storage and graph fixtures.
#[allow(dead_code)]
mod support;

use mijia_mcp::tools::Operations;
use mijia_service::{
    commit::camera::{CalibrationPort, Camera, Status},
    control::{
        Address, Command,
        climate::{VrfRoster, VrfUnit},
    },
    ports::{Document, HubIdentity, Models, Operation, RandomIds, State, WallClock},
    telemetry::Reader,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const HOME: HubIdentity = HubIdentity([7; 32]);
const OTHER: HubIdentity = HubIdentity([8; 32]);
const MODEL: &str = "pmfbj.light.xsx340";

struct SyntheticModels;
impl Models for SyntheticModels {
    fn cached(&self, urn: String) -> Operation<'_, Arc<Value>> {
        self.definition(urn)
    }
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        assert_eq!(urn, "urn:test:light");
        Box::pin(async {
            Ok(Arc::new(
                json!({"services":[{"iid":2,"type":"urn:miot-spec-v2:service:light:123",
                "description":"Light","properties":[{"iid":1,"type":"urn:miot-spec-v2:property:on:456",
                "description":"Power","format":"bool","access":["read","write","notify"]}]}]}),
            ))
        })
    }
}

struct Native {
    id: HubIdentity,
    sends: AtomicUsize,
    power: AtomicBool,
    vrf_reads: AtomicUsize,
}
impl Reader for Native {
    fn identity(&self) -> HubIdentity {
        self.id
    }
    fn native_hub(&self) -> bool {
        true
    }
    fn native_vrf(&self) -> Option<VrfRoster> {
        Some(VrfRoster {
            parent: "42".into(),
            units: vec![VrfUnit {
                did: "proxy.42.3".into(),
                name: "Studio AC".into(),
                room: "Studio".into(),
            }],
        })
    }
    fn allows(&self, a: &Address) -> bool {
        matches!(a,Address::Property{did,siid:2,piid:1} if did=="lamp")
    }
    fn control(&self, command: Command) -> Operation<'_, Value> {
        Box::pin(async move {
            assert!(self.allows(command.address()));
            self.sends.fetch_add(1, Ordering::SeqCst);
            self.power
                .store(command.wire()["value"].as_bool().unwrap(), Ordering::SeqCst);
            Ok(json!({"transport":"native_mips","status":"accepted","code":0}))
        })
    }
    fn fetch(&self, req: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            match req["op"].as_str().unwrap() {
                "routes" => Ok(
                    json!({"hubTransport":"native_mips","vrfTransport":"native_miio",
                    "connected":true,
                    "devices":[{"did":"lamp","hubRead":true,"hubPush":true,"model":MODEL,"online":true},
                        {"did":"replaced","model":"foreign.light","online":true,"hubRead":true},
                        {"did":"new-only","model":MODEL,"online":true,"hubRead":true}]}),
                ),
                "read" => {
                    assert_eq!(req["items"], json!([{"did":"lamp","siid":2,"piid":1}]));
                    assert_ne!(req["allowHa"], true);
                    Ok(
                        json!({"items":[{"did":"lamp","siid":2,"piid":1,"value":self.power.load(Ordering::SeqCst),
                        "source":"hub","transport":"native_mips"}]}),
                    )
                }
                "vrf_read" => {
                    self.vrf_reads.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(req["did"], "proxy.42.3");
                    Ok(
                        json!({"parent":"42","route":"vrf_lan","transport":"native_miio",
                        "devices":[{"did":"proxy.42.3","name":"Studio AC","roomName":"Studio",
                        "online":true,"model":"090615.aircondition.ktf",
                        "values":{"2/1":false,"2/2":0,"2/3":0,"2/4":25,"3/2":1,"4/2":27}}]}),
                    )
                }
                "events" => Ok(json!({"cursor":"e.0","items":[]})),
                _ => panic!("unexpected request"),
            }
        })
    }
}

const TOOL: &str = "mijia_calibrate_camera";
const DID: &str = "101";

#[derive(Default, Clone)]
struct Probe {
    calls: Arc<Mutex<Vec<bool>>>,
}

impl CalibrationPort for Probe {
    fn control<'a>(&'a self, did: &'a str, args: &'a Value) -> Operation<'a, Value> {
        assert_eq!(did, DID);
        self.calls.lock().unwrap().push(args["execute"] == true);
        Box::pin(async move {
            match args["op"].as_str() {
                Some("position") => {
                    Ok(json!({"status":"ok","position":{"angle":50,"elevation":50}}))
                }
                Some("list") => Ok(json!({"status":"ok","presets":[]})),
                _ => Ok(json!({"status":if args["execute"]==true{"sent"}else{"preview"}})),
            }
        })
    }
    fn request<'a>(&'a self, did: &'a str, execute: bool) -> Operation<'a, Status> {
        assert_eq!(did, DID);
        self.calls.lock().unwrap().push(execute);
        Box::pin(async move { Ok(if execute { Status::Sent } else { Status::Ready }) })
    }
}

fn lamp() -> Value {
    json!({"name":"Fixture light","roomName":"Studio","urn":"urn:test:light","model":MODEL,"online":true})
}

struct Fixture {
    ops: Arc<Operations>,
    hub: Arc<support::Fake>,
    reader: Arc<Native>,
}
impl Fixture {
    fn new(identity: HubIdentity) -> Self {
        let (_, hub) = support::isolated(true);
        hub.replace_devices(json!({"devList":{"lamp":lamp()}}));
        let reader = Arc::new(Native {
            id: identity,
            sends: AtomicUsize::new(0),
            power: AtomicBool::new(false),
            vrf_reads: AtomicUsize::new(0),
        });
        let ops = Operations::new(
            hub.clone(),
            Arc::new(SyntheticModels),
            hub.clone(),
            Arc::new(WallClock),
            Arc::new(RandomIds),
            Some("http://hub.invalid".into()),
        )
        .with_reader(Some(reader.clone()));
        Self {
            ops: Arc::new(ops),
            hub,
            reader,
        }
    }

    async fn connect(&self) {
        login(&self.ops).await;
    }

    fn unchanged(&self) {
        assert!(self.hub.writes().is_empty());
        assert_eq!(self.reader.sends.load(Ordering::SeqCst), 0);
    }
}

async fn invoke(ops: &Operations, tool: &str, args: Value) -> Value {
    let r = ops.invoke(tool, args).await;
    assert_ne!(r.is_error, Some(true), "{tool}: {:?}", r.content);
    r.structured_content.expect("structured response")
}

async fn login(ops: &Operations) {
    assert_eq!(
        invoke(ops, "mijia_auth", json!({"passcode":"0".repeat(6)})).await["connected"],
        true
    );
}

async fn refuse(ops: &Operations, tool: &str, args: Value) {
    let r = ops.invoke(tool, args).await;
    assert_eq!(r.is_error, Some(true), "{tool}: {:?}", r.content);
}

#[tokio::test]
async fn preferences_and_diagnostics_use_the_same_inventory_without_device_writes() {
    let f = Fixture::new(HOME);
    f.connect().await;
    let ops = &f.ops;
    let prefs = "mijia_device_preferences";
    let p = invoke(
        ops,
        prefs,
        json!({"action":"set_device","did":"lamp","aliases":["Desk"],"favorite":true}),
    )
    .await;
    assert_eq!(p["devices"]["lamp"]["favorite"], true);
    invoke(
        ops,
        prefs,
        json!({"action":"set_group","name":"Work","dids":["lamp"]}),
    )
    .await;
    let rooms = invoke(ops, "mijia_get_rooms", json!({"refresh":true})).await;
    assert_eq!(rooms["deviceCount"], 1);
    assert_eq!(rooms["rooms"][0]["online"], 1);
    for name in ["Desk", "Studio/Desk", "Studio/Fixture light"] {
        let state = invoke(
            ops,
            "mijia_get_properties",
            json!({"device":name,"properties":["2/1"],"allowHa":false}),
        )
        .await;
        assert_eq!(state["devices"][0]["did"], "lamp");
        assert_eq!(state["devices"][0]["properties"][0]["value"], false);
    }
    for group in ["Work", "favorites"] {
        let source = invoke(ops, "mijia_get_data_sources", json!({"group":group})).await;
        assert_eq!(source["devices"][0]["did"], "lamp");
        assert_eq!(source["localReadDevices"], 1);
        assert_eq!(source["cloudReads"], false);
    }
    let health = invoke(ops, "mijia_health_check", json!({"withReadings":true})).await;
    assert!(health["summary"].is_object());
    assert!(health["readings"]["summary"].is_object());
    let trace = invoke(ops, "mijia_trace", json!({"id":"demo"})).await;
    assert_eq!(trace["id"], "demo");
    assert!(trace["current"].is_object() && trace["history"].is_object());
    refuse(
        ops,
        "mijia_get_properties",
        json!({"device":"lamp","allowHa":true}),
    )
    .await;
    invoke(ops, prefs, json!({"action":"delete_group","name":"Work"})).await;
    assert!(
        invoke(ops, prefs, json!({})).await["groups"]
            .get("Work")
            .is_none()
    );
    f.unchanged();
}

#[tokio::test]
async fn only_local_aliases_and_current_group_previews_are_trusted() {
    let f = Fixture::new(HOME);
    let mut row = lamp();
    row["aliases"] = json!(["Injected"]);
    f.hub
        .replace_devices(json!({"devList":{"lamp":row,"extra":lamp()}}));
    f.connect().await;
    let ops = &f.ops;
    let prefs = "mijia_device_preferences";
    let state = invoke(
        ops,
        "mijia_get_properties",
        json!({"device":"Injected","properties":["2/1"]}),
    )
    .await;
    assert_eq!(state["complete"], false);
    assert_eq!(state["devices"][0]["did"], "");
    invoke(
        ops,
        prefs,
        json!({"action":"set_group","name":"Work","dids":["lamp"]}),
    )
    .await;
    let preview = invoke(ops, prefs, json!({})).await;
    let mut edit = json!({"action":"edit_group","name":"Work","did":"extra","add":true,
        "expected_dids":preview["groups"]["Work"]["dids"],"hub_key":"08".repeat(32)});
    refuse(ops, prefs, edit.clone()).await;
    edit["hub_key"] = preview["hubKey"].clone();
    invoke(ops, prefs, edit).await;
    let mut remove = json!({"action":"edit_group","name":"Work","did":"lamp","add":false,
        "expected_dids":["lamp"],"hub_key":preview["hubKey"]});
    refuse(ops, prefs, remove.clone()).await;
    let current = invoke(ops, prefs, json!({})).await;
    assert_eq!(current["groups"]["Work"]["dids"], json!(["lamp", "extra"]));
    remove["expected_dids"] = current["groups"]["Work"]["dids"].clone();
    assert_eq!(
        invoke(ops, prefs, remove).await["groups"]["Work"]["dids"],
        json!(["extra"])
    );
    f.unchanged();
}

#[tokio::test]
async fn removable_device_exemption_requires_both_id_and_model_and_is_reversible() {
    let f = Fixture::new(HOME);
    let roster = |model: &str| {
        let mut fixed = lamp();
        fixed["online"] = json!(false);
        let mut mobile = fixed.clone();
        mobile["model"] = json!(model);
        f.hub
            .replace_devices(json!({"devList":{"lamp":mobile,"fixed":fixed}}));
    };
    roster(MODEL);
    f.connect().await;
    let check = || invoke(&f.ops, "mijia_health_check", json!({"refresh":true}));
    let policy = |reason: &str| {
        invoke(
            &f.ops,
            "mijia_device_preferences",
            json!({
                "action":"set_device","did":"lamp","offlineReason":reason
            }),
        )
    };
    let no_exception = |report: Value| {
        assert_eq!(report["summary"]["offlineDevices"], 2);
        assert_eq!(report["summary"]["hubOfflineDevices"], 2);
        assert_eq!(report["exceptions"], json!([]));
    };
    no_exception(check().await);
    policy("removable").await;
    let report = check().await;
    assert_eq!(report["summary"]["offlineDevices"], 1);
    assert_eq!(report["summary"]["hubOfflineDevices"], 2);
    let exceptions = report["exceptions"].as_array().unwrap();
    assert_eq!(exceptions.len(), 1);
    assert_eq!(exceptions[0]["did"], "lamp");
    assert_eq!(exceptions[0]["model"], MODEL);
    assert_eq!(exceptions[0]["kind"], "removable");
    roster("replacement.light");
    no_exception(check().await);
    roster(MODEL);
    assert_eq!(check().await["summary"]["offlineDevices"], 1);
    policy("normal").await;
    no_exception(check().await);
    f.unchanged();
}

#[tokio::test]
async fn snapshot_comparison_uses_saved_samples_and_never_calls_control() {
    let f = Fixture::new(HOME);
    f.connect().await;
    let args = json!({"device":"lamp","properties":["light/on"],"maxAgeSeconds":0});
    let first = invoke(&f.ops, "mijia_snapshot", args.clone()).await;
    f.reader.power.store(true, Ordering::SeqCst);
    let second = invoke(&f.ops, "mijia_snapshot", args).await;
    assert_ne!(first["snapshotId"], second["snapshotId"]);
    let compared = invoke(
        &f.ops,
        "mijia_compare_snapshot",
        json!({"before":first["snapshotId"],"after":second["snapshotId"]}),
    )
    .await;
    assert_eq!(compared["changed"], 1);
    let history = invoke(
        &f.ops,
        "mijia_get_history",
        json!({"did":"lamp","siid":2,"piid":1}),
    )
    .await;
    assert!(
        history["readings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["value"] == true)
    );
    refuse(
        &f.ops,
        "mijia_compare_snapshot",
        json!({"before":"not-saved","after":second["snapshotId"]}),
    )
    .await;
    f.unchanged();
}

#[tokio::test(start_paused = true)]
async fn only_explicit_locally_authorized_control_can_dispatch() {
    let f = Fixture::new(HOME);
    f.connect().await;
    let ops = &f.ops;
    let caps = invoke(ops, "mijia_control_capabilities", json!({"device":"lamp"})).await;
    assert_eq!(caps["devices"][0]["did"], "lamp");
    let mut request = json!({"items":[{"device":"lamp","property":"light/on","value":true}]});
    let preview = invoke(ops, "mijia_control", request.clone()).await;
    assert_eq!(preview["execute"], false);
    let ac = invoke(ops, "mijia_climate", json!({"device":"Studio AC"})).await;
    assert_eq!(ac["transport"], "native_miio");
    assert_eq!(ac["devices"][0]["roomTemperature"], 27);
    assert_eq!(f.reader.vrf_reads.load(Ordering::SeqCst), 1);
    f.unchanged();
    request["execute"] = json!(true);
    let reply = invoke(ops, "mijia_control", request.clone()).await;
    assert_eq!(reply["items"][0]["status"], "verified", "{reply}");
    assert_eq!(reply["items"][0]["actual"], true);
    assert_eq!(reply["items"][0]["readbackTransport"], "native_mips");
    assert_eq!(f.reader.sends.load(Ordering::SeqCst), 1);
    assert!(f.hub.writes().is_empty());
    let foreign = Fixture::new(OTHER);
    foreign.connect().await;
    refuse(&foreign.ops, "mijia_climate", json!({"device":"Studio AC"})).await;
    let denied = foreign.ops.invoke("mijia_control", request).await;
    assert!(
        denied.is_error == Some(true)
            || denied
                .structured_content
                .as_ref()
                .is_some_and(|v| v["complete"] == false)
    );
    foreign.unchanged();
}

#[tokio::test(start_paused = true)]
async fn cold_roster_cannot_expose_rules_or_enroll_replaced_and_unseen_devices() {
    let f = Fixture::new(HOME);
    let record = json!({"version":1,"hub":HOME,"devices":{"lamp":lamp(),"replaced":lamp(),"removed":lamp()}});
    f.hub
        .update(
            Document::LocalRoster,
            Box::new(move |data| {
                *data = record;
                Ok(Value::Null)
            }),
        )
        .await
        .unwrap();
    let worker = tokio::spawn(f.ops.clone().watch_properties());
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    let source = invoke(&f.ops, "mijia_get_data_sources", json!({})).await;
    assert_eq!(source["count"], 1);
    assert_eq!(source["devices"][0]["did"], "lamp");
    assert_eq!(
        invoke(&f.ops, "mijia_status", json!({})).await["connected"],
        false
    );
    refuse(&f.ops, "mijia_get_graphs", json!({})).await;
    refuse(&f.ops, "mijia_set_variable", json!({"id":"test","value":9})).await;
    f.unchanged();
    worker.abort();
}

#[tokio::test]
async fn camera_reads_and_previews_never_move_an_unbound_or_replaced_camera() {
    let (ops, hub) = support::isolated(true);
    let probe = Probe::default();
    let camera = Camera::new(DID.into(), Box::new(probe.clone())).unwrap();
    let ops = Arc::into_inner(ops).unwrap().with_camera(Some(camera));
    let valid = json!({"devList":{(DID):{"model":mijia_service::commit::camera::MODEL,"online":true,"did":101}}});
    hub.replace_devices(valid.clone());
    login(&ops).await;
    assert_eq!(
        invoke(&ops, TOOL, json!({"did":DID})).await["status"],
        "ready"
    );
    let ptz = "mijia_camera_ptz";
    let positions = "mijia_camera_presets";
    assert_eq!(
        invoke(&ops, ptz, json!({"did":DID,"op":"position"})).await["position"]["angle"],
        50
    );
    assert_eq!(
        invoke(&ops, positions, json!({"did":DID,"op":"list"})).await["presets"],
        json!([])
    );
    let mut go = json!({"did":DID,"op":"goto","index":1});
    assert_eq!(
        invoke(&ops, positions, go.clone()).await["status"],
        "preview"
    );
    assert_eq!(*probe.calls.lock().unwrap(), vec![false; 4]);
    go["execute"] = json!(true);
    hub.replace_devices(json!({"devList":{(DID):{"model":"other","online":true}}}));
    refuse(&ops, positions, go.clone()).await;
    hub.replace_devices(valid);
    refuse(&ops, TOOL, json!({"did":"102","execute":true})).await;
    refuse(&ops, ptz, json!({"did":DID,"op":"alignment"})).await;
    refuse(
        &ops,
        positions,
        json!({"did":DID,"op":"delete","index":2,"execute":true}),
    )
    .await;
    assert_eq!(*probe.calls.lock().unwrap(), vec![false; 4]);
    assert_eq!(invoke(&ops, positions, go).await["status"], "sent");
    assert_eq!(
        probe.calls.lock().unwrap().iter().filter(|v| **v).count(),
        1
    );
    assert!(hub.writes().is_empty());
}
