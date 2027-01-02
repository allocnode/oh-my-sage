use super::*;
use mijia_service::{
    Error,
    control::{
        Command,
        climate::{VrfRoster, VrfUnit},
    },
    ports::{
        Clock, Connections, Document, Hub, HubIdentity, HubReader, Lease, LoginCode, Models,
        Operation, Owner, RandomIds, State, Update, WriteMethod,
    },
    telemetry::Reader,
};
use std::sync::atomic::AtomicU64;
use uuid::Uuid;

fn cfg() -> Value {
    json!({"hub_did":"12345","presets":[{"id":"night","steps":[
        {"device":"Study","property":"temperature","value":26}
    ]}],"rules":[{"id":"rule1","preset":"night","trigger":{"graph":"abc","variable":"pulse"}}]})
}
fn policy(raw: &Value) -> Policy {
    let p: Policy = serde_json::from_value(raw.clone()).unwrap();
    assert!(p.valid("12345"));
    p
}
#[test]
fn policy_is_private_and_bounded() {
    let raw = cfg();
    let p = policy(&raw);
    assert!(p.mode == Mode::Preview);
    assert!(!p.valid("54321"));
    assert!(!p.valid(""));
    for (pointer, invalid) in [
        ("/mode", json!("execute")),
        ("/rules/0/trigger", Value::Null),
        (
            "/rules/0/trigger",
            json!({"graph":"abc","variable":"pulse","feedback":"pulse"}),
        ),
        (
            "/rules/0/trigger",
            json!({"graph":"abc","variable":"pulse","max_age_seconds":0}),
        ),
        (
            "/rules/0",
            json!({"id":"x","preset":"night","conditions":[]}),
        ),
        ("/presets/0/steps/0/value", json!(12)),
        ("/presets/0/steps/0/property", json!("roomTemperature")),
        ("/presets/0/steps", json!([])),
        ("/rules/0/preset", json!("unknown")),
    ] {
        let mut bad = raw.clone();
        bad["mode"] = json!("preview");
        *bad.pointer_mut(pointer).unwrap() = invalid;
        assert!(!serde_json::from_value::<Policy>(bad).is_ok_and(|p| p.valid("12345")));
    }
    let mut bad = cfg();
    bad["rules"][0]["command"] = json!("untrusted");
    assert!(serde_json::from_value::<Policy>(bad).is_err());
}

#[cfg(unix)]
#[test]
fn refuses_shared_and_linked_policies() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let alias = file.with_extension("alias");
    std::fs::write(&file, cfg().to_string()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Policy::load(&file, "12345").is_none());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Policy::load(&file, "12345").is_some());
    symlink(&file, &alias).unwrap();
    assert!(Policy::load(&alias, "12345").is_none());
    std::fs::remove_file(alias).unwrap();
    std::fs::remove_file(file).unwrap();
}

#[test]
fn pulse_is_consumed_on_hold_delay_gap_and_restart() {
    use Decision::*;
    let p = policy(&cfg());
    let r = &p.rules[0];
    let mut gate = Gate::default();
    let mut check = |now: u64, t, hold| gate.evaluate(r, now, 100000, Some(t), Some(true), hold);
    assert_eq!(check(1, 1, false), Wait("waiting_marker"));
    assert_eq!(check(2, 2, true), Wait("manual_hold"));
    assert_eq!(check(3, 2, false), Wait("waiting_marker"));
    assert_eq!(check(80000, 4, false), Wait("waiting_marker"));
    assert_eq!(check(80001, 80000, false), Fire);
    assert_eq!(check(80002, 80001, false), Wait("cooldown"));
    assert_eq!(check(80003, 80001, false), Wait("waiting_marker"));
    assert_eq!(check(900000, 900000, false), Wait("waiting_marker"));
    assert_eq!(check(900001, 900002, false), Wait("trigger_unavailable"));
    assert_eq!(check(900002, 900002, false), Wait("waiting_marker"));
    assert_eq!(check(1, 1, false), Wait("waiting_marker"));
    let timestamp = |v: &Value, t: &Trigger| {
        mijia_service::query::bridge_timestamp(v, &t.graph, &t.variable).ok()
    };
    assert_eq!(
        timestamp(
            &json!({"scope":"Rabc","id":"pulse","value":"123"}),
            r.trigger.as_ref().unwrap()
        ),
        Some(123)
    );
    for bad in [
        json!({"value":-1}),
        json!({"value":true}),
        json!({"value":"1.5"}),
        json!({"value":1,"id":"wrong"}),
        json!({"value":1,"scope":"global"}),
    ] {
        assert!(timestamp(&bad, r.trigger.as_ref().unwrap()).is_none());
    }
}

