//! Observations use only the read channel. Optional local controls require
//! a separate key and a typed command prepared by the control service.
use crate::{
    Error, Result, directory,
    inventory::Inventory,
    ports::{Clock, HubIdentity, Operation},
    samples::{Archive, ArchivedPoint, FaultMapping, HistoryQuery, Samples},
    selection, trace,
};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

pub trait Reader: Send + Sync {
    /// Start native background workers after the server successfully binds.
    /// No Geek Edition session or account login is needed for this operation.
    fn start_native(&self) {}
    /// Only the independent, pinned gateway transport can qualify.
    fn native_hub(&self) -> bool {
        false
    }
    fn identity(&self) -> HubIdentity;
    /// Only a natively provisioned transport can serve VRF without a Geek session.
    fn native_vrf(&self) -> Option<crate::control::climate::VrfRoster> {
        None
    }
    /// Recheck the expected property on the same authenticated bus before sending.
    fn control_vrf(
        &self,
        _command: crate::control::Command,
        _before: Value,
    ) -> Operation<'_, Value> {
        Box::pin(async { Err(Error::NotSent("VRF control disabled")) })
    }
    fn fetch(&self, request: Value) -> Operation<'_, Value>;
    fn allows(&self, _address: &crate::control::Address) -> bool {
        false
    }
    fn control(&self, _command: crate::control::Command) -> Operation<'_, Value> {
        Box::pin(async { Err(Error::NotSent("control disabled")) })
    }
}

type Key = (String, u64, u64);
type Receiver = watch::Receiver<Option<Arc<Value>>>;
type Sender = watch::Sender<Option<Arc<Value>>>;
const BATCH: usize = 32;

fn key(v: &Value) -> Option<Key> {
    Some((
        v["did"].as_str()?.into(),
        v["siid"].as_u64()?,
        v["piid"].as_u64()?,
    ))
}
fn stamp(v: &Value) -> u64 {
    v["observedAt"]
        .as_u64()
        .or_else(|| v["readAt"].as_u64())
        .unwrap_or(0)
}
fn scalar(v: &Value) -> bool {
    v.is_boolean()
        || v.as_f64().is_some_and(f64::is_finite)
        || v.as_str().is_some_and(|s| s.len() <= 4096)
}
fn failed(code: &str, now: u64) -> Value {
    json!({"error":code,"source":"unavailable","readAt":now,"stale":true})
}

// This firmware sometimes reports the boolean false for the single declared
// no-fault code. A true flag does not identify a numeric fault code.
fn normalize_fault(model: &str, row: &mut Value) {
    if model == "xiaomi.pet_waterer.70m2"
        && row["serviceName"] == "pet-drinking-fountain"
        && row["siid"] == 2
        && row["piid"] == 1
        && row["name"] == "fault"
        && row["dtype"] == "uint8"
        && row["value"].is_boolean()
        && matches!(row["source"].as_str(), Some("hub" | "hub_event"))
        && row["list"].as_array().is_some_and(|entries| {
            entries.iter().any(|e| {
                e["value"] == 0
                    && e["description"]
                        .as_str()
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("no faults"))
            })
        })
    {
        if row["value"] == true {
            FaultMapping::ActiveWithoutCode.mark(row);
        } else {
            row["value"] = json!(0);
            FaultMapping::FromFalse.mark(row);
        }
    }
}

// A broad home scan should not spend its deadline reading device serial
// numbers and firmware, or exhaust the budget on one device's settings.
// The explicit address list and rule references always keep their original order.
fn focus_state(devices: &mut [Value]) -> usize {
    const NAMES: &[&str] = &[
        "occupancy-status",
        "contact-state",
        "temperature",
        "volume",
        "on",
        "target-temperature",
        "brightness",
        "relative-humidity",
        "color-temperature",
        "battery-level",
        "illumination-degree",
        "motion-state",
        "status",
        "fault",
        "electric-power",
        "power-consumption",
        "mode",
        "fan-level",
        "playing-state",
        "mute",
        "illumination",
        "air-quality",
        "pm2.5-density",
        "co2-density",
        "current-position",
        "water-shortage-status",
        "filter-life-level",
        "no-motion-duration",
    ];
    let mut total = 0;
    for device in devices {
        let Some(props) = device["properties"].as_array_mut() else {
            continue;
        };
        let original = props.len();
        props.retain(|p| {
            p.get("error").is_none()
                && p["serviceName"] != "device-information"
                && !matches!(
                    p["name"].as_str(),
                    Some(
                        "manufacturer"
                            | "model"
                            | "serial-number"
                            | "serial-no"
                            | "firmware-revision"
                            | "name"
                    )
                )
        });
        let rank = |p: &Value| {
            NAMES
                .iter()
                .position(|name| p["name"] == *name)
                .unwrap_or(usize::MAX)
        };
        props.sort_by_key(|p| (p["serviceName"] == "indicator-light", rank(p)));
        if props.iter().any(|p| rank(p) < usize::MAX) {
            props.retain(|p| rank(p) < usize::MAX && p["serviceName"] != "indicator-light");
            props.truncate(5);
        } else {
            props.truncate(1);
        }
        let omitted = original - props.len();
        if props.is_empty() && original > 0 {
            device["error"] = json!("no_state_properties");
        }
        if omitted > 0 {
            device["omittedProperties"] = json!(omitted);
            total += omitted;
        }
    }
    total
}

