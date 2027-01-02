//! Volatile observations scoped to one authenticated hub. No network or disk I/O.
//! The caller owns the scope and supplies time in Unix milliseconds.

use crate::{Error, Result, ports::HubIdentity};
use mijia_rules::same_value;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const MINUTE: u64 = 60_000;
const DAY: u64 = 1440 * MINUTE;
const MAX_GAP: u64 = 5 * MINUTE;
const MAX_POINTS: usize = 16_384;
const MAX_SNAPSHOTS: usize = 12;
const MAX_FIELDS: usize = 4096;
const MAX_DEVICES: usize = 1024;
const MAX_TRANSITIONS: usize = 128;

/// Tag the provenance of a known model quirk. The numeric discriminants
/// are stored in the archive, and are not MIoT fault codes.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FaultMapping {
    None = 0,
    FromFalse = 1,
    ActiveWithoutCode = 2,
}

impl FaultMapping {
    fn parse(p: &Value) -> Self {
        if p["mappedFromFalse"] == true {
            Self::FromFalse
        } else if p["faultActive"] == true && p["faultCodeKnown"] == false {
            Self::ActiveWithoutCode
        } else {
            Self::None
        }
    }

    pub(crate) fn mark(self, p: &mut Value) {
        match self {
            Self::None => {}
            Self::FromFalse => {
                p["mappedFromFalse"] = json!(true);
            }
            Self::ActiveWithoutCode => {
                p["dtype"] = json!("bool");
                p["declaredDtype"] = json!("uint8");
                p["faultActive"] = json!(true);
                p["faultCodeKnown"] = json!(false);
                p["label"] = json!("检测到故障信号，具体故障码未知");
            }
        }
    }
}

/// Only validated local numeric / boolean properties are eligible for durable
/// storage. No arbitrary text, entities, action arguments or snapshots.
pub struct ArchivedPoint {
    pub did: String,
    pub siid: u32,
    pub piid: u32,
    pub read_at: u64,
    pub observed_at: Option<u64>,
    pub event: bool,
    pub name: Option<String>,
    pub unit: Option<String>,
    pub value: Value,
    pub fault_mapping: FaultMapping,
}

impl ArchivedPoint {
    pub fn from_reading(p: &Value) -> Option<Self> {
        let event = match p["source"].as_str()? {
            "hub" => false,
            "hub_event" => true,
            _ => return None,
        };
        let value = scalar(p).ok()?;
        if p["cached"] == true || !(value.is_boolean() || value.is_number()) {
            return None;
        }
        let did = label(&p["did"])?;
        let port = Port::parse(did, p)?;
        let read_at = p["readAt"].as_u64()?;
        let observed_at = p["observedAt"].as_u64();
        if event && observed_at.is_none() {
            return None;
        }
        let metadata = |v: &Value| {
            label(v)
                .filter(|s| s.len() <= 64 && !s.contains("://") && !sensitive(s))
                .map(str::to_owned)
        };
        Some(Self {
            did: port.did,
            siid: port.siid.try_into().ok()?,
            piid: port.piid.try_into().ok()?,
            read_at,
            observed_at,
            event,
            name: metadata(&p["name"]),
            unit: metadata(&p["unit"]),
            value,
            fault_mapping: FaultMapping::parse(p),
        })
    }
}

mod periods;

/// Local month boundary shared by retained measurements and energy analysis.
pub fn month_start(at: u64) -> Option<u64> {
    periods::Bucket::Month.period(at).map(|(_, start, _)| start)
}

pub struct HistoryQuery {
    bucket: Option<periods::Bucket>,
    pub did: String,
    pub siid: Option<u32>,
    pub piid: Option<u32>,
    pub since: u64,
    pub now: u64,
    minutes: u64,
    limit: usize,
}

impl HistoryQuery {
    pub fn parse(args: &Value, now: u64) -> Result<Self> {
        let did = label(&args["did"]).ok_or(Error::Invalid("did"))?.to_owned();
        let positive = |key: &'static str| {
            args.get(key)
                .map(|n| {
                    n.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n > 0)
                        .ok_or(Error::Invalid(key))
                })
                .transpose()
        };
        let minutes = u64::from(positive("minutes")?.unwrap_or(1440));
        let limit = positive("limit")?.unwrap_or(100) as usize;
        if minutes > 525_600 || limit > 500 {
            return Err(Error::Invalid("history window or limit"));
        }
        Ok(Self {
            bucket: periods::Bucket::parse(args)?,
            did,
            siid: positive("siid")?,
            piid: positive("piid")?,
            since: now.saturating_sub(minutes * MINUTE),
            now,
            minutes,
            limit,
        })
    }
}

pub struct ArchivedHistory {
    pub points: Vec<ArchivedPoint>,
    pub retention_limited: bool,
    pub event_gap_at: Option<u64>,
    pub days: u32,
    pub max_rows: u32,
}