#[test]
fn conditions_require_fresh_local_evidence_and_an_edge() {
    use Decision::*;
    let mut raw = cfg();
    raw["rules"][0] = json!({"id":"rule1","preset":"night","duration_seconds":20,"conditions":[
        {"sensor":{"did":"sensor","siid":2,"piid":1},"subtract_room":"Study","op":"gt","value":2.0},
        {"device":"Study","property":"power","op":"eq","value":true}]});
    let p = policy(&raw);
    let r = &p.rules[0];
    let ac = json!({"localOnly":true,"transport":"native_miio","devices":[
        {"name":"Study","power":true,"online":true,"roomTemperature":22,"transport":"native_miio"}
    ]});
    let mut sample = json!({"transport":"native_mips","items":[
        {"did":"sensor","siid":2,"piid":1,"source":"hub","transport":"native_mips","value":25}
    ]});
    let wanted = [r.conditions[0].sensor.clone().unwrap()];
    let evaluate = |v: &Value| conditions(r, &ac, &sensor_values(v, &wanted));
    assert_eq!(evaluate(&sample), Some(true));
    for (field, value) in [
        ("transport", json!("ha_adapter")),
        ("source", json!("ha_cache")),
        ("cached", json!(true)),
        ("stale", json!(true)),
        ("did", json!("wrong")),
        ("error", json!("offline")),
    ] {
        let mut bad = sample.clone();
        bad["items"][0][field] = value;
        assert_eq!(evaluate(&bad), None);
    }
    sample["items"][0]["value"] = json!(24);
    assert_eq!(evaluate(&sample), Some(false));
    let mut gate = Gate::default();
    let mut check = |now, c| gate.evaluate(r, now, 12000, None, c, false);
    assert_eq!(check(0, Some(false)), Wait("condition_false"));
    assert_eq!(check(1000, Some(true)), Wait("observing"));
    assert_eq!(check(10000, None), Wait("no_fresh_data"));
    assert_eq!(check(20000, Some(true)), Wait("observing"));
    assert_eq!(check(30000, Some(true)), Wait("observing"));
    assert_eq!(check(40000, Some(true)), Wait("waiting_edge"));
    assert_eq!(check(50000, Some(false)), Wait("condition_false"));
    assert_eq!(check(60000, Some(true)), Wait("observing"));
    assert_eq!(check(70000, Some(true)), Wait("observing"));
    assert_eq!(check(80000, Some(true)), Fire);
    assert_eq!(check(90000, Some(true)), Wait("waiting_edge"));
}

#[test]
fn native_event_requires_exact_topic_continuous_ids_and_fresh_observation() {
    let mut raw = cfg();
    raw["rules"][0] =
        json!({"id":"event","preset":"night","signal":{"did":"button","siid":3,"eiid":1}});
    let p = policy(&raw);
    let r = &p.rules[0];
    let signal = r.signal.as_ref().unwrap();
    let page = json!({"gap":false,"cursor":"smain.3","transport":"native_mips","items":[
        {"source":"hub_signal","transport":"native_mips","eventId":"smain.3","did":"button","siid":3,"eiid":1,"observedAt":90000}
    ]});
    assert!(!continuous(&page, ""));
    assert!(!continuous(&page, "smain.3"));
    assert!(!continuous(&page, "snew.2"));
    assert!(continuous(&page, "smain.2"));
    let mut invalid = page.clone();
    invalid["gap"] = json!(true);
    assert!(!continuous(&invalid, "smain.2"));
    let mut wrong = page.clone();
    wrong["items"][0]["eiid"] = json!(2);
    assert_eq!(signal_marker(&wrong, signal), Some(0));
    let t = signal_marker(&page, signal);
    assert_eq!(t, Some(90000));
    let mut gate = Gate::default();
    assert_ne!(
        gate.evaluate(r, 89999, 1000, Some(0), Some(true), false),
        Decision::Fire
    );
    assert_eq!(
        gate.evaluate(r, 90000, 1000, t, Some(true), false),
        Decision::Fire
    );
    assert_eq!(
        gate.evaluate(r, 90001, 1000, t, Some(true), false),
        Decision::Wait("waiting_marker")
    );
}

