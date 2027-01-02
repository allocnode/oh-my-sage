//! Installation-scoped automations. Every physical address is supplied by
//! the private policy. Dynamic requests only set explicitly allowed fields.
mod config;
mod evaluation;
mod inspect;
mod ledger;
mod planning;
#[cfg(test)]
mod tests;

use self::{config::*, evaluation::*, ledger::Ledger, planning::Proposal};
use super::{Connected, Operations};
pub use inspect::lint_automation;
use mijia_rules::text::Context;
use mijia_service::{
    Error, Result,
    control::Address,
    inventory::graph_list,
    plan::{Intent, VariableEdit},
    ports::ReadMethod,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};

#[derive(Default)]
pub(super) struct Automation {
    pub(super) settings: Option<(Option<String>, Option<String>)>,
    running: AtomicBool,
    manual: Mutex<BTreeMap<String, u64>>,
    policy: Mutex<Option<Arc<Policy>>>,
    ledger: tokio::sync::Mutex<Option<Ledger>>,
    status: Mutex<Option<Value>>,
}
#[derive(Default)]
struct Record {
    gate: Gate,
    hold_until: u64,
    last_reset: u64,
    power: Option<(bool, u64)>,
    baseline: Option<(f64, u64)>,
    band_extra: f64,
    last_sample: Option<u64>,
    status: &'static str,
}
struct Runtime {
    rules: Vec<Record>,
    history: VecDeque<Value>,
    previous: Value,
    last_session: Option<Arc<Connected>>,
    blocked: bool,
    signal_cursor: String,
    sampled: u64,
    path: Option<std::path::PathBuf>,
}
impl Runtime {
    fn new(policy: &Policy) -> Self {
        Self {
            rules: policy.rules.iter().map(|_| Record::default()).collect(),
            history: VecDeque::new(),
            previous: Value::Null,
            last_session: None,
            blocked: false,
            signal_cursor: String::new(),
            sampled: 0,
            path: None,
        }
    }
    fn pause(&mut self, policy: &Policy, now: u64) {
        self.signal_cursor.clear();
        self.last_session = None;
        self.previous = Value::Null;
        for (i, rule) in policy.rules.iter().enumerate() {
            self.rules[i].gate.reset();
            self.rules[i].power = None;
            self.update(i, rule, now, "paused", None);
        }
    }
    fn update(
        &mut self,
        index: usize,
        rule: &Rule,
        now: u64,
        status: &'static str,
        stamp: Option<u64>,
    ) {
        if self.rules[index].status != status
            || stamp.is_some()
            || matches!(status, "preview" | "confirmed")
        {
            self.rules[index].status = status;
            if self.history.len() >= 32 {
                self.history.pop_front();
            }
            self.history
                .push_back(json!({"at":now,"rule":rule.id,"status":status,"requestAt":stamp}));
        }
    }
    fn snapshot(&self, policy: &Policy, now: u64) -> Value {
        let rules=policy.rules.iter().zip(&self.rules).map(|(r,state)|
            json!({"id":r.id,"preset":r.preset,"graphTrigger":r.trigger.is_some(),"variable":r.trigger.as_ref().map(|t| t.variable.as_str()),"graph":r.trigger.as_ref().map(|t|t.graph.as_str()),"eventTrigger":r.signal.is_some(),
              "parameterized":r.trigger.as_ref().is_some_and(|t|t.parameters.is_some()),"conditions":r.conditions.len(),
              "status":state.status,"manualUntil":state.hold_until})
        ).collect::<Vec<_>>();
        let presets = policy
            .presets
            .iter()
            .map(|p| {
                json!({
                    "id":p.id,"steps":p.steps.len(),"actions":p.steps.iter().map(|s|json!({"device":s.device,"property":s.property,"value":s.value})).collect::<Vec<_>>(),"ready":prepared(p,&self.previous).is_some(),
                    "units":p.steps.iter().map(|s|s.device.as_str()).filter(|d|!d.starts_with("proxy.")&&!d.contains("://")).collect::<std::collections::BTreeSet<_>>()
                })
            })
            .collect::<Vec<_>>();
        json!({"mode":policy.mode,"pollSeconds":policy.poll_seconds,"sampledAt":now,"observedAt":self.sampled,
            "blocked":self.blocked,"presets":presets,"rules":rules,"recent":self.history,
            "thermometers":policy.thermometers,"comfort":policy.comfort})
    }
}