/// Methods run in bounded blocking workers. Callers never choose the database path.
pub trait Archive: Send + Sync {
    fn record_events(&self, _hub: HubIdentity, _rows: Vec<Value>, _now: u64) -> Result<()> {
        Err(Error::Unavailable("journal disabled"))
    }
    fn timeline(&self, _hub: HubIdentity, _args: &Value, _now: u64) -> Result<Value> {
        Err(Error::Unavailable("journal disabled"))
    }
    fn append(&self, hub: HubIdentity, rows: Vec<ArchivedPoint>, now: u64) -> Result<()>;
    fn load(&self, hub: HubIdentity, query: &HistoryQuery) -> Result<ArchivedHistory>;
}

#[derive(Default)]
pub struct Samples {
    inner: Mutex<Store>,
}

#[derive(Default)]
struct Store {
    series: BTreeMap<Port, VecDeque<Arc<Sample>>>,
    order: VecDeque<Port>,
    evicted: Option<u64>,
    invalidated: BTreeMap<Port, u64>,
    revision: u64,
    // A concurrent write affects only observations for its own device.
    writes: BTreeMap<String, (u64, u64)>,
    revision_floor: u64,
    online: BTreeMap<String, VecDeque<(u64, bool)>>,
    snapshots: VecDeque<(String, Arc<Snapshot>)>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Port {
    did: String,
    siid: u64,
    piid: u64,
}

fn label(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

impl Port {
    fn parse(did: &str, p: &Value) -> Option<Self> {
        let siid = p["siid"].as_u64()?;
        let piid = p["piid"].as_u64()?;
        if siid == 0 || piid == 0 || p.get("did").is_some_and(|id| id != did) {
            return None;
        }
        Some(Self {
            did: did.to_owned(),
            siid,
            piid,
        })
    }

    fn fields(&self) -> Value {
        json!({"did":self.did,"siid":self.siid,"piid":self.piid})
    }
}

pub fn private_label(name: &str) -> bool {
    sensitive(name)
}
pub(crate) fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace(['-', '_', ' '], "");
    matches!(name.as_str(), "pin" | "ssid" | "key" | "psk" | "auth")
        || [
            "password",
            "passcode",
            "secret",
            "credential",
            "token",
            "privatekey",
            "bindkey",
            "accesskey",
            "apikey",
            "pincode",
            "authcode",
            "cookie",
            "密码",
            "密钥",
            "验证码",
            "登录码",
            "口令",
        ]
        .iter()
        .any(|key| name.contains(key))
}

// Keep a bounded scalar, never transport envelopes, arbitrary error text or action arguments.
fn scalar(p: &Value) -> std::result::Result<Value, &'static str> {
    if ["name", "id", "desc"]
        .into_iter()
        .any(|field| p[field].as_str().is_some_and(sensitive))
    {
        return Err("redacted");
    }
    if p.get("error").is_some_and(|v| !v.is_null()) {
        let code = p["error"]
            .as_str()
            .or_else(|| p["error"]["code"].as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        return Err(
            if code.contains("timeout") || code.contains("timed out") || code.contains("超时") {
                "timeout"
            } else if code.contains("offline") {
                "offline"
            } else {
                match code.as_str() {
                    "value_type_mismatch" => "value_type_mismatch",
                    "not_readable" => "not_readable",
                    "no_local_route" => "no_local_route",
                    "not_mapped" => "not_mapped",
                    "budget_exhausted" => "budget_exhausted",
                    "no_value" => "no_value",
                    "redacted" => "redacted",
                    s if s.contains("unsupported") => "unsupported",
                    _ => "unavailable",
                }
            },
        );
    }
    if p["stale"] == true {
        return Err("stale");
    }
    match &p["value"] {
        Value::Bool(_) => Ok(p["value"].clone()),
        Value::Number(v) if v.as_f64().is_some_and(f64::is_finite) && v.to_string().len() <= 64 => {
            Ok(p["value"].clone())
        }
        Value::String(s)
            if s.len() <= 128 && !s.chars().any(char::is_control) && !s.contains("://") =>
        {
            Ok(p["value"].clone())
        }
        Value::Null => Err("missing"),
        _ => Err("redacted"),
    }
}

/// Only a native hub receipt can identify the local property transport.
/// Older archived samples without provenance retain that distinction.
pub(crate) fn hub_transport(value: &Value) -> Option<&'static str> {
    (value == "native_mips").then_some("native_mips")
}

struct Sample {
    at: u64,
    observed: Option<u64>,
    source: String,
    transport: Option<&'static str>,
    fault_mapping: FaultMapping,
    name: Option<String>,
    unit: Option<String>,
    value: std::result::Result<Value, &'static str>,
}

impl Sample {
    fn new(p: &Value, at: u64) -> Self {
        Self {
            at,
            observed: p["observedAt"].as_u64(),
            transport: hub_transport(&p["transport"]),
            fault_mapping: FaultMapping::parse(p),
            source: label(&p["source"])
                .filter(|s| {
                    s.len() <= 48
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                })
                .unwrap_or("unknown")
                .to_owned(),
            name: label(&p["name"]).map(str::to_owned),
            unit: label(&p["unit"]).map(str::to_owned),
            value: scalar(p),
        }
    }

    fn time(&self) -> u64 {
        self.observed.unwrap_or(self.at)
    }