#[derive(Default)]
struct Peer {
    now: AtomicU64,
    stored: Mutex<Option<Value>>,
    stamp: AtomicU64,
    variables: Mutex<BTreeMap<String, Value>>,
    unreadable: AtomicBool,
    reads: AtomicU64,
    generation: AtomicU64,
    sent: AtomicU64,
    disabled: AtomicBool,
    secondary_disabled: AtomicBool,
    temp: AtomicU64,
    all_rooms: AtomicBool,
    updated: AtomicU64,
    lost: AtomicBool,
}
impl Clock for Peer {
    fn millis(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }
}
impl HubReader for Peer {
    fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            match method {
                ReadMethod::GetGraphList => Ok(
                    json!([{"id":"abc","enable":!self.disabled.load(Ordering::Relaxed)},
                               {"id":"secondary","enable":!self.secondary_disabled.load(Ordering::Relaxed)}]),
                ),
                ReadMethod::GetVarValue => {
                    assert!(matches!(
                        params["scope"].as_str(),
                        Some("Rabc" | "Rsecondary")
                    ));
                    if let Some(value) = self
                        .variables
                        .lock()
                        .unwrap()
                        .get(params["id"].as_str().unwrap())
                        .cloned()
                    {
                        return Ok(json!({"value":value}));
                    }
                    assert_eq!(params, json!({"scope":"Rabc","id":"pulse"}));
                    Ok(json!({"value":self.stamp.load(Ordering::Relaxed)}))
                }
                _ => panic!("Unexpected graph or inventory read"),
            }
        })
    }
}
impl Hub for Peer {
    fn identity(&self) -> Option<HubIdentity> {
        Some(HubIdentity([1; 32]))
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        panic!()
    }
    fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
        panic!()
    }
}
impl Models for Peer {
    fn definition(&self, _: String) -> Operation<'_, Arc<Value>> {
        panic!()
    }
}
impl State for Peer {
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        panic!()
    }
    fn read(&self, d: Document) -> Operation<'_, Value> {
        assert_eq!(d, Document::Automation);
        Box::pin(async move { Ok(self.stored.lock().unwrap().clone().unwrap_or(json!({}))) })
    }
    fn update(&self, d: Document, op: Update) -> Operation<'_, Value> {
        assert_eq!(d, Document::Automation);
        Box::pin(async move { op(self.stored.lock().unwrap().get_or_insert_with(|| json!({}))) })
    }
    fn claim(&self, _: Uuid) -> Operation<'_, Box<dyn Owner>> {
        panic!()
    }
}
struct Sessions(Arc<Peer>, tokio::sync::Mutex<()>);
impl Connections for Sessions {
    fn writer(&self) -> &tokio::sync::Mutex<()> {
        &self.1
    }
    fn active(&self) -> Option<Lease> {
        Some(Lease {
            generation: self.0.generation.load(Ordering::Relaxed),
            hub: self.0.clone(),
        })
    }
    fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
        panic!()
    }
    fn disconnect(&self) -> Operation<'_, ()> {
        panic!()
    }
}
impl Reader for Peer {
    fn identity(&self) -> HubIdentity {
        HubIdentity([1; 32])
    }
    fn native_vrf(&self) -> Option<VrfRoster> {
        Some(VrfRoster {
            parent: "123".into(),
            units: (1..=if self.all_rooms.load(Ordering::Relaxed) {
                5
            } else {
                1
            })
                .map(|n| VrfUnit {
                    did: format!("proxy.123.{n}"),
                    name: if n == 1 {
                        "Study".into()
                    } else {
                        format!("Room{n}")
                    },
                    room: "Room".into(),
                })
                .collect(),
        })
    }
    fn allows(&self, _: &Address) -> bool {
        true
    }
    fn fetch(&self, request: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            assert_eq!(request["op"], "vrf_read");
            self.reads.fetch_add(1, Ordering::Relaxed);
            if self.unreadable.load(Ordering::Relaxed) {
                return Err(Error::Timeout("synthetic missing"));
            }
            let devices=self.native_vrf().unwrap().units.into_iter().enumerate()
                .filter(|(_,u)|request.get("did").is_none_or(|id|id==&u.did))
                .map(|(i,u)|{
                    let temp=if self.updated.load(Ordering::Relaxed)&(1<<i)!=0{26}else{self.temp.load(Ordering::Relaxed)};
                    json!({"did":u.did,"name":u.name,"roomName":"Room","online":true,"model":"090615.aircondition.ktf",
                    "values":{"2/1":true,"2/2":0,"2/3":0,"2/4":temp,"3/2":0,"4/2":24}})
                }).collect::<Vec<_>>();
            Ok(
                json!({"route":"vrf_lan","parent":"123","transport":"native_miio","devices":devices}),
            )
        })
    }
    fn control_vrf(&self, command: Command, before: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            assert_eq!(before, 25);
            let wire = command.wire();
            assert_eq!(wire["value"], 26);
            let i = self
                .native_vrf()
                .unwrap()
                .units
                .iter()
                .position(|u| wire["did"] == u.did)
                .unwrap();
            assert_eq!(
                self.updated.fetch_or(1 << i, Ordering::Relaxed) & (1 << i),
                0
            );
            self.sent.fetch_add(1, Ordering::Relaxed);

            if self.lost.load(Ordering::Relaxed) {
                return Err(Error::Timeout("lost"));
            }
            Ok(json!({"status":"accepted","transport":"native_miio"}))
        })
    }
}