const MAX_SAMPLE_MS: u64 = 12_000;
struct Frame {
    start: u64,
    ac: Value,
    sensors: Sensors,
    session: Option<Arc<Connected>>,
    markers: Vec<Option<u64>>,
    disabled_graphs: BTreeSet<String>,
    parameters: Vec<Value>,
    reused: bool,
}
fn same_session(a: &Option<Arc<Connected>>, b: &Option<Arc<Connected>>) -> bool {
    match (a, b) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}
// An explicit preflight refusal is not a lost acknowledgement. A partial
// or ambiguous write still suspends the worker for review.
fn refused_before_dispatch(v: &Value) -> bool {
    v["transport"] == "native_miio"
        && v["complete"] == false
        && v["changes"].as_array().is_some_and(|rows| {
            rows.iter().any(|r| r["status"] == "denied")
                && rows
                    .iter()
                    .all(|r| matches!(r["status"].as_str(), Some("denied" | "skipped")))
        })
}
fn within(now: u64, start: u64, budget: u64) -> bool {
    now >= start && now - start <= budget
}

fn pause_requested(path: &std::path::Path) -> bool {
    // The companion path is supplied by the installer. Never read its contents.
    !matches!(path.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

impl Operations {
    /// The installer may provide an isolated settings file. In that case never
    /// mix process variables with its pinned identity or policy path.
    pub(super) async fn climate_policy(&self, args: &Value) -> Result<Value> {
        let a = &args["automation"];
        let write = args["execute"] == true;
        let op = a["op"].as_str().unwrap_or_default();
        if args
            .as_object()
            .is_none_or(|map| map.keys().any(|k| k != "automation" && k != "execute"))
            || write != matches!(op, "pause" | "resume" | "acknowledge")
        {
            return Err(Error::Invalid("automation operation or execute flag"));
        }
        let report = if write {
            self.automation_manage(a).await?
        } else if op == "status" {
            self.automation_status().await?
        } else {
            self.automation_inspect(a).await?
        };
        Ok(
            json!({"route":"vrf_lan","localOnly":true,"devices":[],"count":0,"complete":true,"execute":write,"automation":report}),
        )
    }

    pub fn with_automation(mut self, file: Option<String>, trusted: Option<String>) -> Self {
        self.automation.settings = Some((file, trusted));
        self
    }

    pub(super) fn manual_climate(&self, args: &Value) {
        if args["execute"] != true {
            return;
        }
        let Some(roster) = self.reader.as_ref().and_then(|r| r.native_vrf()) else {
            return;
        };
        let now = self.clock.millis();
        let mut entries = self
            .automation
            .manual
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for item in args
            .get("steps")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(args))
        {
            let Some(name) = item["device"].as_str() else {
                continue;
            };
            for d in &roster.units {
                if d.name == name || d.name.strip_suffix("空调") == Some(name) {
                    entries.insert(d.name.clone(), now);
                }
            }
        }
    }
    fn manually_changed(&self, job: &Proposal) -> bool {
        let latest = self
            .automation
            .manual
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        job.targets
            .iter()
            .filter_map(|d| latest.get(d))
            .copied()
            .max()
            .unwrap_or(0)
            != job.manual
    }
    pub(super) async fn automation_status(&self) -> Result<Value> {
        Ok(self
            .automation
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| json!({"mode":"off","rules":[],"presets":[],"recent":[]})))
    }

    fn publish_automation(&self, report: Value) {
        *self
            .automation
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(report);
    }

    pub async fn watch_automation(self: Arc<Self>) {
        let (file, trusted) = self.automation.settings.clone().unwrap_or_else(|| {
            (
                std::env::var("MIJIA_AUTOMATION_FILE").ok(),
                std::env::var("MIJIA_TRUSTED_HUB_DID").ok(),
            )
        });
        let Some(path) = file else {
            return;
        };
        if self.automation.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(trusted) = trusted else { return };
        let mut loaded = None;
        let mut active: Option<Runtime> = None;
        loop {
            // Read a bounded, private policy each tick and again before emission.
            // Never execute an old policy while its replacement is invalid.
            let file = std::path::PathBuf::from(&path);
            let pause_file = std::path::PathBuf::from(format!("{path}.paused"));
            let Some(policy) = load_policy(&file, &trusted).await else {
                self.automation
                    .policy
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                self.publish_automation(
                    json!({"mode":"off","error":"invalid_private_policy","paused":true}),
                );
                active = None;
                sleep(Duration::from_secs(5)).await;
                continue;
            };
            if self.reader.as_ref().and_then(|r| r.native_vrf()).is_none() {
                self.publish_automation(json!({"mode":"off","error":"native_vrf_required"}));
                return;
            }
            if active.is_none() || loaded != Some(policy.digest) {
                let mut state = Runtime::new(&policy);
                state.path = Some(file.clone());
                let mut guard = self.automation.ledger.lock().await;
                if let Ok(book) = self.load_ledger().await {
                    state.history = book.history.iter().rev().take(32).cloned().collect();
                    state.history.make_contiguous().reverse();
                    state.blocked = !book.blocked.is_empty();
                    *guard = Some(book);
                } else {
                    guard.take();
                    drop(guard);
                    self.publish_automation(json!({"mode":"off","error":"automation_storage_unavailable","paused":true}));
                    sleep(Duration::from_secs(5)).await;
                    continue;
                }
                *self
                    .automation
                    .policy
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&policy));
                active = Some(state);
                loaded = Some(policy.digest);
            }
            let state = active.as_mut().expect("initialized runtime");
            let frame = if pause_requested(&pause_file) {
                None
            } else {
                let mut frame = self.observe_inner(&policy, Some(state)).await;
                self.collect_signals(&policy, state, &mut frame).await;
                Some(frame)
            };
            let paused = if let Some(frame) = frame
                && !pause_requested(&pause_file)
            {
                if self.evaluate_frame(&policy, state, frame).await.is_err() {
                    self.publish_automation(json!({"mode":"off","error":"automation_storage_unavailable","paused":true}));
                    active = None;
                    sleep(Duration::from_secs(5)).await;
                    continue;
                }
                false
            } else {
                state.pause(&policy, self.clock.millis());
                true
            };
            let mut report = state.snapshot(&policy, self.clock.millis());
            report["paused"] = json!(paused);
            self.publish_automation(report);
            sleep(Duration::from_secs(policy.poll_seconds)).await;
        }
    }
    fn verified_session(&self) -> Option<Arc<Connected>> {
        let active = self.connected().ok()?;
        let hub = &active.inventory.lease().hub;
        (hub.is_connected() && hub.identity() == Some(self.reader.as_ref()?.identity()))
            .then_some(active)
    }

    async fn marker(session: &Connected, t: &Trigger) -> Option<u64> {
        mijia_service::query::request_timestamp(
            session.inventory.lease().hub.as_ref(),
            &t.graph,
            &t.variable,
        )
        .await
        .ok()
    }

    async fn parameters(session: &Connected, t: &Trigger) -> Option<Value> {
        let mut values = json!({});
        for (key, id) in t.parameters.as_ref()?.variables() {
            let scope = t.graph.scope();
            let v = session
                .inventory
                .lease()
                .hub
                .read(
                    ReadMethod::GetVarValue,
                    json!({"scope":scope,"id":id}),
                    Duration::from_secs(2),
                )
                .await
                .ok()?;
            if v.get("scope").is_some_and(|x| x != scope.as_str())
                || v.get("id").is_some_and(|x| x != id.as_str())
            {
                return None;
            }
            let n = v["value"]
                .as_i64()
                .or_else(|| v["value"].as_str()?.parse::<i64>().ok())?;
            values[key] = json!(n);
        }
        Some(values)
    }
    #[cfg(test)]
    async fn observe(&self, p: &Policy) -> Frame {
        self.observe_inner(p, None).await
    }
    async fn observe_inner(&self, policy: &Policy, previous: Option<&Runtime>) -> Frame {
        let start = self.clock.millis();
        let mut frame = Frame {
            start,
            ac: Value::Null,
            sensors: Sensors::new(),
            session: None,
            markers: vec![None; policy.rules.len()],
            disabled_graphs: BTreeSet::new(),
            parameters: vec![Value::Null; policy.rules.len()],
            reused: false,
        };
        let mut ports = Vec::<Address>::new();
        for a in policy
            .rules
            .iter()
            .flat_map(|r| &r.conditions)
            .filter_map(|c| c.sensor.as_ref())
            .chain(
                policy
                    .comfort
                    .iter()
                    .filter(|c| c.enabled)
                    .flat_map(|c| std::iter::once(&c.sensor).chain(c.occupancy.as_ref())),
            )
        {
            if !ports.contains(a) {
                ports.push(a.clone())
            }
        }
        let ac = async {
            self.device_control("mijia_climate", &json!({"execute":false}))
                .await
                .unwrap_or_default()
        };
        let sensors = async {
            if !ports.is_empty()
                && let Some(reader) = &self.reader
                && reader.native_hub()
                && self.native_allowed(reader.as_ref()).is_ok()
                && let Ok(reply) = reader
                    .fetch(json!({"op":"read","allowHa":false,"items":ports}))
                    .await
            {
                return sensor_values(&reply, &ports);
            }
            Sensors::new()
        };
        let markers = async {
            if policy.rules.iter().all(|r| r.trigger.is_none()) {
                return;
            }
            let Some(active) = self.verified_session() else {
                return;
            };
            let Ok(graphs) = graph_list(active.inventory.lease().hub.as_ref()).await else {
                return;
            };
            // A missing read on an enabled (or unknown) graph is not
            // equivalent to a deliberately disabled automation.
            frame.disabled_graphs.extend(
                graphs
                    .iter()
                    .filter(|g| g["enable"] == false)
                    .filter_map(|g| g["id"].as_str().map(str::to_owned)),
            );
            for (i, r) in policy.rules.iter().enumerate() {
                if let Some(t) = &r.trigger
                    && graphs
                        .iter()
                        .any(|g| g["id"] == t.graph.as_str() && g["enable"] == true)
                {
                    frame.markers[i] = Self::marker(&active, t).await;
                    if t.parameters.is_some()
                        && frame.markers[i].is_some_and(|m| {
                            m > 0 && within(self.clock.millis(), m, t.max_age_seconds * 1000)
                        })
                    {
                        frame.parameters[i] =
                            Self::parameters(&active, t).await.unwrap_or_default();
                    }
                }
            }
            frame.session = Some(active);
        };
        if policy.mixed() || previous.is_none() {
            let (ac, sensors, _) = tokio::join!(
                timeout(Duration::from_secs(10), ac),
                timeout(Duration::from_secs(10), sensors),
                timeout(Duration::from_secs(8), markers)
            );
            frame.ac = ac.unwrap_or_default();
            frame.sensors = sensors.unwrap_or_default();
        } else {
            let _ = timeout(Duration::from_secs(8), markers).await;
            // Marker-only policies can idle without saturating the VRF bus.
            // A candidate *always* takes a new reading, including after a gap.
            if let Some(last) = previous.filter(|s| {
                s.previous["complete"] == true
                    && within(start, s.sampled, 60_000)
                    && frame.markers.iter().flatten().all(|&m| m <= s.sampled)
            }) {
                frame.ac = last.previous.clone();
                frame.reused = true;
            } else {
                frame.ac = timeout(Duration::from_secs(10), ac)
                    .await
                    .unwrap_or_default();
            }
        }
        if frame.session.is_none() || !same_session(&frame.session, &self.verified_session()) {
            frame.markers.fill(None);
            frame.session = None;
        }
        frame
    }

    async fn collect_signals(&self, policy: &Policy, state: &mut Runtime, frame: &mut Frame) {
        if policy.rules.iter().all(|r| r.signal.is_none()) {
            return;
        }
        let previous = std::mem::take(&mut state.signal_cursor);
        let Some(reader) = self
            .reader
            .as_deref()
            .filter(|r| r.native_hub() && self.native_allowed(*r).is_ok())
        else {
            return;
        };
        let Ok(Ok(page)) = timeout(
            Duration::from_secs(1),
            reader.fetch(json!({"op":"signals","cursor":previous})),
        )
        .await
        else {
            return;
        };
        let Some(cursor) = page["cursor"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
        else {
            return;
        };
        state.signal_cursor = cursor.into();
        // Prime the first frame with zero instead of a historical button.
        // A discontinuity on any later page uses None and disarms the gate.
        let ok = continuous(&page, &previous);
        for (i, r) in policy.rules.iter().enumerate() {
            if let Some(signal) = &r.signal {
                frame.markers[i] = if previous.is_empty() {
                    Some(0)
                } else if ok {
                    signal_marker(&page, signal)
                } else {
                    None
                };
            }
        }
    }

    async fn evaluate_frame(
        &self,
        policy: &Policy,
        state: &mut Runtime,
        frame: Frame,
    ) -> Result<()> {
        let mut guard = self.automation.ledger.lock().await;
        if guard.is_none() {
            *guard = Some(self.load_ledger().await?)
        }
        let book = guard
            .as_mut()
            .ok_or(Error::Storage("automation unavailable"))?;
        let snapshot = book.clone();
        if !same_session(&frame.session, &state.last_session) {
            for (i, _) in policy
                .rules
                .iter()
                .enumerate()
                .filter(|(_, r)| r.trigger.is_some())
            {
                state.rules[i].gate.reset();
            }
        }
        state.last_session = frame.session.clone();
        let now = self.clock.millis();
        book.holds.retain(|_, end| *end > now);
        book.cooldowns.retain(|_, end| *end > now);
        let manual = self
            .automation
            .manual
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let jobs = state.plan(policy, &frame, now, book, &manual);
        if !frame.reused {
            state.previous = frame.ac.clone();
            state.sampled = frame.start;
        }
        for job in jobs {
            let i = job.idx;
            let rule = &policy.rules[i];
            let execute = policy.mode == Mode::Execute;
            let mut status = job.status;
            if job.ready() {
                if frame.reused
                    || book.reset_after(rule, policy.preset(rule).expect("valid preset"))
                        >= frame.start
                {
                    status = "expired";
                } else {
                    if execute {
                        // Only the affected devices are quarantined after a crash
                        // or an ambiguous acknowledgement. Never resend on recovery.
                        book.blocked.extend(job.targets.iter().cloned());
                        self.persist_ledger(book).await?;
                    }
                    let (outcome, result) = self.dispatch(policy, state, &frame, &job).await;
                    status = outcome;
                    if let Some(reply) = result {
                        merge_observed(&mut state.previous, &reply);
                    }
                    if !matches!(status, "unknown" | "feedback_unconfirmed") {
                        for d in &job.targets {
                            book.blocked.remove(d);
                        }
                    }
                    if matches!(
                        status,
                        "confirmed" | "preview" | "unknown" | "feedback_unconfirmed"
                    ) {
                        let until = self
                            .clock
                            .millis()
                            .saturating_add(rule.cooldown_seconds * 1000);
                        book.cooldowns.insert(rule.id.clone(), until);
                    }
                }
            }
            if job.stamp.is_some()
                && status != "ready"
                && !job.ready()
                && execute
                && matches!(
                    status,
                    "conflict"
                        | "superseded"
                        | "invalid_parameters"
                        | "cooldown"
                        | "manual_hold"
                        | "no_fresh_data"
                )
                && let Some(t) = &rule.trigger
                && t.feedback_request.is_some()
                && policy_current(policy, state).await
            {
                let _ = self.feedback(&frame, i, t, false).await;
            }
            let at = self.clock.millis();
            if state.rules[i].status != status
                || job.stamp.is_some()
                || matches!(status, "preview" | "confirmed")
            {
                state.update(i, rule, at, status, job.stamp);
                if let Some(v) = state.history.back() {
                    book.append(v.clone())
                }
            }
        }
        state.blocked = !book.blocked.is_empty();
        if &snapshot != book {
            self.persist_ledger(book).await?
        }
        Ok(())
    }
    async fn current_marker(
        &self,
        frame: &Frame,
        i: usize,
        t: &Trigger,
        disabled: &[&str],
    ) -> bool {
        let Some(active) = &frame.session else {
            return false;
        };
        if !same_session(&frame.session, &self.verified_session()) {
            return false;
        }
        let Ok(graphs) = graph_list(active.inventory.lease().hub.as_ref()).await else {
            return false;
        };
        if disabled
            .iter()
            .any(|&id| !graphs.iter().any(|g| g["id"] == id && g["enable"] == false))
        {
            return false;
        }
        if !graphs
            .iter()
            .any(|g| g["id"] == t.graph.as_str() && g["enable"] == true)
        {
            return false;
        }
        let Some(stamp) = Self::marker(active, t).await else {
            return false;
        };
        Some(stamp) == frame.markers[i]
            && within(self.clock.millis(), stamp, t.max_age_seconds * 1000)
            && same_session(&frame.session, &self.verified_session())
    }
    async fn feedback(&self, frame: &Frame, i: usize, t: &Trigger, ok: bool) -> bool {
        let Some(id) = &t.feedback else { return true };
        let Some(active) = &frame.session else {
            return false;
        };
        for (key, value) in std::iter::once((id, json!(if ok { 1 } else { -1 }))).chain(
            t.feedback_request
                .iter()
                .map(|v| (v, json!(frame.markers[i]))),
        ) {
            if !self.current_marker(frame, i, t, &[]).await {
                return false;
            }
            let scope = t.graph.scope();
            let intent = Intent::Variable(VariableEdit::Set {
                scope: scope.clone(),
                id: key.clone(),
                value,
            });
            if active
                .writer
                .execute(&intent, &Context::empty(scope), false)
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }
    async fn validate_pulse(
        &self,
        policy: &Policy,
        frame: &Frame,
        job: &Proposal,
        t: &Trigger,
    ) -> bool {
        let Some(active) = &frame.session else {
            return false;
        };
        if t.parameters.is_some()
            && Self::parameters(active, t).await.as_ref() != Some(&frame.parameters[job.idx])
        {
            return false;
        }
        let mut disabled = Vec::new();
        // Another target selector may have changed after collection. If a
        // competing marker is newer, do not send the older command.
        for (i, other) in policy.rules.iter().enumerate() {
            if i == job.idx
                || !policy
                    .preset(other)
                    .is_some_and(|p| p.steps.iter().any(|s| job.targets.contains(&s.device)))
            {
                continue;
            }
            if let Some(other) = &other.trigger {
                if frame.markers[i].is_none() {
                    if job.stop {
                        continue;
                    }
                    if !frame.disabled_graphs.contains(other.graph.as_str()) {
                        return false;
                    }
                    disabled.push(other.graph.as_str());
                    continue;
                }
                // A gate that has just recovered from a lost sample primes its
                // latest marker without firing it. Never let an older command
                // overtake that newer request during recovery.
                if frame.markers[i] > job.stamp || (!job.stop && frame.markers[i] == job.stamp) {
                    return false;
                }
                let Some(now) = Self::marker(active, other).await else {
                    if job.stop {
                        continue;
                    }
                    return false;
                };
                if Some(now) != frame.markers[i] {
                    return false;
                }
            }
        }
        self.current_marker(frame, job.idx, t, &disabled).await
    }
    async fn dispatch(
        &self,
        policy: &Policy,
        state: &Runtime,
        frame: &Frame,
        job: &Proposal,
    ) -> (&'static str, Option<Value>) {
        let r = &policy.rules[job.idx];
        let execute = policy.mode == Mode::Execute;
        if let Some(t) = &r.trigger
            && !self.validate_pulse(policy, frame, job, t).await
        {
            return ("trigger_changed", None);
        }
        if !policy_current(policy, state).await {
            return ("policy_changed", None);
        }
        if let Some(age) = r.pulse_age()
            && !job
                .stamp
                .is_some_and(|t| within(self.clock.millis(), t, age * 1000))
        {
            return ("expired", None);
        }
        if !within(self.clock.millis(), frame.start, MAX_SAMPLE_MS) {
            return ("expired", None);
        }
        let Some(reader) = self.reader.as_deref() else {
            return ("no_reader", None);
        };
        let reply = {
            let Ok(_bus) = self.native.climate.try_write() else {
                return ("bus_busy", None);
            };
            if self.native_allowed(reader).is_err() {
                return ("paused", None);
            }
            if self.manually_changed(job) {
                return ("manual_hold", None);
            }
            let reply = mijia_service::control::climate::native(
                reader,
                &json!({"steps":job.steps,"execute":execute}),
            )
            .await;
            if let Ok(v) = &reply {
                self.record_climate(reader, v).await
            }
            reply
        };
        let ok = reply
            .as_ref()
            .is_ok_and(|v| v["complete"] == true && v["transport"] == "native_miio");
        let denied = reply.as_ref().is_ok_and(refused_before_dispatch);
        if !execute {
            return (if ok { "preview" } else { "preview_denied" }, None);
        }
        let result = reply.ok().filter(|_| ok);
        if let Some(t) = &r.trigger
            && !self.feedback(frame, job.idx, t, ok).await
        {
            return ("feedback_unconfirmed", result);
        }
        (
            if ok {
                "confirmed"
            } else if denied {
                "denied"
            } else {
                "unknown"
            },
            result,
        )
    }
}

async fn load_policy(file: &std::path::Path, trusted: &str) -> Option<Arc<Policy>> {
    let (path, hub) = (file.to_owned(), trusted.to_owned());
    tokio::task::spawn_blocking(move || Policy::load(&path, &hub).map(Arc::new))
        .await
        .ok()
        .flatten()
}
async fn policy_current(policy: &Policy, state: &Runtime) -> bool {
    let Some(file) = &state.path else { return true };
    let pause = std::path::PathBuf::from(format!("{}.paused", file.display()));
    !pause_requested(&pause)
        && load_policy(file, &policy.hub_did)
            .await
            .is_some_and(|p| p.digest == policy.digest)
}
fn merge_observed(baseline: &mut Value, reply: &Value) {
    if let Some(rows) = baseline["devices"].as_array_mut() {
        for row in rows {
            if let Some(reconciled) = reply["devices"]
                .as_array()
                .and_then(|list| list.iter().find(|d| d["deviceKey"] == row["deviceKey"]))
            {
                *row = reconciled.clone();
            }
        }
    }
}