    fn reading(&self, port: &Port) -> Value {
        let mut r = port.fields();
        r["readAt"] = json!(self.at);
        r["source"] = json!(self.source);
        if let Some(t) = self.transport {
            r["transport"] = json!(t);
        }
        self.fault_mapping.mark(&mut r);
        if let Some(t) = self.observed {
            r["observedAt"] = json!(t);
        }
        if let Some(name) = &self.name {
            r["name"] = json!(name);
        }
        if let Some(unit) = &self.unit {
            r["unit"] = json!(unit);
        }
        match &self.value {
            Ok(value) => r["value"] = value.clone(),
            Err(e) => r["error"] = json!(e),
        }
        r
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Device(String),
    Property(Port),
    Variable(String, String),
}

impl Key {
    fn fields(&self) -> Value {
        match self {
            Self::Device(did) => json!({"did":did,"kind":"online"}),
            Self::Property(p) => {
                let mut fields = p.fields();
                fields["kind"] = json!("property");
                fields
            }
            Self::Variable(scope, id) => json!({"kind":"variable","scope":scope,"id":id}),
        }
    }
}

struct Snapshot {
    saved_at: u64,
    unresolved: usize,
    complete: bool,
    entries: BTreeMap<Key, Sample>,
}

impl Snapshot {
    fn parse(snapshot: &Value, now: u64) -> Result<Self> {
        let mut entries = BTreeMap::<Key, Sample>::new();
        let mut unresolved = 0;
        let mut add = |key: Key, point: Sample| -> Result<()> {
            if let Some(current) = entries.get_mut(&key) {
                // Repeated selections share a single read. Never choose between conflicting replies.
                if current.value != point.value
                    || current.source != point.source
                    || current.unit != point.unit
                {
                    current.value = Err("conflicting_samples");
                }
            } else if entries.len() >= MAX_FIELDS {
                return Err(Error::Invalid("snapshot too large"));
            } else {
                entries.insert(key, point);
            }
            Ok(())
        };
        for device in snapshot["devices"].as_array().into_iter().flatten() {
            let Some(did) = label(&device["did"]) else {
                unresolved += 1;
                continue;
            };
            if device.get("error").is_some_and(|e| !e.is_null()) {
                unresolved += 1;
            }
            if device["online"].is_boolean() {
                add(
                    Key::Device(did.to_owned()),
                    Sample::new(&json!({"value":device["online"],"source":"inventory"}), now),
                )?;
            }
            for p in device["properties"].as_array().into_iter().flatten() {
                let Some(port) = Port::parse(did, p) else {
                    unresolved += 1;
                    continue;
                };
                add(
                    Key::Property(port),
                    Sample::new(p, p["readAt"].as_u64().unwrap_or(now)),
                )?;
            }
        }
        for var in snapshot["variables"].as_array().into_iter().flatten() {
            let (Some(scope), Some(id)) = (label(&var["scope"]), label(&var["id"])) else {
                unresolved += 1;
                continue;
            };
            add(
                Key::Variable(scope.into(), id.into()),
                Sample::new(var, var["readAt"].as_u64().unwrap_or(now)),
            )?;
        }
        let complete = snapshot["complete"] != false
            && unresolved == 0
            && !entries.is_empty()
            && entries.values().all(|v| v.value.is_ok());
        Ok(Self {
            saved_at: now,
            unresolved,
            complete,
            entries,
        })
    }
}

// Bound serialized output as well as record count, including UTF-8 and escapes.
fn append(rows: &mut Vec<Value>, budget: &mut usize, row: Value) -> bool {
    let len = row.to_string().len() + 1;
    if len > *budget {
        return false;
    }
    *budget -= len;
    rows.push(row);
    true
}

impl Samples {
    pub fn observe(&self, reading: &Value) {
        self.observe_at(reading, self.revision());
    }

    pub(crate) fn revision(&self) -> u64 {
        self.inner.lock().map(|db| db.revision).unwrap_or_default()
    }

    pub(crate) fn observe_at(&self, reading: &Value, revision: u64) -> bool {
        let Some(did) = label(&reading["did"]) else {
            return false;
        };
        let Some(port) = Port::parse(did, reading) else {
            return false;
        };
        let Some(at) = reading["readAt"].as_u64() else {
            return false;
        };
        if reading["cached"] == true {
            return false;
        }
        let point = Sample::new(reading, at);
        let Ok(mut db) = self.inner.lock() else {
            return false;
        };
        if revision < db.revision_floor
            || db.writes.get(did).is_some_and(|&(changed, at)| {
                revision < changed || (point.observed.is_some() && point.time() <= at)
            })
        {
            return false;
        }
        let rows = db.series.entry(port.clone()).or_default();
        if let Some(prior) = rows.back() {
            // Re-delivered events and reads of the same cached sample cannot renew freshness.
            if point.time() < prior.time()
                || (point.time() == prior.time()
                    && prior.source == point.source
                    && prior.unit == point.unit
                    && prior.value == point.value)
            {
                return false;
            }
        }
        rows.push_back(Arc::new(point));
        db.invalidated.remove(&port);
        db.order.push_back(port);
        if db.order.len() > MAX_POINTS
            && let Some(old) = db.order.pop_front()
            && let Some(series) = db.series.get_mut(&old)
        {
            let popped = series.pop_front();
            if series.is_empty() {
                db.series.remove(&old);
                db.invalidated.remove(&old);
            }
            if let Some(p) = popped {
                db.evicted = Some(db.evicted.unwrap_or_default().max(p.time()));
            }
        }
        true
    }