fn mock(execute: bool) -> (Operations, Arc<Peer>, Policy, Runtime) {
    let peer = Arc::new(Peer::default());
    peer.temp.store(25, Ordering::Relaxed);
    let ops = Operations::new(
        Arc::new(Sessions(peer.clone(), Default::default())),
        peer.clone(),
        peer.clone(),
        peer.clone(),
        Arc::new(RandomIds),
        None,
    )
    .with_reader(Some(peer.clone()));
    let mut raw = cfg();
    if execute {
        raw["mode"] = json!("execute");
        raw["presets"][0]["steps"][0]["deviceKey"] =
            json!(peer.native_vrf().unwrap().units[0].device_key(Reader::identity(&*peer)));
    }
    let p = policy(&raw);
    let state = Runtime::new(&p);
    (ops, peer, p, state)
}

async fn tick(ops: &Operations, peer: &Peer, p: &Policy, s: &mut Runtime, t: u64) {
    peer.now.store(t, Ordering::Relaxed);
    ops.evaluate_frame(p, s, ops.observe(p).await)
        .await
        .unwrap();
}
#[tokio::test(start_paused = true)]
async fn graph_preview_confirm_lost_and_no_replays() {
    let mut refusal = json!({"transport":"native_miio","complete":false,"changes":[{"status":"skipped"},{"status":"denied"}]});
    assert!(refused_before_dispatch(&refusal));
    for s in ["verified", "uncertain", "mismatch", "rejected"] {
        refusal["changes"][0]["status"] = json!(s);
        assert!(!refused_before_dispatch(&refusal));
    }
    for (execute, lost, status) in [
        (false, false, "preview"),
        (true, false, "confirmed"),
        (true, true, "unknown"),
    ] {
        let (ops, peer, p, mut s) = mock(execute);
        peer.lost.store(lost, Ordering::Relaxed);
        peer.stamp.store(100, Ordering::Relaxed);
        tick(&ops, &peer, &p, &mut s, 120).await;
        assert_eq!(s.rules[0].status, "waiting_marker");
        peer.stamp.store(200, Ordering::Relaxed);
        tick(&ops, &peer, &p, &mut s, 220).await;
        assert_eq!(s.rules[0].status, status);
        assert_eq!(s.blocked, lost);
        tick(&ops, &peer, &p, &mut s, 320).await;
        let mut restarted = Runtime::new(&p);
        tick(&ops, &peer, &p, &mut restarted, 420).await;
        assert_eq!(peer.sent.load(Ordering::Relaxed), u64::from(execute));
        assert!(!s.snapshot(&p, 420).to_string().contains("proxy."));
    }
}

#[tokio::test(start_paused = true)]
async fn one_graph_can_address_five_bound_children_and_pause_drops_history() {
    let (ops, peer, _, _) = mock(true);
    peer.all_rooms.store(true, Ordering::Relaxed);
    let mut raw = cfg();
    raw["mode"] = json!("execute");
    raw["presets"][0]["steps"]=json!(peer.native_vrf().unwrap().units.iter().map(|u|json!({
        "device":u.name,"deviceKey":u.device_key(Reader::identity(&*peer)),"property":"temperature","value":26
    })).collect::<Vec<_>>());
    let p = policy(&raw);
    let mut state = Runtime::new(&p);
    tick(&ops, &peer, &p, &mut state, 100).await;
    state.pause(&p, 120);
    peer.stamp.store(130, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut state, 150).await;
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
    peer.stamp.store(170, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut state, 200).await;
    assert_eq!(state.rules[0].status, "confirmed");
    assert_eq!(peer.sent.load(Ordering::Relaxed), 5);
    assert_eq!(peer.updated.load(Ordering::Relaxed), 0b11111);
}