pub struct Telemetry {
    source: Option<Arc<dyn Reader>>,
    clock: Arc<dyn Clock>,
    samples: Arc<Samples>,
    archive: Option<(HubIdentity, Arc<dyn Archive>)>,
    write_failures: Mutex<HashMap<String, u64>>,
    last_event_gap: AtomicU64,
    flights: Mutex<HashMap<Key, Receiver>>,
    capacity: tokio::sync::Semaphore,
}

impl Telemetry {
    pub fn new(
        clock: Arc<dyn Clock>,
        source: Option<Arc<dyn Reader>>,
        identity: Option<HubIdentity>,
    ) -> Self {
        Self {
            clock,
            source: source.filter(|r| Some(r.identity()) == identity),
            samples: Arc::default(),
            archive: None,
            write_failures: Mutex::default(),
            last_event_gap: AtomicU64::new(0),
            flights: Mutex::default(),
            capacity: tokio::sync::Semaphore::new(3),
        }
    }

    pub fn with_archive(mut self, archive: Option<Arc<dyn Archive>>) -> Self {
        self.archive = self.source.as_ref().map(|s| s.identity()).zip(archive);
        self
    }

    pub fn invalidate_device(&self, did: &str) {
        if let Ok(mut pending) = self.flights.lock() {
            pending.retain(|(id, _, _), _| id != did);
            self.samples.invalidate_device(did, self.clock.millis());
        }
    }

    async fn persist(&self, rows: Vec<ArchivedPoint>, now: u64) {
        if rows.is_empty() {
            return;
        }
        let Some((hub, db)) = self.archive.clone() else {
            return;
        };
        let devices = rows
            .iter()
            .map(|p| p.did.as_str())
            .collect::<HashSet<_>>()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if crate::compute(move || db.append(hub, rows, now))
            .await
            .is_err()
        {
            self.failed_write(devices, now);
        }
    }

    fn failed_write(&self, devices: Vec<String>, now: u64) {
        if let Ok(mut failures) = self.write_failures.lock() {
            // No query can extend beyond one year. Keep diagnostics bounded
            // even when a database stays unavailable during roster changes.
            failures.retain(|_, at| now.saturating_sub(*at) <= 365 * 86_400_000);
            for did in devices {
                if failures.len() >= 4096 {
                    let last = failures.values().copied().max().unwrap_or(now);
                    failures.clear();
                    failures.insert(String::new(), last);
                }
                failures
                    .entry(did)
                    .and_modify(|at| *at = (*at).max(now))
                    .or_insert(now);
            }
        }
    }

    async fn note_gap(&self, now: u64) {
        self.last_event_gap.fetch_max(now, Ordering::Relaxed);
        if let Some((hub, db)) = self.archive.clone()
            && crate::compute(move || {
                db.record_events(
                    hub,
                    vec![json!({"at":now,"from":now,"kind":"gap","source":"properties"})],
                    now,
                )
            })
            .await
            .is_err()
        {
            self.failed_write(vec![String::new()], now);
        }
    }

    fn archive_status(&self) -> Value {
        let mut status = json!({"enabled":self.archive.is_some()});
        let failure = self
            .write_failures
            .lock()
            .ok()
            .and_then(|entries| entries.values().copied().max())
            .unwrap_or_default();
        if failure > 0 {
            status["lastWriteFailureAt"] = json!(failure);
        }
        let gap = self.last_event_gap.load(Ordering::Relaxed);
        if gap > 0 {
            status["lastEventGapAt"] = json!(gap);
        }
        status
    }