    /// Controls invalidate cached state without erasing historical observations.
    pub(crate) fn invalidate_device(&self, did: &str, now: u64) {
        if let Ok(mut db) = self.inner.lock() {
            let revision = db.revision.saturating_add(1);
            db.revision = revision;
            if db.writes.len() >= MAX_DEVICES && !db.writes.contains_key(did) {
                // Keep memory bounded and conservatively retire old in-flight reads.
                db.revision_floor = revision;
                db.writes.clear();
            }
            db.writes.insert(did.to_owned(), (revision, now));
            let Store {
                series,
                invalidated,
                ..
            } = &mut *db;
            invalidated.extend(
                series
                    .keys()
                    .filter(|p| p.did == did)
                    .map(|p| (p.clone(), now)),
            );
        }
    }

    /// A cache lookup preserves the original timestamps; the caller applies its freshness policy.
    pub fn latest(&self, did: &str, siid: u64, piid: u64) -> Option<Value> {
        let port = Port {
            did: did.to_owned(),
            siid,
            piid,
        };
        let db = self.inner.lock().ok()?;
        if db.invalidated.contains_key(&port) {
            return None;
        }
        let sample = db.series.get(&port)?.back()?.clone();
        drop(db);
        sample.value.as_ref().ok()?;
        Some(sample.reading(&port))
    }

    pub fn online(&self, did: &str, online: bool, now: u64) {
        if did.is_empty() || did.len() > 256 {
            return;
        }
        let Ok(mut db) = self.inner.lock() else {
            return;
        };
        if db.online.len() >= MAX_DEVICES
            && !db.online.contains_key(did)
            && let Some(oldest) = db
                .online
                .iter()
                .min_by_key(|(_, rows)| rows.back().map(|r| r.0))
                .map(|(id, _)| id.to_owned())
        {
            db.online.remove(&oldest);
        }
        let transitions = db.online.entry(did.into()).or_default();
        if transitions
            .back()
            .is_some_and(|(at, state)| *at > now || online == *state)
        {
            return;
        }
        transitions.push_back((now, online));
        if transitions.len() > MAX_TRANSITIONS {
            transitions.pop_front();
        }
    }

    pub fn save(&self, snapshot: &Value, now: u64) -> Result<String> {
        let snapshot = Arc::new(Snapshot::parse(snapshot, now)?);
        let id = Uuid::new_v4().to_string();
        let mut db = self
            .inner
            .lock()
            .map_err(|_| Error::Storage("sample cache"))?;
        if db.snapshots.len() >= MAX_SNAPSHOTS {
            db.snapshots.pop_front();
        }
        db.snapshots.push_back((id.clone(), snapshot));
        Ok(id)
    }

    pub fn compare(&self, args: &Value) -> Result<Value> {
        let before = label(&args["before"]).ok_or(Error::Invalid("before"))?;
        let after = label(&args["after"]).ok_or(Error::Invalid("after"))?;
        let (a, b) = {
            let db = self
                .inner
                .lock()
                .map_err(|_| Error::Storage("sample cache"))?;
            let lookup = |id: &str| {
                db.snapshots
                    .iter()
                    .find(|(saved, _)| saved == id)
                    .map(|(_, data)| data.clone())
                    .ok_or(Error::Unavailable(
                        "snapshot missing or expired on this hub",
                    ))
            };
            (lookup(before)?, lookup(after)?)
        };
        let keys: BTreeSet<_> = a.entries.keys().chain(b.entries.keys()).collect();
        let mut changed = 0;
        let mut unchanged = 0;
        let mut unavailable = 0;
        let mut changes = vec![];
        let mut unavailable_fields = vec![];
        let mut budget = 600_000;
        let mut unknown_budget = 250_000;
        let mut truncated = false;
        for key in keys {
            let left = a.entries.get(key);
            let right = b.entries.get(key);
            let status = match (left, right) {
                (None, _) => "missing_before",
                (_, None) => "missing_after",
                (Some(l), Some(r)) if l.unit != r.unit => "unit_changed",
                (Some(l), Some(r)) => match (&l.value, &r.value) {
                    (Ok(x), Ok(y)) if same_value(x, y) => "unchanged",
                    (Ok(_), Ok(_)) => "changed",
                    _ => "unavailable",
                },
            };
            match status {
                "unchanged" => {
                    unchanged += 1;
                    if args["onlyChanges"] != false {
                        continue;
                    }
                }
                "changed" => changed += 1,
                _ => unavailable += 1,
            }
            let mut row = key.fields();
            row["status"] = json!(status);
            for (side, sample) in [("before", left), ("after", right)] {
                if let Some(s) = sample {
                    let mut info = json!({"readAt":s.at,"source":s.source});
                    if let Some(t) = s.transport {
                        info["transport"] = json!(t);
                    }
                    if let Some(t) = s.observed {
                        info["observedAt"] = json!(t)
                    }
                    if let Some(u) = &s.unit {
                        info["unit"] = json!(u)
                    }
                    match &s.value {
                        Ok(v) => info["value"] = v.clone(),
                        Err(e) => info["error"] = json!(e),
                    }
                    s.fault_mapping.mark(&mut info);
                    row[side] = info;
                }
            }
            if matches!(status, "changed" | "unchanged") {
                truncated |= !append(&mut changes, &mut budget, row);
            } else {
                truncated |= !append(&mut unavailable_fields, &mut unknown_budget, row);
            }
        }
        Ok(
            json!({"before":before,"after":after,"beforeAt":a.saved_at,"afterAt":b.saved_at,
            "unresolvedBefore":a.unresolved,"unresolvedAfter":b.unresolved,
            "compared":changed+unchanged,"changed":changed,"unchanged":unchanged,"unavailable":unavailable,
            "changes":changes,"unavailableFields":unavailable_fields,"truncated":truncated,"complete":!truncated && a.complete && b.complete && unavailable==0}),
        )
    }