#[tokio::test]
async fn disabled_replaced_or_manually_overridden_never_dispatch() {
    for case in [
        "disabled",
        "replaced",
        "manual",
        "external",
        "expired",
        "changed",
        "changed_during_verify",
    ] {
        let (ops, peer, p, mut s) = mock(true);
        tick(&ops, &peer, &p, &mut s, 100).await;
        peer.stamp.store(200, Ordering::Relaxed);
        peer.now.store(210, Ordering::Relaxed);
        match case {
            "disabled" => peer.disabled.store(true, Ordering::Relaxed),
            "replaced" => peer.generation.store(1, Ordering::Relaxed),
            "manual" => ops.manual_climate(&json!({"execute":true,"device":"Study"})),
            "external" => peer.temp.store(24, Ordering::Relaxed),
            _ => {}
        }
        let frame = ops.observe(&p).await;
        match case {
            "expired" => peer.now.store(25000, Ordering::Relaxed),
            "changed" => peer.generation.store(2, Ordering::Relaxed),
            "changed_during_verify" => peer.stamp.store(201, Ordering::Relaxed),
            _ => {}
        }
        ops.evaluate_frame(&p, &mut s, frame).await.unwrap();
        assert_eq!(peer.sent.load(Ordering::Relaxed), 0, "{case}");
    }
}

fn multi(peer: &Peer) -> Policy {
    peer.all_rooms.store(true, Ordering::Relaxed);
    let mut raw = cfg();
    let units = peer.native_vrf().unwrap().units;
    raw["mode"] = json!("execute");
    raw["rules"] = json!([{"id":"first","preset":"night","trigger":{"graph":"abc","variable":"pulse"}},
         {"id":"second","preset":"other","trigger":{"graph":"abc","variable":"another"}},
         {"id":"third","preset":"stop","trigger":{"graph":"abc","variable":"stop"}}]);
    let key = |i: usize| units[i].device_key(Reader::identity(peer));
    raw["presets"][0]["steps"][0]["deviceKey"] = json!(key(0));
    raw["presets"].as_array_mut().unwrap().extend([
        json!({"id":"other","steps":[{"device":"Room2","deviceKey":key(1),"property":"temperature","value":26}]}),
        json!({"id":"stop","steps":[{"device":"Study","deviceKey":key(0),"property":"power","value":false}]}),
    ]);
    peer.variables
        .lock()
        .unwrap()
        .extend([("another".into(), json!(0)), ("stop".into(), json!(0))]);
    policy(&raw)
}