    pub async fn sources(&self, inv: &Inventory, prefs: &Value, args: &Value) -> Result<Value> {
        let list = directory::list(inv, prefs, args).await?;
        let mut devices = list["devices"].as_array().cloned().unwrap_or_default();
        let mut routes = HashMap::new();
        let mut available = false;
        let mut connected = false;
        let mut subscriptions = 0;
        let mut hub_transport = "disabled";
        let mut vrf_transport = "disabled";
        let mut native_hub = None;
        if let Some(reader) = &self.source
            && let Ok(Ok(reply)) =
                tokio::time::timeout(Duration::from_secs(8), reader.fetch(json!({"op":"routes"})))
                    .await
            && let Some(rows) = reply["devices"].as_array()
        {
            if reader.native_vrf().is_some() && reply["vrfTransport"] == "native_miio" {
                vrf_transport = "native_miio";
            }
            if reader.native_hub() && reply["hubTransport"] == "native_mips" {
                hub_transport = "native_mips";
                available = reply["providerError"] != true;
                native_hub = reply.get("nativeHub").cloned();
                connected = available && reply["connected"] == true;
                subscriptions = reply["subscriptions"].as_u64().unwrap_or(0);
                for d in rows {
                    if let Some(id) = d["did"].as_str() {
                        routes.insert(id.to_string(), d.clone());
                    }
                }
            }
        }
        let mut readable = 0;
        let mut push = 0;
        for device in &mut devices {
            let route = routes
                .get(device["did"].as_str().unwrap_or(""))
                .unwrap_or(&Value::Null);
            let read = connected && route["hubRead"] == true;
            let events = connected && route["hubPush"] == true;
            readable += usize::from(read);
            push += usize::from(events);
            device["hubRead"] = json!(read);
            device["hubPush"] = json!(events);
            device["haProperties"] = json!(0);
            device["route"] = json!(if read {
                "hub"
            } else if events {
                "hub_event"
            } else {
                "unavailable"
            });
            if let (Some(id), Some(online)) = (device["did"].as_str(), device["online"].as_bool()) {
                self.samples.online(id, online, self.clock.millis());
            }
        }
        Ok(
            json!({"count":devices.len(),"devices":devices,"providerConfigured":self.source.is_some(),
            "providerAvailable":available,"subscriptions":subscriptions,"hubConnected":connected,"localReadDevices":readable,"localPushDevices":push,
            "hubTransport":hub_transport,"vrfTransport":vrf_transport,"haAdapterConfigured":false,
            "nativeHub":native_hub,"historyArchive":self.archive_status(),
            "haMappedDevices":0,"cloudReads":false,"strictLocalDefault":true,
            "note":"路由表示接口资格，不能证明某个属性一定有值。中枢授权续期可能需要联网。"}),
        )
    }

    fn normalize(reply: &Value, now: u64) -> Value {
        if let Some(e) = reply["error"].as_str() {
            return failed(
                match e {
                    "timeout" | "device_offline" | "no_local_route" | "unavailable"
                    | "no_value" | "busy" | "not_mapped" | "not_readable" | "unverified_hub"
                    | "unsupported_format" | "budget_exhausted" => e,
                    _ => "provider_error",
                },
                now,
            );
        }
        if !matches!(reply["source"].as_str(), Some("hub" | "hub_event"))
            || reply["transport"] != "native_mips"
        {
            return failed("untrusted_source", now);
        }
        if reply["cached"] == true || reply["stale"] == true {
            return failed("stale", now);
        }
        if !scalar(&reply["value"]) {
            return failed("invalid_value", now);
        }
        let mut observation = json!({"value":reply["value"],"source":reply["source"],"readAt":now,"transport":"native_mips"});
        if let Some(t) = reply["observedAt"]
            .as_u64()
            .filter(|t| *t > 0 && *t <= now.saturating_add(5000))
        {
            observation["observedAt"] = json!(t);
        } else if reply["source"] != "hub" {
            return failed("missing_timestamp", now);
        }
        observation
    }