    /// Count all retained observations in the window. The limit only affects the recent rows.
    pub fn history(&self, args: &Value, now: u64) -> Result<Value> {
        self.with_archive(&HistoryQuery::parse(args, now)?, None)
    }

    pub(crate) fn with_archive(
        &self,
        query: &HistoryQuery,
        archived: Option<ArchivedHistory>,
    ) -> Result<Value> {
        let HistoryQuery {
            bucket,
            ref did,
            siid,
            piid,
            minutes,
            limit,
            since,
            now,
        } = *query;
        let (mut series, mut retention_limited) = {
            let db = self
                .inner
                .lock()
                .map_err(|_| Error::Storage("sample cache"))?;
            let series = db
                .series
                .iter()
                .filter(|(port, _)| {
                    &port.did == did
                        && siid.is_none_or(|id| port.siid == u64::from(id))
                        && piid.is_none_or(|id| port.piid == u64::from(id))
                })
                .map(|(port, rows)| {
                    (
                        port.clone(),
                        rows.iter()
                            .filter(|p| (since..=now).contains(&p.time()))
                            .cloned()
                            .collect::<Vec<_>>(),
                    )
                })
                .filter(|(_, rows)| !rows.is_empty())
                .collect::<BTreeMap<_, _>>();
            (series, db.evicted.is_some_and(|at| at >= since))
        };
        let source = if archived.is_some() {
            "sqlite_and_session"
        } else {
            "session_observations"
        };
        let mut retention = Value::Null;
        let gap = archived.as_ref().and_then(|a| a.event_gap_at);
        if let Some(archived) = archived {
            retention_limited |= archived.retention_limited;
            retention = json!({"days":archived.days,"maxRows":archived.max_rows,
                "archived":"local_numeric_boolean_changes_and_checkpoints",
                "archivePoints":archived.points.len()});
            // Never restore old observations into the live state cache. Prefer
            // the current sample if a row was both observed and persisted.
            let mut older = BTreeMap::<Port, Vec<Arc<Sample>>>::new();
            for p in archived.points {
                let at = p.observed_at.unwrap_or(p.read_at);
                if &p.did != did
                    || !(since..=now).contains(&at)
                    || siid.is_some_and(|s| s != p.siid)
                    || piid.is_some_and(|i| i != p.piid)
                    || !(p.value.is_boolean() || p.value.is_number())
                {
                    return Err(Error::Storage("invalid history point"));
                }
                let port = Port {
                    did: p.did,
                    siid: p.siid.into(),
                    piid: p.piid.into(),
                };
                let sample = Sample {
                    at: p.read_at,
                    observed: p.observed_at,
                    source: if p.event { "hub_event" } else { "hub" }.into(),
                    // The durable v1 schema never recorded a transport. The
                    // currently active route cannot establish a past route.
                    transport: None,
                    name: p.name,
                    unit: p.unit,
                    value: Ok(p.value),
                    fault_mapping: p.fault_mapping,
                };
                if let Some(live) = series.get(&port) {
                    let first = live.partition_point(|s| s.time() < at);
                    if live[first..]
                        .iter()
                        .take_while(|s| s.time() == at)
                        .any(|s| s.source == sample.source && s.value == sample.value)
                    {
                        continue;
                    }
                }
                older.entry(port).or_default().push(Arc::new(sample));
            }
            for (port, mut rows) in older {
                let live = series.entry(port).or_default();
                live.append(&mut rows);
                live.sort_by_key(|s| s.time());
            }
        }
        let mut properties = vec![];
        let mut points = vec![];
        let mut property_budget = 320_000;
        let mut reading_budget = 520_000;
        let mut truncated = false;
        let mut failures = 0;
        for (port, samples) in &series {
            failures += samples.iter().filter(|p| p.value.is_err()).count();
            if !truncated {
                truncated = !append(
                    &mut properties,
                    &mut property_budget,
                    statistics(port, samples, now - since),
                );
            }
            points.extend(samples.iter().map(|s| (port, s)));
        }
        points.sort_by_key(|(_, s)| s.time());
        let mut readings = vec![];
        for (port, sample) in points
            .iter()
            .rev()
            .take(if bucket.is_some() { 0 } else { limit })
        {
            if !append(&mut readings, &mut reading_budget, sample.reading(port)) {
                break;
            }
        }
        readings.reverse();
        let grouped = bucket.map(|b| periods::summarize(&series, b, since, now));
        truncated |= grouped
            .as_ref()
            .map_or(readings.len() < points.len(), |t| t["truncated"] == true);
        let mut result = json!({
            "did":did,"minutes":minutes,"count":readings.len(),"total":points.len(),
            "from":since,"to":now,"sampledFrom":points.first().map(|(_,p)|p.time()),
            "sampledTo":points.last().map(|(_,p)|p.time()),"errors":failures,
            "historySource":source,"retention":retention,"retentionLimited":retention_limited,
            "windowMs":now-since,"observationsOnly":true,
            "complete":!points.is_empty() && !truncated && !retention_limited && failures==0,
            "truncated":truncated,"readings":readings,"properties":properties
        });
        if let Some(at) = gap {
            result["eventGapAt"] = json!(at);
            result["complete"] = json!(false);
        }
        if let Some(v) = grouped {
            result["buckets"] = v;
        }
        Ok(result)
    }