#[tokio::test(start_paused = true)]
async fn distinct_rooms_dispatch_once_and_manual_hold_is_local() {
    for manual in [false, true] {
        let (ops, peer, _, _) = mock(true);
        let p = multi(&peer);
        let mut state = Runtime::new(&p);
        tick(&ops, &peer, &p, &mut state, 1).await;
        if manual {
            ops.manual_climate(&json!({"execute":true,"device":"Study"}))
        }
        peer.stamp.store(110, Ordering::Relaxed);
        peer.variables
            .lock()
            .unwrap()
            .insert("another".into(), json!(120));
        tick(&ops, &peer, &p, &mut state, 130).await;
        assert_eq!(
            state.rules[0].status,
            if manual { "manual_hold" } else { "confirmed" }
        );
        assert_eq!(state.rules[1].status, "confirmed");
        assert_eq!(
            peer.updated.load(Ordering::Relaxed),
            if manual { 2 } else { 3 }
        );
        tick(&ops, &peer, &p, &mut state, 200).await;
        assert_eq!(
            state.rules[1].hold_until, 0,
            "own confirmed write should not appear manual"
        );
        assert_eq!(
            peer.sent.load(Ordering::Relaxed),
            if manual { 1 } else { 2 }
        );
    }
}
#[tokio::test(start_paused = true)]
async fn arbitration_is_per_device_latest_then_stop_in_a_tie() {
    let (ops, peer, _, _) = mock(false);
    let p = multi(&peer);
    for (when, expected) in [(220, true), (210, true), (200, false)] {
        let mut s = Runtime::new(&p);
        let mut b = Ledger::default();
        peer.now.store(100, Ordering::Relaxed);
        let mut f = ops.observe(&p).await;
        f.markers = vec![Some(0), Some(0), Some(0)];
        s.plan(&p, &f, 100, &mut b, &Default::default());
        f.markers = vec![Some(210), Some(215), Some(when)];
        let jobs = s.plan(&p, &f, 240, &mut b, &Default::default());
        assert_eq!(jobs.iter().filter(|j| j.ready()).count(), 2);
        assert_eq!(jobs.iter().find(|j| j.idx == 2).unwrap().ready(), expected);
        assert_eq!(jobs.iter().find(|j| j.idx == 0).unwrap().ready(), !expected);
        assert!(jobs.iter().find(|j| j.idx == 1).unwrap().ready());
        f.markers = vec![Some(0), Some(0), Some(250)];
        b.holds.insert("Study".into(), 60000);
        b.cooldowns.insert("third".into(), 60000);
        let jobs = s.plan(&p, &f, 260, &mut b, &Default::default());
        assert!(
            jobs[0].ready() && jobs[0].stop,
            "explicit graph stop takes priority"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn failed_sample_does_not_hold_or_replay_and_idle_avoids_vrf_poll() {
    let (ops, peer, p, mut s) = mock(true);
    tick(&ops, &peer, &p, &mut s, 100).await;
    peer.now.store(150, Ordering::Relaxed);
    let f = ops.observe_inner(&p, Some(&s)).await;
    assert!(f.reused);
    assert_eq!(peer.reads.load(Ordering::Relaxed), 1);
    peer.stamp.store(200, Ordering::Relaxed);
    peer.unreadable.store(true, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut s, 250).await;
    assert_eq!(s.rules[0].status, "no_fresh_data");
    peer.unreadable.store(false, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut s, 300).await;
    assert_eq!(s.rules[0].hold_until, 0);
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
    peer.stamp.store(350, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut s, 400).await;
    assert_eq!(s.rules[0].status, "confirmed");
}

#[tokio::test(start_paused = true)]
async fn typed_variable_plan_rejects_late_edits_and_out_of_range() {
    for (n, race, expected) in [
        (26, false, "confirmed"),
        (26, true, "trigger_changed"),
        (33, false, "invalid_parameters"),
        (-1, false, "invalid_parameters"),
    ] {
        let (ops, peer, _, _) = mock(true);
        let mut raw = cfg();
        raw["mode"] = json!("execute");
        raw["presets"][0]["steps"][0]["deviceKey"] =
            json!(peer.native_vrf().unwrap().units[0].device_key(Reader::identity(&*peer)));
        raw["rules"][0]["trigger"]["parameters"] = json!({"temperature":"setpoint"});
        let p = policy(&raw);
        let mut s = Runtime::new(&p);
        tick(&ops, &peer, &p, &mut s, 100).await;
        peer.variables
            .lock()
            .unwrap()
            .insert("setpoint".into(), json!(n));
        peer.stamp.store(150, Ordering::Relaxed);
        peer.now.store(200, Ordering::Relaxed);
        let frame = ops.observe(&p).await;
        if race {
            peer.variables
                .lock()
                .unwrap()
                .insert("setpoint".into(), json!(27));
        }
        ops.evaluate_frame(&p, &mut s, frame).await.unwrap();
        assert_eq!(s.rules[0].status, expected);
        assert_eq!(
            peer.sent.load(Ordering::Relaxed),
            u64::from(expected == "confirmed")
        );
    }
}
#[tokio::test(start_paused = true)]
async fn pauses_and_uncertain_writes_survive_restart() {
    let (ops, peer, p, mut s) = mock(true);
    let p = Arc::new(p);
    *ops.automation.policy.lock().unwrap() = Some(p.clone());
    tick(&ops, &peer, &p, &mut s, 100).await;
    let manage = |op: &str| json!({"op":op,"device":"Study","execute":true});
    ops.automation_manage(&manage("pause")).await.unwrap();
    assert!(
        ops.load_ledger()
            .await
            .unwrap()
            .paused
            .contains("device/Study")
    );
    peer.stamp.store(120, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut s, 125).await;
    assert_eq!(s.rules[0].status, "paused");
    ops.automation_manage(&manage("resume")).await.unwrap();
    tick(&ops, &peer, &p, &mut s, 130).await;
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
    peer.stamp.store(150, Ordering::Relaxed);
    peer.lost.store(true, Ordering::Relaxed);
    tick(&ops, &peer, &p, &mut s, 160).await;
    assert!(ops.load_ledger().await.unwrap().blocked.contains("Study"));
    let mut next = Runtime::new(&p);
    *ops.automation.ledger.lock().await = None;
    tick(&ops, &peer, &p, &mut next, 170).await;
    assert_eq!(next.rules[0].status, "review_required");
    ops.automation_manage(&manage("acknowledge")).await.unwrap();
    assert!(ops.load_ledger().await.unwrap().blocked.is_empty());
    tick(&ops, &peer, &p, &mut next, 180).await;
    assert_eq!(peer.sent.load(Ordering::Relaxed), 1);
    assert!(
        ops.automation_manage(&json!({"op":"pause","device":"other"}))
            .await
            .is_err()
    );
}
#[tokio::test]
async fn thermostat_requires_continuous_independent_samples_and_hysteresis() {
    let (ops, peer, _, _) = mock(false);
    let addr = json!({"did":"sensor","siid":3,"piid":1});
    let raw = json!({"hub_did":"12345","poll_seconds":60,"presets":[],"rules":[],
        "comfort":[{"device":"Study","deviceKey":peer.native_vrf().unwrap().units[0].device_key(Reader::identity(&*peer)),
          "mode":0,"target":26,"hysteresis":1.0,"sensor":addr,"min_on_seconds":300,"min_off_seconds":300,"enabled":true}]});
    let mut p = policy(&raw);
    p.expand_comfort().unwrap();
    let mut s = Runtime::new(&p);
    let mut b = Ledger::default();
    let mut f = ops.observe(&p).await;
    let sensor = p.comfort[0].sensor.clone();
    f.ac["devices"][0]["power"] = json!(false);
    for minute in 0..=9 {
        f.start = minute * 60000 + 1;
        if minute == 2 {
            f.sensors.clear()
        } else {
            f.sensors
                .insert(sensor.clone(), json!(if minute == 8 { 26 } else { 28 }));
        }
        let jobs = s.plan(&p, &f, f.start, &mut b, &Default::default());
        assert_eq!(
            jobs[0].status,
            match minute {
                2 => "no_fresh_data",
                8 => "deadband",
                9 => "ready",
                _ => "minimum_cycle",
            }
        );
        if minute == 9 {
            assert_eq!(jobs[0].steps.len(), 3);
        }
    }
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
}
#[tokio::test]
async fn isolated_simulation_and_static_lint_have_no_writes() {
    let (ops, peer, p, _) = mock(false);
    *ops.automation.policy.lock().unwrap() = Some(Arc::new(p));
    let sample = json!({"name":"Study","power":true,"temperature":25,"roomTemperature":22,"mode":0,"fan":1,"fault":0});
    let args = json!({"op":"simulate","snapshot":{"frames":[{"at":100,"ac":[sample]},{"at":200,"ac":[sample],"markers":{"rule1":180}}]}});
    let report = ops.automation_inspect(&args).await.unwrap();
    assert_eq!(report["recent"][1]["status"], "ready");
    assert_eq!(report["execute"], false);
    assert_eq!(peer.reads.load(Ordering::Relaxed), 0);
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
    assert_eq!(
        lint_automation(cfg().to_string().as_bytes()).unwrap()["valid"],
        true
    );
}

#[tokio::test(start_paused = true)]
async fn cross_graph_lost_marker_never_authorizes_an_older_start() {
    for case in [
        "unknown",
        "disabled",
        "re_enabled",
        "recovered",
        "tie_on_recovery",
        "independent",
    ] {
        let (ops, peer, _, _) = mock(true);
        let mut p = multi(&peer);
        p.rules[2].trigger.as_mut().unwrap().graph = "secondary".parse().unwrap();
        let mut state = Runtime::new(&p);
        peer.secondary_disabled
            .store(matches!(case, "disabled" | "re_enabled"), Ordering::Relaxed);
        peer.variables
            .lock()
            .unwrap()
            .insert("stop".into(), Value::Null);
        tick(&ops, &peer, &p, &mut state, 100).await;
        peer.stamp.store(150, Ordering::Relaxed);
        if matches!(case, "recovered" | "tie_on_recovery") {
            peer.variables.lock().unwrap().insert(
                "stop".into(),
                json!(if case == "recovered" { 170 } else { 150 }),
            );
        }
        if case == "independent" {
            peer.variables
                .lock()
                .unwrap()
                .insert("another".into(), json!(155));
        }
        peer.now.store(200, Ordering::Relaxed);
        let frame = ops.observe(&p).await;
        if case == "re_enabled" {
            peer.secondary_disabled.store(false, Ordering::Relaxed);
        }
        ops.evaluate_frame(&p, &mut state, frame).await.unwrap();
        assert_eq!(
            peer.updated.load(Ordering::Relaxed),
            match case {
                "disabled" => 1,
                "independent" => 2,
                _ => 0,
            },
            "{case}"
        );
        tick(&ops, &peer, &p, &mut state, 220).await;
        assert_eq!(
            peer.sent.load(Ordering::Relaxed),
            u64::from(matches!(case, "disabled" | "independent"))
        );
    }
}
#[tokio::test]
async fn confirmed_stop_survives_missing_competing_start() {
    let (ops, peer, _, _) = mock(true);
    let mut p = multi(&peer);
    p.rules[2].trigger.as_mut().unwrap().graph = "secondary".parse().unwrap();
    let mut state = Runtime::new(&p);
    peer.variables
        .lock()
        .unwrap()
        .insert("pulse".into(), Value::Null);
    tick(&ops, &peer, &p, &mut state, 100).await;
    peer.variables
        .lock()
        .unwrap()
        .insert("stop".into(), json!(150));
    peer.now.store(200, Ordering::Relaxed);
    let f = ops.observe(&p).await;
    let mut b = Ledger::default();
    let jobs = state.plan(&p, &f, 200, &mut b, &Default::default());
    let stop = jobs.iter().find(|j| j.idx == 2).unwrap();
    assert!(stop.ready() && stop.stop);
    assert!(
        ops.validate_pulse(&p, &f, stop, p.rules[2].trigger.as_ref().unwrap())
            .await
    );
}

#[tokio::test]
async fn overnight_thermostat_blocks_vacant_and_opposing_starts() {
    let (ops, peer, _, _) = mock(false);
    let raw = json!({"hub_did":"12345","poll_seconds":60,"presets":[],"rules":[],
        "comfort":[{"device":"Study","deviceKey":peer.native_vrf().unwrap().units[0].device_key(Reader::identity(&*peer)),
          "mode":0,"target":26,"hysteresis":1.0,"sensor":{"did":"sensor","siid":3,"piid":1},
          "night":{"start_minute":1320,"end_minute":420,"target":27,"fan":1},
          "min_on_seconds":300,"min_off_seconds":300,"occupancy":{"did":"presence","siid":2,"piid":1},"adaptive":true,"coordinate":true,"enabled":true}]});
    let mut p = policy(&raw);
    p.expand_comfort().unwrap();
    let n = p.comfort[0].night.as_ref().unwrap();
    assert!(!n.active(13 * 3600000));
    assert!(n.active(14 * 3600000));
    assert!(!n.active(23 * 3600000));
    let mut s = Runtime::new(&p);
    let mut b = Ledger::default();
    let mut f = ops.observe(&p).await;
    f.ac["complete"] = json!(true);
    f.ac["devices"][0]["power"] = json!(false);
    let mut other = f.ac["devices"][0].clone();
    other["name"] = json!("Other");
    other["mode"] = json!(1);
    f.ac["devices"].as_array_mut().unwrap().push(other);
    for minute in 0..=8 {
        f.start = 15 * 3600000 + minute * 60000;
        f.sensors.insert(p.comfort[0].sensor.clone(), json!(29));
        f.sensors
            .insert(p.comfort[0].occupancy.clone().unwrap(), json!(minute > 0));
        f.ac["devices"][1]["power"] = json!(minute == 1);
        let jobs = s.plan(&p, &f, f.start, &mut b, &Default::default());
        if minute == 0 {
            assert_eq!(jobs[0].status, "vacant_start_blocked")
        }
        if minute == 1 {
            assert_eq!(jobs[0].status, "opposing_vrf_mode")
        }
        if minute == 8 {
            assert_eq!(jobs[0].status, "ready");
            assert_eq!(jobs[0].steps.len(), 4);
        }
    }
    assert_eq!(peer.sent.load(Ordering::Relaxed), 0);
}