    async fn dispatch(&self, items: Vec<(Key, Sender)>) {
        let mut result = HashMap::new();
        let mut error = "reader_disabled";
        if let Some(source) = self.source.as_ref().filter(|source| source.native_hub()) {
            let request = json!({"op":"read","items":items.iter().map(|((did,s,p),_)|json!({"did":did,"siid":s,"piid":p})).collect::<Vec<_>>()});
            let _permit = self.capacity.acquire().await;
            match tokio::time::timeout(Duration::from_secs(14), source.fetch(request)).await {
                Err(_) => error = "timeout",
                Ok(Err(_)) => error = "provider_unavailable",
                Ok(Ok(reply)) => {
                    error = "missing_reply";
                    for v in reply["items"].as_array().into_iter().flatten() {
                        if let Some(k) = key(v) {
                            let value = Self::normalize(v, self.clock.millis());
                            result
                                .entry(k)
                                .and_modify(|entry| {
                                    *entry = failed("duplicate_reply", self.clock.millis())
                                })
                                .or_insert(value);
                        }
                    }
                }
            }
        }
        for (k, tx) in items {
            let value = result
                .remove(&k)
                .unwrap_or_else(|| failed(error, self.clock.millis()));
            tx.send_replace(Some(Arc::new(value)));
        }
    }

    // Requests share the result of a read already in flight. Cancellation drops
    // senders, so another request can make progress without reviving an old task.
    async fn collect(&self, planned: &[Value], args: &Value) -> Result<HashMap<Key, Value>> {
        if args.get("allowHa").is_some_and(|v| v != false) {
            return Err(Error::Invalid("local reads only"));
        }
        let max_age = args["maxAgeSeconds"].as_u64().unwrap_or(30) * 1000;
        let now = self.clock.millis();
        let mut values = HashMap::new();
        let mut leaders = vec![];
        let mut requests = BTreeMap::new();
        {
            let mut live = self
                .flights
                .lock()
                .map_err(|_| Error::Unavailable("property queue"))?;
            live.retain(|_, rx| rx.has_changed().is_ok() && rx.borrow().is_none());
            for d in planned {
                let Some(did) = d["did"].as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                if let Some(online) = d["online"].as_bool() {
                    self.samples.online(did, online, now);
                }
                for p in d["properties"].as_array().into_iter().flatten() {
                    let Some(k) = key(p).filter(|_| p.get("error").is_none()) else {
                        continue;
                    };
                    if values.contains_key(&k) || requests.contains_key(&k) {
                        continue;
                    }
                    // Geek inventory and the native reader have independent rosters.
                    // On disagreement, ask the reader for current evidence, never a cached value.
                    if d["online"] != false
                        && args["refresh"] != true
                        && max_age > 0
                        && let Some(last) = self.samples.latest(&k.0, k.1, k.2)
                        && matches!(last["source"].as_str(), Some("hub" | "hub_event"))
                        && last["transport"] == "native_mips"
                        && now.saturating_sub(stamp(&last)) <= max_age
                    {
                        let mut cached = json!({"value":last["value"],"source":last["source"],
                            "readAt":last["readAt"],"cached":true,"transport":"native_mips"});
                        if let Some(at) = last.get("observedAt") {
                            cached["observedAt"] = at.clone();
                        }
                        if last["mappedFromFalse"] == true {
                            cached["mappedFromFalse"] = json!(true);
                        }
                        values.insert(k, cached);
                        continue;
                    }
                    if live.len() >= 4096 && !live.contains_key(&k) {
                        values.insert(k, failed("busy", now));
                        continue;
                    }
                    let rx = live.entry(k.clone()).or_insert_with(|| {
                        let (tx, rx) = watch::channel(None);
                        leaders.push((k.clone(), tx));
                        rx
                    });
                    requests.insert(k, rx.clone());
                }
            }
        }
        // Round robin across devices. A large set of slow properties from one
        // device must not occupy every batch ahead of unrelated devices.
        let mut queues = BTreeMap::new();
        for (key, tx) in leaders {
            queues
                .entry(key.0.clone())
                .or_insert_with(std::collections::VecDeque::new)
                .push_back((key, tx));
        }
        let mut batches = vec![];
        let mut batch = Vec::with_capacity(BATCH);
        while !queues.is_empty() {
            queues.retain(|_, queue| {
                if let Some(item) = queue.pop_front() {
                    batch.push(item);
                }
                if batch.len() == BATCH {
                    batches.push(std::mem::take(&mut batch));
                }
                !queue.is_empty()
            })
        }
        if !batch.is_empty() {
            batches.push(batch)
        }
        let work = stream::iter(batches).for_each_concurrent(3, |batch| self.dispatch(batch));
        let end = tokio::time::Instant::now() + Duration::from_secs(38);
        let _ = tokio::time::timeout_at(end, work).await;
        for (k, mut rx) in requests {
            if rx.borrow().is_none() {
                let _ = tokio::time::timeout_at(end, rx.changed()).await;
            }
            let v = rx
                .borrow()
                .as_ref()
                .map(|v| v.as_ref().clone())
                .unwrap_or_else(|| failed("budget_exhausted", self.clock.millis()));
            values.insert(k, v);
        }
        Ok(values)
    }