    /// Health findings are hints over observed points, never a reason to send an action.
    pub fn diagnostics(&self, snapshot: &Value, args: &Value, now: u64) -> Value {
        let below = args["batteryBelow"].as_f64().unwrap_or(20.).clamp(0., 100.);
        let stale_ms = args["staleMinutes"]
            .as_u64()
            .unwrap_or(60)
            .saturating_mul(MINUTE);
        let unchanged_ms = args["unchangedMinutes"]
            .as_u64()
            .unwrap_or(1440)
            .saturating_mul(MINUTE);
        let from = now.saturating_sub(DAY);
        let mut sources = BTreeMap::<String, usize>::new();
        let mut low = vec![];
        let mut issues = vec![];
        let mut budget = 450_000;
        let mut issue_counts = BTreeMap::<&str, usize>::new();
        let mut complete = snapshot["complete"] != false;
        let mut truncated = false;
        let mut scanned = 0;
        let mut timeouts = 0;
        let mut seen = HashSet::new();
        let mut devices = HashSet::new();
        let mut add = |kind: &'static str, mut info: Value| {
            *issue_counts.entry(kind).or_default() += 1;
            info["type"] = json!(kind);
            if !truncated {
                truncated = !append(&mut issues, &mut budget, info);
            }
        };
        for d in snapshot["devices"].as_array().into_iter().flatten() {
            let Some(did) = label(&d["did"]) else {
                complete = false;
                continue;
            };
            if devices.insert(did) {
                let changes = self
                    .inner
                    .lock()
                    .ok()
                    .and_then(|db| {
                        db.online.get(did).map(|rows| {
                            rows.iter()
                                .skip(1)
                                .filter(|(t, _)| (from..=now).contains(t))
                                .count()
                        })
                    })
                    .unwrap_or_default();
                if changes >= 4 {
                    add(
                        "frequent_reconnect",
                        json!({"did":did,"transitions24h":changes}),
                    );
                }
                if d["online"] == false {
                    add("hub_unreachable", json!({"did":did}));
                }
                if d.get("error").is_some_and(|e| !e.is_null()) {
                    complete = false;
                    add("device_unavailable", json!({"did":did}));
                }
            }
            for p in d["properties"].as_array().into_iter().flatten() {
                let Some(port) = Port::parse(did, p) else {
                    complete = false;
                    add("unresolved_property", json!({"did":did}));
                    continue;
                };
                if !seen.insert(port.clone()) {
                    continue;
                }
                scanned += 1;
                let sample = Sample::new(p, p["readAt"].as_u64().unwrap_or(now));
                *sources.entry(sample.source.clone()).or_default() += 1;
                let mut info = port.fields();
                if let Some(name) = sample.name.as_ref() {
                    info["name"] = json!(name)
                }
                let (failed, stable) = self.diagnose_history(&port, &sample, now);
                let failed = failed.max(usize::from(sample.value == Err("timeout")));
                if failed > 0 {
                    timeouts += failed;
                    let mut row = info.clone();
                    row["timeouts24h"] = json!(failed);
                    add("timeout", row);
                }
                let Ok(value) = &sample.value else {
                    complete = false;
                    if let Err(kind) = sample.value
                        && kind != "timeout"
                    {
                        add(kind, info);
                    }
                    continue;
                };
                let observed = sample.observed.unwrap_or(sample.at);
                if observed > now.saturating_add(MINUTE)
                    || (sample.observed.is_some()
                        && sample.at > 0
                        && observed > sample.at.saturating_add(MINUTE))
                {
                    complete = false;
                    add("clock_skew", info);
                    continue;
                }
                if now.saturating_sub(observed) > stale_ms
                    || p["ageMs"].as_u64().is_some_and(|age| age > stale_ms)
                {
                    complete = false;
                    info["ageMs"] = json!(
                        p["ageMs"]
                            .as_u64()
                            .unwrap_or(0)
                            .max(now.saturating_sub(observed))
                    );
                    add("stale", info);
                    continue;
                }
                let name = sample
                    .name
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .replace('_', "-");
                if sample.fault_mapping == FaultMapping::ActiveWithoutCode {
                    let mut signal = info.clone();
                    sample.fault_mapping.mark(&mut signal);
                    add("fault_signal", signal);
                }
                if stable >= unchanged_ms && stable > 0 && is_sensor(&name) {
                    let mut row = info.clone();
                    row["observedSpanMs"] = json!(stable);
                    add("unchanged_sensor", row);
                }
                if let Some(n) = value.as_f64() {
                    let battery = matches!(
                        name.as_str(),
                        "battery-level"
                            | "battery-percentage"
                            | "battery level"
                            | "电池电量"
                            | "电量"
                    ) && sample
                        .unit
                        .as_deref()
                        .is_none_or(|u| matches!(u, "percentage" | "percent" | "%" | "％"));
                    if outside(p, n) || (battery && !(0.0..=100.0).contains(&n)) {
                        add("out_of_range", info);
                    } else if battery && n < below {
                        info["value"] = json!(n);
                        info["unit"] = json!("%");
                        low.push(info);
                    }
                }
            }
        }
        low.sort_by(|a, b| {
            a["value"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["value"].as_f64().unwrap())
        });
        let low_count = low.len();
        let mut low_battery = vec![];
        let mut battery_budget = 200_000;
        for row in low {
            if !append(&mut low_battery, &mut battery_budget, row) {
                truncated = true;
                break;
            }
        }
        json!({"summary":{"deviceCount":devices.len(),"propertyCount":scanned,"issueCounts":issue_counts,"lowBatteryCount":low_count,"timeouts24h":timeouts},
            "lowBattery":low_battery,"issues":issues,"sourceCounts":sources,"truncated":truncated,"complete":!truncated && complete})
    }