    pub async fn snapshot(
        &self,
        inv: &Inventory,
        prefs: &Value,
        args: &Value,
        save: bool,
    ) -> Result<Value> {
        let mut report = selection::select(inv, prefs, args).await?;
        let mut complete = report["complete"] == true;
        let graph = report.as_object_mut().unwrap().shift_remove("graph");
        if let Some(ref graph) = graph {
            let nodes = graph["nodes"]
                .as_array()
                .ok_or(Error::Protocol("rule nodes"))?;
            let vars = trace::variables(inv, nodes).await?;
            complete &= vars["complete"] == true;
            report["variables"] = vars["variables"].clone();
            report["graphId"] = args["id"].clone();
        }
        if graph.is_none()
            && let Some(scope) = args["variableScope"].as_str()
        {
            match crate::query::variable_list(inv.lease().hub.as_ref(), scope).await {
                Ok(vars) => {
                    report["variables"]=json!(vars.iter().filter(|v|v["id"].as_str().is_some_and(|id|!crate::samples::sensitive(id)))
                        .map(|v|json!({"scope":scope,"id":v["id"],"type":v["type"],"value":v["value"]})).collect::<Vec<_>>());
                }
                Err(_) => {
                    complete = false;
                    report["warnings"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("variable_scope_unavailable"));
                }
            }
        }
        let focus = graph.is_none()
            && args["allProperties"] != true
            && !args["properties"].is_array()
            && !args["devices"].is_array()
            && (save || args["withReadings"] == true || !args["device"].is_string());
        let devices = report["devices"]
            .as_array_mut()
            .ok_or(Error::Protocol("selection"))?;
        let omitted = if focus { focus_state(devices) } else { 0 };
        complete &= devices.iter().all(|d| d.get("error").is_none());
        for row in devices
            .iter_mut()
            .flat_map(|d| d["properties"].as_array_mut().into_iter().flatten())
        {
            if ["name", "desc"]
                .iter()
                .any(|f| row[*f].as_str().is_some_and(crate::samples::sensitive))
            {
                row["error"] = json!("redacted");
            }
        }
        let revision = self.samples.revision();
        let values = self.collect(devices, args).await?;
        let mut durable = vec![];
        let now = self.clock.millis();
        let mut seen = HashSet::new();
        let mut stats = [0usize; 4];
        for device in devices.iter_mut() {
            let model = device["model"].as_str().unwrap_or_default().to_owned();
            for row in device["properties"].as_array_mut().into_iter().flatten() {
                stats[0] += 1;
                if let Some(k) = key(row).filter(|_| row.get("error").is_none())
                    && let Some(v) = values.get(&k)
                {
                    row.as_object_mut()
                        .unwrap()
                        .extend(v.as_object().unwrap().clone());
                    let age = now.saturating_sub(stamp(row));
                    row["ageMs"] = json!(age);
                    let stale = row.get("error").is_some()
                        || age > args["staleSeconds"].as_u64().unwrap_or(300) * 1000;
                    row["stale"] = json!(stale);
                    normalize_fault(&model, row);
                    if let Some(value) = row.get("value") {
                        let compatible = match row["dtype"].as_str() {
                            Some("bool") => value.is_boolean(),
                            Some("string" | "hex") => value.is_string(),
                            Some("float") => value.is_number(),
                            Some(t) if t.starts_with("int") || t.starts_with("uint") => {
                                value.as_f64().is_some_and(|v| v.fract() == 0.)
                            }
                            _ => false,
                        };
                        if !compatible {
                            row.as_object_mut().unwrap().shift_remove("value");
                            row["error"] = json!("value_type_mismatch");
                            row["stale"] = json!(true);
                        }
                    }
                    if row["cached"] != true
                        && seen.insert(k)
                        && self.samples.observe_at(row, revision)
                        && self.archive.is_some()
                        && let Some(point) = ArchivedPoint::from_reading(row)
                    {
                        durable.push(point);
                    }
                    if row["cached"] == true {
                        stats[3] += 1;
                    }
                    if let Some(entry) = row["list"]
                        .as_array()
                        .and_then(|items| items.iter().find(|v| v["value"] == row["value"]))
                    {
                        row["label"] = entry["description"].clone();
                    }
                }
                if row.get("error").is_some() || row.get("value").is_none() {
                    stats[2] += 1;
                    complete = false;
                } else if row["stale"] == true {
                    stats[1] += 1;
                    complete = false;
                }
                if let Some(fields) = row.as_object_mut() {
                    fields.shift_remove("list");
                }
            }
        }
        self.persist(durable, now).await;
        let count = devices.len();
        report["historyArchive"] = self.archive_status();
        report["count"] = json!(count);
        report["scope"] = json!(if focus {
            "key_state"
        } else if graph.is_some() {
            "rule"
        } else {
            "selection"
        });
        report["omittedProperties"] = json!(omitted);
        report["complete"] = json!(complete);
        report["readAt"] = json!(now);
        report["summary"] = json!({"requested":stats[0],"fresh":stats[0]-stats[1]-stats[2],"stale":stats[1],"failed":stats[2],"cached":stats[3]});
        let diagnostics = self.samples.diagnostics(&report, args, now);
        report["diagnostics"] = diagnostics;
        if save {
            let id = self.samples.save(&report, now)?;
            report["snapshotId"] = json!(id);
        }
        if args["onlyIssues"] == true {
            let affected: HashSet<_> = ["lowBattery", "issues"]
                .iter()
                .flat_map(|field| {
                    report["diagnostics"][field]
                        .as_array()
                        .into_iter()
                        .flatten()
                })
                .filter_map(|d| d["did"].as_str().map(str::to_owned))
                .collect();
            report["devices"].as_array_mut().unwrap().retain(|d| {
                d.get("error").is_some()
                    || d["online"] != true
                    || d["did"].as_str().is_some_and(|id| affected.contains(id))
                    || d["properties"].as_array().is_some_and(|props| {
                        props
                            .iter()
                            .any(|p| p["stale"] == true || p.get("error").is_some())
                    })
            });
        }
        Ok(report)
    }