    fn diagnose_history(&self, port: &Port, current: &Sample, now: u64) -> (usize, u64) {
        let Ok(db) = self.inner.lock() else {
            return (0, 0);
        };
        let Some(rows) = db.series.get(port) else {
            return (0, 0);
        };
        let from = now.saturating_sub(DAY);
        let timeouts = rows
            .iter()
            .filter(|p| (from..=now).contains(&p.at) && p.value == Err("timeout"))
            .count();
        let mut start = current.time();
        let mut n = 0;
        // Require independent evidence with no errors or long gaps. A replayed cache hit
        // or two isolated identical measurements do not establish a stuck sensor.
        for p in rows.iter().rev() {
            if p.time() > current.time() {
                continue;
            }
            if p.value != current.value
                || p.unit != current.unit
                || p.source != current.source
                || start.saturating_sub(p.time()) > MAX_GAP
            {
                break;
            }
            n += 1;
            start = p.time();
        }
        (timeouts, if n >= 3 { current.time() - start } else { 0 })
    }
}

fn is_sensor(name: &str) -> bool {
    matches!(
        name,
        "temperature"
            | "current-temperature"
            | "environment-temperature"
            | "humidity"
            | "relative-humidity"
            | "illumination"
            | "illuminance"
            | "pm2.5-density"
            | "co2-density"
            | "air-quality"
            | "electric-power"
            | "温度"
            | "湿度"
            | "光照度"
    )
}

fn outside(p: &Value, n: f64) -> bool {
    let range = &p["range"];
    let min = range["min"].as_f64();
    let max = range["max"].as_f64();
    if min.is_some_and(|v| n < v) || max.is_some_and(|v| n > v) {
        return true;
    }
    if let (Some(min), Some(step)) = (min, range["step"].as_f64().filter(|s| *s > 0.)) {
        let units = (n - min) / step;
        return (units - units.round()).abs() > 1e-6;
    }
    false
}

fn statistics(port: &Port, points: &[Arc<Sample>], window_ms: u64) -> Value {
    let first = &points[0];
    let last = points.last().unwrap();
    let mut prior: Option<&Sample> = None;
    let mut valid = 0;
    let mut numeric = 0;
    let mut mean = 0.;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut changes = 0;
    let mut last_change = None;
    let mut stale = 0;
    let mut events = 0;
    let mut sources = BTreeMap::<&str, usize>::new();
    let mut covered = 0;
    let mut states = BTreeMap::<String, u64>::new();
    let mut mixed_units = false;
    let mut state_overflow = false;
    for point in points {
        *sources.entry(&point.source).or_default() += 1;
        if point.source.ends_with("_event") {
            events += 1;
        }
        let Ok(value) = &point.value else {
            if point.value == Err("stale") {
                stale += 1
            }
            prior = None;
            continue;
        };
        valid += 1;
        mixed_units |= point.unit != last.unit;
        if let Some(n) = value.as_f64() {
            numeric += 1;
            mean = mean * ((numeric - 1) as f64 / numeric as f64) + n / numeric as f64;
            min = min.min(n);
            max = max.max(n);
        }
        if let Some(prev) = prior {
            let delta = point.time() - prev.time();
            let earlier = prev.value.as_ref().unwrap();
            if prev.unit == point.unit && prev.source == point.source && !same_value(earlier, value)
            {
                changes += 1;
                last_change = Some(point.time());
            }
            if prev.unit == point.unit && prev.source == point.source && delta <= MAX_GAP {
                covered += delta;
                if earlier.is_boolean()
                    || earlier.is_string()
                    || matches!(
                        prev.name.as_deref(),
                        Some(
                            "on" | "power"
                                | "switch"
                                | "contact-state"
                                | "motion-state"
                                | "occupancy-status"
                        )
                    )
                {
                    let state = match earlier {
                        Value::Bool(true)
                            if prev.fault_mapping == FaultMapping::ActiveWithoutCode =>
                        {
                            "fault_signal".into()
                        }
                        Value::Bool(true) => "on".into(),
                        Value::Bool(false) => "off".into(),
                        _ => earlier
                            .as_str()
                            .map_or_else(|| earlier.to_string(), str::to_owned),
                    };
                    if states.len() < 16 || states.contains_key(&state) {
                        *states.entry(state).or_default() += delta;
                    } else {
                        state_overflow = true;
                    }
                }
            }
        }
        prior = Some(point);
    }
    let mut stat = json!({"siid":port.siid,"piid":port.piid,"count":points.len(),"firstAt":first.time(),"lastAt":last.time(),
        "valid":valid,"errors":points.len()-valid-stale,"stale":stale,"changes":changes,"lastChangeObservedAt":last_change,"eventCount":events,
        "sourceCounts":sources,"coveredMs":covered,"gapMs":last.time()-first.time()-covered,"unobservedMs":window_ms-covered,
        "mixedUnits":mixed_units});
    if let Some(name) = &last.name {
        stat["name"] = json!(name)
    }
    if let Some(unit) = &last.unit
        && !mixed_units
    {
        stat["unit"] = json!(unit)
    }
    if numeric > 0 && numeric == valid && !mixed_units && mean.is_finite() {
        stat["min"] = json!(min);
        stat["max"] = json!(max);
        stat["mean"] = json!(mean);
    }
    if !states.is_empty() {
        stat["estimatedDurationsMs"] = json!(states);
        stat["durationTruncated"] = json!(state_overflow);
        stat["maxGapMs"] = json!(MAX_GAP);
    }
    periods::quality(points, &mut stat);
    stat
}