    pub fn compare(&self, args: &Value) -> Result<Value> {
        self.samples.compare(args)
    }
    pub async fn history(&self, args: &Value) -> Result<Value> {
        let query = HistoryQuery::parse(args, self.clock.millis())?;
        let since = query.since;
        let samples = self.samples.clone();
        let archive = self.archive.clone();
        let mut report = crate::compute(move || {
            let stored = archive.map(|(hub, db)| db.load(hub, &query)).transpose();
            let failed = stored.is_err();
            let mut result = samples.with_archive(&query, stored.unwrap_or(None))?;
            if failed {
                result["archiveUnavailable"] = json!(true);
                result["complete"] = json!(false);
            }
            Ok(result)
        })
        .await?;
        report["historyArchive"] = self.archive_status();
        let failed = self
            .write_failures
            .lock()
            .map_err(|_| Error::Storage("history status"))?
            .iter()
            .any(|(did, at)| *at >= since && (did.is_empty() || args["did"] == *did));
        let gap = self.last_event_gap.load(Ordering::Relaxed);
        if gap > 0 && gap >= since {
            report["eventGapAt"] = json!(gap);
        }
        if failed || report.get("eventGapAt").is_some() {
            report["complete"] = json!(false);
        }
        Ok(report)
    }

    pub async fn events(&self, inventory: &Inventory, cursor: &str) -> Result<String> {
        let reader = self
            .source
            .as_ref()
            .filter(|source| source.native_hub())
            .ok_or(Error::Unavailable("property provider"))?;
        let reply = reader.fetch(json!({"op":"events","cursor":cursor})).await?;
        let roster = inventory.devices(&[]).await?;
        let now = self.clock.millis();
        for (did, d) in roster.iter() {
            if let Some(online) = d["online"].as_bool() {
                self.samples.online(did, online, now)
            }
        }
        let items = reply["items"].as_array().ok_or(Error::Protocol("events"))?;
        if reply["gap"] == true || items.len() > 1024 {
            self.note_gap(now).await;
        }
        let mut durable = vec![];
        for v in items.iter().take(1024) {
            let Some((did, siid, piid)) = key(v) else {
                continue;
            };
            let Some(raw) = roster.get(&did) else {
                continue;
            };
            if v["source"] != "hub_event" {
                continue;
            }
            let mut p = Self::normalize(v, now);
            if p.get("error").is_some() {
                continue;
            }
            p["did"] = json!(did);
            p["siid"] = json!(siid);
            p["piid"] = json!(piid);
            if let Some(urn) = raw["urn"].as_str()
                && let Some(spec) = inventory.cached_definition(urn).await
                && let Some(prop) = spec["properties"].as_array().and_then(|props| {
                    props
                        .iter()
                        .find(|r| r["siid"] == siid && r["piid"] == piid)
                })
            {
                for name in [
                    "name",
                    "unit",
                    "desc",
                    "dtype",
                    "range",
                    "serviceName",
                    "list",
                ] {
                    if let Some(value) = prop.get(name) {
                        p[name] = value.clone();
                    }
                }
            }
            // An unmapped text event can contain opaque private data.
            if p["value"].is_string() && p.get("name").is_none() {
                continue;
            }
            let model = raw["model"].as_str().unwrap_or_default();
            normalize_fault(model, &mut p);
            // An unsigned integer property must not get cached as a boolean,
            // even when the model definition has not been accessed yet.
            if p["value"].is_boolean()
                && p["faultCodeKnown"] != false
                && (p["dtype"].as_str().is_some_and(|t| t != "bool")
                    || (model == "xiaomi.pet_waterer.70m2" && siid == 2 && piid == 1))
            {
                p.as_object_mut().unwrap().shift_remove("value");
                p["error"] = json!("value_type_mismatch");
            }
            if self.samples.observe_at(&p, self.samples.revision())
                && self.archive.is_some()
                && let Some(point) = ArchivedPoint::from_reading(&p)
            {
                durable.push(point);
            }
        }
        self.persist(durable, now).await;
        reply["cursor"]
            .as_str()
            .filter(|s| s.len() < 100)
            .map(str::to_owned)
            .ok_or(Error::Protocol("event cursor"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broad_queries_prioritize_state_over_static_information() {
        let mut devices = vec![json!({"properties":[
            {"name":"manufacturer","serviceName":"device-information"},
            {"name":"serial-no"},{"name":"firmware-revision"},{"name":"custom-debug"},
            {"name":"brightness"},{"name":"on","serviceName":"indicator-light"},
            {"name":"on","serviceName":"light"}
        ]})];
        assert_eq!(focus_state(&mut devices), 5);
        assert_eq!(devices[0]["properties"][0]["serviceName"], "light");
        assert_eq!(devices[0]["properties"][1]["name"], "brightness");
        assert_eq!(devices[0]["omittedProperties"], 5);
    }

    #[tokio::test]
    async fn optional_adapter_never_enables_a_fallback() {
        let t = Telemetry::new(Arc::new(crate::ports::WallClock), None, None);
        assert!(t.collect(&[], &json!({"allowHa":true})).await.is_err());
        assert!(t.collect(&[], &json!({"allowHa":false})).await.is_ok());
    }

    #[tokio::test]
    async fn inventory_cannot_preempt_the_independent_reader() {
        struct Native;
        impl Reader for Native {
            fn identity(&self) -> HubIdentity {
                HubIdentity([1; 32])
            }
            fn native_hub(&self) -> bool {
                true
            }
            fn fetch(&self, _: Value) -> Operation<'_, Value> {
                Box::pin(async {
                    Ok(json!({"items":[
                        {"did":"fixture","siid":2,"piid":1,"source":"hub","transport":"native_mips","value":5},
                        {"did":"fixture","siid":2,"piid":2,"error":"no_local_route"}
                    ]}))
                })
            }
        }
        let t = Telemetry::new(
            Arc::new(crate::ports::WallClock),
            Some(Arc::new(Native)),
            Some(Native.identity()),
        );
        let planned = json!({"did":"fixture","online":false,"properties":[
            {"did":"fixture","siid":2,"piid":1},{"did":"fixture","siid":2,"piid":2}
        ]});
        let rows = t.collect(&[planned], &json!({})).await.unwrap();
        assert_eq!(rows[&("fixture".into(), 2, 1)]["value"], 5);
        assert_eq!(rows[&("fixture".into(), 2, 2)]["error"], "no_local_route");
    }

    #[test]
    fn single_known_fault_enum_converts_explicit_false_and_nothing_else() {
        let model = "xiaomi.pet_waterer.70m2";
        let row = json!({"serviceName":"pet-drinking-fountain","siid":2,"piid":1,"name":"fault",
            "dtype":"uint8","source":"hub","value":false,
            "list":[{"value":0,"description":"No Faults"}]});
        let mut mapped = row.clone();
        normalize_fault(model, &mut mapped);
        assert_eq!(mapped["value"], 0);
        assert_eq!(mapped["mappedFromFalse"], true);
        let mut signal = row.clone();
        signal["value"] = json!(true);
        normalize_fault(model, &mut signal);
        assert_eq!(signal["value"], true);
        assert_eq!(signal["faultCodeKnown"], false);
        assert_eq!(signal["faultActive"], true);
        for (key, val) in [
            ("source", json!("ha_cache")),
            ("piid", json!(2)),
            ("siid", json!(3)),
            ("list", json!([])),
            ("dtype", json!("bool")),
        ] {
            let mut alternate = row.clone();
            alternate[key] = val;
            normalize_fault(model, &mut alternate);
            assert!(alternate["value"].is_boolean());
            assert!(alternate.get("mappedFromFalse").is_none());
        }
        let mut other = row;
        normalize_fault("another.drinker", &mut other);
        assert_eq!(other["value"], false);
    }

    #[tokio::test]
    async fn cached_samples_and_events_retain_only_observed_transport_labels() {
        for source in ["hub", "hub_event"] {
            let t = Telemetry::new(Arc::new(crate::ports::WallClock), None, None);
            let now = t.clock.millis();
            let mut observed = Telemetry::normalize(
                &json!({"source":source,"transport":"native_mips","observedAt":now,"value":false}),
                now,
            );
            observed["did"] = json!("fixture");
            observed["siid"] = json!(2);
            observed["piid"] = json!(1);
            t.samples.observe(&observed);
            let planned = json!({"did":"fixture","online":true,"properties":[{"did":"fixture","siid":2,"piid":1}]});
            let rows = t.collect(&[planned], &json!({})).await.unwrap();
            let result = &rows[&("fixture".to_string(), 2, 1)];
            assert_eq!(result["cached"], true);
            assert_eq!(result["source"], source);
            let expected = Some("native_mips");
            assert_eq!(result["transport"].as_str(), expected);
            let history = t.history(&json!({"did":"fixture"})).await.unwrap();
            assert_eq!(history["readings"][0]["transport"].as_str(), expected);
        }
    }

    #[tokio::test]
    async fn history_marks_only_relevant_archive_failures_and_queue_gaps() {
        let t = Telemetry::new(Arc::new(crate::ports::WallClock), None, None);
        let now = t.clock.millis();
        let args = json!({"did":"lamp","minutes":1});
        t.samples.observe(
            &json!({"source":"hub","did":"lamp","siid":2,"piid":1,"value":true,"readAt":now}),
        );
        t.failed_write(vec!["other".into()], now);
        t.failed_write(vec!["lamp".into()], now - 120_000);
        assert_eq!(t.history(&args).await.unwrap()["complete"], true);
        assert_eq!(
            t.history(&json!({"did":"lamp","minutes":5})).await.unwrap()["complete"],
            false
        );
        t.note_gap(now).await;
        let result = t.history(&args).await.unwrap();
        assert_eq!(result["complete"], false);
        assert_eq!(result["eventGapAt"], now);
    }

    #[test]
    fn strict_local_reads_reject_fallback_and_unknown_sources() {
        let good = json!({"source":"hub","transport":"native_mips","value":false});
        for (field, value) in [
            ("source", json!("ha_cache")),
            ("source", json!("cloud")),
            ("transport", json!("ha_adapter")),
            ("transport", json!("unknown")),
            ("transport", Value::Null),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert_eq!(Telemetry::normalize(&bad, 100)["error"], "untrusted_source");
        }
        for field in ["stale", "cached"] {
            let mut bad = good.clone();
            bad[field] = json!(true);
            assert_eq!(Telemetry::normalize(&bad, 100)["error"], "stale");
        }
        let mut event = good;
        event["source"] = json!("hub_event");
        assert_eq!(
            Telemetry::normalize(&event, 100)["error"],
            "missing_timestamp"
        );
    }
}