#[cfg(test)]
mod persistence_tests {
    use super::*;

    fn reading(at: u64) -> Value {
        json!({"source":"hub","did":"lamp","siid":2,"piid":1,"value":false,"readAt":at,"name":"on"})
    }

    #[test]
    fn calendar_aggregation_uses_retained_rows_before_display_limit() {
        let db = Samples::default();
        let q = HistoryQuery::parse(
            &json!({"did":"lamp","bucket":"day","minutes":129600,"limit":1}),
            90 * DAY,
        )
        .unwrap();
        let archive = ArchivedHistory {
            points: (0..700)
                .map(|n| ArchivedPoint::from_reading(&reading(80 * DAY + n * MINUTE)).unwrap())
                .collect(),
            retention_limited: false,
            event_gap_at: None,
            days: 90,
            max_rows: 10000,
        };
        let r = db.with_archive(&q, Some(archive)).unwrap();
        assert_eq!(r["buckets"]["items"][0]["count"], 700);
        assert_eq!(r["buckets"]["items"][0]["coveredMs"], 699 * MINUTE);
        assert_eq!(r["buckets"]["truncated"], false);
        assert_eq!(r["readings"], json!([]));
        assert!(HistoryQuery::parse(&json!({"did":"lamp","bucket":"year"}), DAY).is_err());
    }
    #[test]
    fn only_native_local_scalars_can_leave_the_session() {
        for (key, val) in [
            ("name", json!("access-code-password")),
            ("value", json!("arbitrary text")),
            ("desc", json!("bind-key")),
            ("source", json!("ha_cache")),
            ("source", json!("hub_event")),
            ("source", json!("cloud")),
            ("cached", json!(true)),
            ("stale", json!(true)),
            ("error", json!("no_value")),
            ("readAt", json!(null)),
            ("piid", json!(0)),
        ] {
            let mut row = reading(10);
            row[key] = val;
            assert!(ArchivedPoint::from_reading(&row).is_none());
        }
    }

    #[test]
    fn reconnect_history_does_not_enter_current_cache_or_duplicate_live_evidence() {
        let db = Samples::default();
        let q = HistoryQuery::parse(&json!({"did":"lamp"}), 42).unwrap();
        let archived = ArchivedHistory {
            points: vec![
                ArchivedPoint::from_reading(&reading(10)).unwrap(),
                ArchivedPoint::from_reading(&reading(20)).unwrap(),
            ],
            retention_limited: false,
            event_gap_at: None,
            days: 30,
            max_rows: 12_000,
        };
        db.observe(&reading(20));
        let old_revision = db.revision();
        assert!(db.latest("lamp", 2, 1).is_some());
        db.invalidate_device("lamp", 25);
        assert!(!db.observe_at(&reading(26), old_revision));
        let mut other = reading(26);
        other["did"] = json!("sensor");
        assert!(db.observe_at(&other, old_revision));
        assert!(db.latest("sensor", 2, 1).is_some());
        assert!(db.latest("lamp", 2, 1).is_none());
        let report = db.with_archive(&q, Some(archived)).unwrap();
        assert_eq!(report["total"], 2);
        assert_eq!(report["readings"][0]["readAt"], 10);
        assert_eq!(report["readings"][1]["readAt"], 20);
        assert!(db.latest("lamp", 2, 1).is_none());
        db.observe(&reading(35));
        assert_eq!(db.latest("lamp", 2, 1).unwrap()["readAt"], 35);
    }
}
