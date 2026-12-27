//! Rule diagnostics, never execution. Log edges are evidence of past activity.
//! The current graph, samples and clock cannot explain the past by themselves.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use futures_util::{StreamExt, stream};
use mijia_rules::{
    GraphId,
    model::Graph,
    nodes::{WireIndex, links},
    validation::references,
};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{
    Error, Result,
    inventory::{Inventory, READ_TIMEOUT},
    ports::ReadMethod,
    query,
};

/// Only read explicitly referenced slots. Reading the whole scope would also
/// collect unrelated values. Duplicate references share one RPC and deadline.
pub async fn variables(inventory: &Inventory, nodes: &[Value]) -> Result<Value> {
    let mut keys = BTreeSet::new();
    for r in references(nodes) {
        if r.scope.trim().is_empty() || r.id.trim().is_empty() {
            return Err(Error::Invalid("variable reference"));
        }
        keys.insert((r.scope.to_owned(), r.id.to_owned()));
    }
    let deadline = Instant::now() + READ_TIMEOUT;
    let reader = &inventory.lease().hub;
    let reads = stream::iter(keys)
        .map(|(scope, id)| async move {
            let mut entry = json!({"scope":scope,"id":id});
            if crate::samples::sensitive(&id) {
                entry["error"] = json!("redacted");
                return entry;
            }
            if Instant::now() >= deadline {
                entry["error"] = json!("timeout");
                return entry;
            }
            let result = timeout_at(
                deadline,
                reader.read(
                    ReadMethod::GetVarValue,
                    json!({"scope":scope,"id":id}),
                    READ_TIMEOUT,
                ),
            )
            .await;
            match result {
                Ok(Ok(mut item))
                    if item.is_object()
                        && item.get("id").is_none_or(|v| v == id.as_str())
                        && item.get("scope").is_none_or(|v| v == scope.as_str())
                        && (item["value"].is_string() || item["value"].is_number()) =>
                {
                    if item["value"].as_str().is_some_and(|s| s.len() > 4096) {
                        entry["error"] = json!("value_too_large");
                    } else {
                        entry["type"] = json!(if item["value"].is_string() {
                            "string"
                        } else {
                            "number"
                        });
                        entry["value"] = item["value"].take();
                    }
                }
                Ok(Ok(_)) => entry["error"] = json!("invalid_variable_response"),
                Ok(Err(Error::Timeout(_))) | Err(_) => entry["error"] = json!("timeout"),
                Ok(Err(_)) => entry["error"] = json!("variable_unavailable"),
            }
            entry
        })
        .buffered(8);
    tokio::pin!(reads);
    let mut values = Vec::new();
    let mut bytes = 0;
    let mut complete = true;
    while let Some(item) = reads.next().await {
        bytes += item.to_string().len();
        if bytes > 192 * 1024 {
            return Ok(json!({"variables":values,"complete":false,"truncated":true}));
        }
        complete &= item.get("error").is_none();
        values.push(item);
    }
    Ok(json!({"variables":values,"complete":complete}))
}

type Evaluation<T> = std::result::Result<T, &'static str>;

fn variable_key(p: &Value) -> Option<(&str, &str)> {
    Some((p["scope"].as_str()?, p["id"].as_str()?))
}

fn address(p: &Value) -> Option<(&str, u64, u64)> {
    Some((p["did"].as_str()?, p["siid"].as_u64()?, p["piid"].as_u64()?))
}

struct Samples<'a> {
    devices: HashMap<&'a str, &'a Value>,
    props: HashMap<(&'a str, u64, u64), &'a Value>,
    vars: HashMap<(&'a str, &'a str), &'a Value>,
}

impl<'a> Samples<'a> {
    fn new(snapshot: &'a Value) -> Self {
        let mut devices = HashMap::new();
        let mut props = HashMap::new();
        let mut vars = HashMap::new();
        for device in snapshot["devices"].as_array().into_iter().flatten() {
            let Some(did) = device["did"].as_str() else {
                continue;
            };
            devices.insert(did, device);
            for sample in device["properties"].as_array().into_iter().flatten() {
                if let (Some(s), Some(p)) = (sample["siid"].as_u64(), sample["piid"].as_u64()) {
                    props.insert((did, s, p), sample);
                }
            }
        }
        for item in snapshot["variables"].as_array().into_iter().flatten() {
            if let Some(key) = variable_key(item) {
                vars.insert(key, item);
            }
        }
        Self {
            devices,
            props,
            vars,
        }
    }

    fn property(&self, node: &Value) -> Evaluation<&Value> {
        let key = address(&node["props"]).ok_or("no_property_address")?;
        let device = self.devices.get(key.0).ok_or("device_not_sampled")?;
        if device["found"] == false || device["error"] == "unknown_device" {
            return Err("device_missing");
        }
        if device["online"] == false {
            return Err("device_offline");
        }
        if device["error"] == "rule_urn_mismatch" {
            return Err("urn_mismatch");
        }
        if device.get("error").is_some_and(|v| !v.is_null()) {
            return Err("device_unavailable");
        }
        if let (Some(a), Some(b)) = (node["cfg"]["urn"].as_str(), device["urn"].as_str())
            && a != b
        {
            return Err("urn_mismatch");
        }
        let sample = *self.props.get(&key).ok_or_else(|| {
            let missing = device["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| {
                    p["error"] == "unknown_property"
                        && p["name"].as_str() == Some(&format!("{}/{}", key.1, key.2))
                });
            if missing {
                "unknown_property"
            } else {
                "property_not_sampled"
            }
        })?;
        if sample["source"] == "ha_cache" {
            return Err("unverified_cache");
        }
        if sample.get("did").is_some_and(|d| d != key.0) {
            return Err("property_target_mismatch");
        }
        if ["name", "desc"].iter().any(|field| {
            sample[*field]
                .as_str()
                .is_some_and(crate::samples::sensitive)
        }) {
            return Err("redacted");
        }
        if let Some(error) = sample.get("error").filter(|e| !e.is_null()) {
            return Err(match error.as_str().or_else(|| error["code"].as_str()) {
                Some("not_readable") => "not_readable",
                Some("unknown_property") => "unknown_property",
                Some("unsupported_format") => "unsupported_format",
                Some("timeout") => "timeout",
                Some("offline" | "device_offline") => "device_offline",
                _ => "property_unavailable",
            });
        }
        if sample["stale"] == true {
            return Err("stale_property");
        }
        if sample["faultCodeKnown"] == false {
            return Err("fault_code_unknown");
        }
        if !scalar(&sample["value"]) {
            return Err("missing_value");
        }
        Ok(sample)
    }

    fn variable(&self, p: &Value) -> Evaluation<&Value> {
        let key = variable_key(p).ok_or("missing_variable_reference")?;
        if crate::samples::sensitive(key.1) {
            return Err("redacted");
        }
        let sample = *self.vars.get(&key).ok_or("variable_not_sampled")?;
        if sample.get("error").is_some_and(|e| !e.is_null()) {
            return Err("variable_unavailable");
        }
        if sample["stale"] == true {
            return Err("stale_variable");
        }
        if !scalar(&sample["value"]) {
            return Err("missing_value");
        }
        Ok(sample)
    }
}

fn scalar(v: &Value) -> bool {
    v.is_number() || v.is_boolean() || v.is_string()
}

fn number(v: &Value) -> Evaluation<f64> {
    v.as_f64()
        .filter(|n| n.abs() <= 9_007_199_254_740_991.0)
        .ok_or("invalid_number")
}

fn equal(left: &Value, right: &Value) -> Evaluation<bool> {
    match (left, right) {
        (Value::Number(_), Value::Number(_)) => Ok(number(left)? == number(right)?),
        (Value::String(_), Value::String(_)) | (Value::Bool(_), Value::Bool(_)) => {
            Ok(left == right)
        }
        _ => Err("type_mismatch"),
    }
}

fn predicate(p: &Value, actual: &Value) -> Evaluation<bool> {
    let v = &p["v1"];
    match p["operator"].as_str() {
        Some("=") => equal(actual, v),
        Some("!=") => equal(actual, v).map(|pass| !pass),
        Some(">") => Ok(number(actual)? > number(v)?),
        Some("<") => Ok(number(actual)? < number(v)?),
        Some(">=") => Ok(number(actual)? >= number(v)?),
        Some("<=") => Ok(number(actual)? <= number(v)?),
        Some("between") => {
            let (a, b, x) = (number(v)?, number(&p["v2"])?, number(actual)?);
            if a > b {
                return Err("invalid_interval");
            }
            Ok((a..=b).contains(&x))
        }
        Some("include") => {
            let list = v
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("invalid_membership")?;
            let mut matched = false;
            for item in list {
                matched |= equal(actual, item)?;
            }
            Ok(matched)
        }
        _ => Err("unknown_operator"),
    }
}

fn seconds(t: &Value) -> Evaluation<u64> {
    match (
        t["hour"].as_u64(),
        t["minute"].as_u64(),
        t["second"].as_u64(),
    ) {
        (Some(h @ 0..=23), Some(m @ 0..=59), Some(s @ 0..=59)) => Ok(h * 3600 + m * 60 + s),
        _ => Err("invalid_time"),
    }
}

// Local calendar used by the gateway. A night range belongs to its starting
// weekday. Workday/holiday calendars cannot be inferred from weekdays.
fn time_range(p: &Value, now: u64) -> Evaluation<bool> {
    let (start, end) = (seconds(&p["start"])?, seconds(&p["end"])?);
    if start == end {
        return Err("ambiguous_time_range");
    }
    let local = now / 1000 + 8 * 3600;
    let t = local % 86400;
    let overnight = start > end;
    let inside = if overnight {
        t >= start || t < end
    } else {
        (start..end).contains(&t)
    };
    let Some(filter) = p.get("filter") else {
        return Ok(inside);
    };
    if filter.get("inHoliday").is_some() {
        return Err("holiday_calendar_unavailable");
    }
    if filter
        .as_object()
        .is_none_or(|map| map.keys().any(|key| key != "day"))
    {
        return Err("unsupported_date_filter");
    }
    let Some(day) = filter.get("day") else {
        return Ok(inside);
    };
    let days = day
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("invalid_weekdays")?;
    if days.iter().any(|v| v.as_u64().is_none_or(|n| n > 6)) {
        return Err("invalid_weekdays");
    }
    let weekday = (local / 86400 + 4 - u64::from(overnight && t < end)) % 7;
    Ok(inside && days.iter().any(|d| d == weekday))
}

// Evaluate only a state port's current truth value. The trigger input is
// historical evidence only. A trigger pulse cannot be deduced from a snapshot.
type Inputs<'a> = HashMap<(&'a str, &'a str), Vec<&'a str>>;

fn incoming(nodes: &[Value]) -> Inputs<'_> {
    let wires = WireIndex::new(nodes);
    let mut incoming = Inputs::new();
    for source in nodes {
        for (port, target) in links(source) {
            if let Some((to, input)) = target.rsplit_once('.')
                && wires.destination(target) == Some(to)
                && port == "output"
            {
                incoming
                    .entry((to, input))
                    .or_default()
                    .push(source["id"].as_str().expect("checked graph"));
            }
        }
    }
    incoming
}

fn gate(
    node: &Value,
    inputs: &Inputs<'_>,
    states: &HashMap<&str, Evaluation<bool>>,
) -> Option<Evaluation<bool>> {
    let id = node["id"].as_str()?;
    let kind = node["type"].as_str()?;
    let ports = match kind {
        "condition" => vec!["condition"],
        "logicNot" => vec!["input"],
        "logicOr" | "logicAnd" => node["inputs"]
            .as_object()?
            .keys()
            .map(String::as_str)
            .collect(),
        _ => return None,
    };
    if ports.is_empty() {
        return Some(Err("missing_input"));
    }
    let mut values = Vec::with_capacity(ports.len());
    for port in ports {
        let Some([source]) = inputs.get(&(id, port)).map(Vec::as_slice) else {
            return Some(Err("missing_or_ambiguous_input"));
        };
        let Ok(value) = states.get(source)? else {
            return Some(Err("unknown_input"));
        };
        values.push(*value);
    }
    Some(Ok(match kind {
        "logicNot" => !values[0],
        "logicOr" => values.contains(&true),
        "logicAnd" => !values.contains(&false),
        _ => values[0],
    }))
}

// Keep the evidence needed for numeric and boolean diagnostics. Don't echo
// text literals (for instance notification content), card configs or log data.
fn describe(out: &mut Value, sample: &Value) {
    if !sample["value"].is_string() {
        out["actual"] = sample["value"].clone()
    }
    for key in ["observedAt", "readAt", "ageMs"] {
        if sample[key].is_u64() {
            out[key] = sample[key].clone();
        }
    }
    if sample["cached"].is_boolean() {
        out["cached"] = sample["cached"].clone();
    }
    if sample["source"].as_str().is_some_and(|s| {
        s.len() <= 64
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    }) {
        out["source"] = sample["source"].clone();
    }
}

fn observed(node: &Value, samples: &Samples<'_>, out: &mut Value, now: u64) -> Evaluation<bool> {
    let p = &node["props"];
    let sample = match node["type"].as_str() {
        Some("timeRange") => return time_range(p, now),
        Some("deviceInput") if p.get("eiid").is_some() => return Err("event_only"),
        Some("deviceInput" | "deviceGet") => samples.property(node)?,
        Some("varChange" | "varGet") => samples.variable(p)?,
        _ => return Err("runtime_state_required"),
    };
    describe(out, sample);
    if matches!(
        p["operator"].as_str(),
        Some("=" | "!=" | "<" | "<=" | ">" | ">=" | "between" | "include")
    ) {
        out["operator"] = p["operator"].clone();
    }
    if p["v1"].is_boolean()
        || p["v1"].is_number()
        || p["v1"]
            .as_array()
            .is_some_and(|v| v.len() <= 32 && v.iter().all(Value::is_number))
    {
        out["v1"] = p["v1"].clone();
    }
    if p["v2"].is_number() {
        out["v2"] = p["v2"].clone()
    }
    predicate(p, &sample["value"])
}

fn compare(node: &Value, samples: &Samples<'_>, out: &mut Value) -> Evaluation<bool> {
    let p = &node["props"];
    let sample = samples.property(node)?;
    describe(out, sample);
    let expected = if variable_key(p).is_some() {
        out["basis"] = json!("current_variable");
        &samples.variable(p)?["value"]
    } else if node["type"] == "deviceOutput" && p.get("value").is_some() {
        out["basis"] = json!("configured_value");
        &p["value"]
    } else {
        return Err("missing_expected_value");
    };
    if expected.is_number() || expected.is_boolean() {
        out["expected"] = expected.clone()
    }
    if p["dtype"] == "boolean" && sample["value"].is_boolean() && expected.is_number() {
        return match number(expected)? {
            0.0 => Ok(sample["value"] == false),
            1.0 => Ok(sample["value"] == true),
            _ => Err("non_boolean_variable"),
        };
    }
    equal(&sample["value"], expected)
}

fn evaluate(graph: &Graph, snapshot: &Value, now: u64, receipts: &HashMap<&str, u64>) -> Value {
    let samples = Samples::new(snapshot);
    let mut conditions = vec![];
    let mut comparisons = vec![];
    let mut blocked = vec![];
    let mut unknown = vec![];
    let mut states = HashMap::new();
    let mut gates = vec![];
    let inputs = incoming(graph.nodes());
    for node in graph.nodes() {
        let id = node["id"].as_str().expect("checked ID");
        let kind = node["type"].as_str().expect("checked type");
        let p = &node["props"];
        let mut row = json!({"nodeId":id,"type":kind});
        for key in ["scope", "id", "did", "siid", "piid"] {
            if let Some(field) = p.get(key) {
                row[key] = field.clone();
            }
        }
        match kind {
            "deviceGetSetVar" | "deviceInputSetVar" | "deviceOutput" => {
                if p["piid"].is_null() {
                    continue;
                }
                match compare(node, &samples, &mut row) {
                    Ok(matches) => row["matches"] = json!(matches),
                    Err(reason) => {
                        row["matches"] = Value::Null;
                        row["reason"] = json!(reason);
                        unknown.push(id);
                    }
                }
                if let Some(at) = receipts.get(id) {
                    row["lastReceiptAt"] = json!(at);
                    if let Some(observed) = row["observedAt"].as_u64() {
                        row["sampleAfterReceipt"] = json!(observed > *at);
                    }
                }
                comparisons.push(row);
            }
            "logicAnd" | "logicOr" | "logicNot" | "condition" => gates.push(node),
            "deviceInput" | "deviceGet" | "varChange" | "varGet" | "timeRange" | "register"
            | "statusLast" | "counter" => {
                let tested = observed(node, &samples, &mut row, now);
                if !matches!(kind, "deviceGet" | "varGet") {
                    states.insert(id, tested);
                }
                match tested {
                    Ok(met) => {
                        row["met"] = json!(met);
                        if matches!(kind, "deviceGet" | "varGet") {
                            row["branchIfQueried"] = json!(if met { "output" } else { "output2" });
                        }
                        if !met
                            && matches!(kind, "deviceGet" | "varGet")
                            && links(node).any(|(port, _)| port == "output")
                        {
                            row["blockedPort"] = json!("output");
                            blocked.push(id);
                        }
                    }
                    Err(reason) => {
                        row["met"] = Value::Null;
                        row["reason"] = json!(reason);
                        unknown.push(id);
                    }
                }
                conditions.push(row);
            }
            _ => {}
        }
    }
    // Topological evaluation visits each gate once, even in reversed graphs.
    // Cycles and their dependents remain unknown. Only the state input of a
    // condition matters here; its trigger may itself be part of an event loop.
    let indices: HashMap<_, _> = gates
        .iter()
        .enumerate()
        .map(|(i, n)| (n["id"].as_str().unwrap(), i))
        .collect();
    let mut dependents = vec![Vec::new(); gates.len()];
    let mut waiting = vec![0usize; gates.len()];
    for ((to, port), sources) in &inputs {
        let Some(&target) = indices.get(to) else {
            continue;
        };
        if gates[target]["type"] == "condition" && *port != "condition" {
            continue;
        }
        for source in sources {
            if let Some(&parent) = indices.get(source) {
                dependents[parent].push(target);
                waiting[target] += 1;
            }
        }
    }
    let mut ready: Vec<_> = (0..gates.len()).filter(|&i| waiting[i] == 0).collect();
    while let Some(i) = ready.pop() {
        let node = gates[i];
        let result = gate(node, &inputs, &states).unwrap_or(Err("unresolved_dependency"));
        states.insert(node["id"].as_str().unwrap(), result);
        for &child in &dependents[i] {
            waiting[child] -= 1;
            if waiting[child] == 0 {
                ready.push(child);
            }
        }
    }
    for node in gates {
        let id = node["id"].as_str().unwrap();
        let mut row = json!({"nodeId":id,"type":node["type"]});
        match states
            .get(id)
            .copied()
            .unwrap_or(Err("unresolved_dependency"))
        {
            Ok(met) => {
                row["met"] = json!(met);
                if node["type"] == "condition" {
                    row["branchIfTriggered"] = json!(if met { "met" } else { "unmet" });
                    if !met && links(node).any(|(port, _)| port == "met") {
                        row["blockedPort"] = json!("met");
                        blocked.push(id);
                    }
                }
            }
            Err(reason) => {
                row["met"] = Value::Null;
                row["reason"] = json!(reason);
                unknown.push(id);
            }
        }
        conditions.push(row);
    }
    json!({"evaluatedAt":now,"timeZone":"Asia/Shanghai","conditions":conditions,
        "blockingCards":blocked,"unknownCards":unknown,"comparisons":comparisons})
}

// Bind output/input pairs against the actual graph. Splitting at the first
// dot would associate a legacy node such as "lamp.old" with "lamp".
struct History<'a> {
    result: Value,
    receipts: HashMap<&'a str, u64>,
    complete: bool,
}

fn history<'a>(
    graph: &'a Graph,
    raw: Option<&str>,
    now: u64,
    minutes: u64,
    limit: usize,
) -> History<'a> {
    let Some(log) = raw else {
        return History {
            result: json!({"available":false,"minutes":minutes,"total":0,"truncated":false,"events":[],"branchEvidence":[]}),
            receipts: HashMap::new(),
            complete: false,
        };
    };
    let since = now.saturating_sub(minutes * 60_000);
    let mut ids = HashSet::new();
    let mut edges = HashMap::new();
    let mut branches = HashSet::new();
    let index = WireIndex::new(graph.nodes());
    for node in graph.nodes() {
        let from = node["id"].as_str().unwrap();
        ids.insert(from);
        for (port, wire) in links(node) {
            if let Some((to, input)) = wire.rsplit_once('.')
                && index.destination(wire) == Some(to)
            {
                if matches!(
                    (node["type"].as_str(), port),
                    (Some("condition"), "met" | "unmet")
                        | (Some("deviceGet" | "varGet"), "output" | "output2")
                ) {
                    branches.insert((from, port));
                }
                edges.insert((format!("{from}.{port}"), wire), (from, port, to, input));
            }
        }
    }
    let mut branch_hits = BTreeMap::new();
    let mut records = BTreeMap::new();
    let mut receipts = HashMap::new();
    let mut total = 0;
    let mut dropped = 0;
    for (seq, line) in log.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.splitn(7, '|');
        let (Some(_), Some(time), Some(kind), Some(rule)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            dropped += 1;
            continue;
        };
        if rule != graph.id() || !matches!(kind, "i" | "l") {
            continue;
        }
        let Ok(at) = time.parse::<u64>() else {
            dropped += 1;
            continue;
        };
        if !(since..=now).contains(&at) {
            continue;
        }
        let (Some(source), Some(payload)) = (fields.next(), fields.next()) else {
            dropped += 1;
            continue;
        };
        let event = if kind == "l" {
            let Some(&(from, port, to, input)) = edges.get(&(source.to_owned(), payload)) else {
                dropped += 1;
                continue;
            };
            if !ids.contains(to) {
                dropped += 1;
                continue;
            }
            if branches.contains(&(from, port)) {
                // A card with several destinations may emit several link records.
                // This is evidence of a logged route, not a count of executions.
                let (links, last) = branch_hits.entry((from, port)).or_insert((0usize, at));
                *links += 1;
                *last = (*last).max(at);
            }
            json!({"at":at,"kind":"link","fromNode":from,"fromPort":port,"toNode":to,"toPort":input})
        } else {
            let Some(&node_id) = ids.get(source) else {
                dropped += 1;
                continue;
            };
            let kind = if payload == "success" && fields.next().is_none() {
                let prior = receipts.entry(node_id).or_insert(at);
                *prior = at.max(*prior);
                "receipt"
            } else {
                "input"
            };
            json!({"at":at,"kind":kind,"nodeId":node_id})
        };
        total += 1;
        records.insert((at, seq), event);
        if records.len() > limit {
            records.pop_first();
        }
    }
    let events = records.into_values().collect::<Vec<_>>();
    let mut hits = branch_hits.into_iter().collect::<Vec<_>>();
    hits.sort_by_key(|(_, (_, last))| std::cmp::Reverse(*last));
    let branch_truncated = hits.len() > 128;
    let evidence=hits.into_iter().take(128)
        .map(|((id,port),(count,last))|json!({"nodeId":id,"fromPort":port,"loggedLinks":count,"lastAt":last}))
        .collect::<Vec<_>>();
    History {
        result: json!({"available":true,"minutes":minutes,"total":total,"truncated":total>limit,
        "skipped":dropped,"events":events,"branchEvidence":evidence,
        "branchEvidenceTruncated":branch_truncated}),
        receipts,
        complete: dropped == 0,
    }
}

/// Read the original hub again to avoid joining a new graph to an old
/// snapshot. A lost log response does not invalidate trusted current readings.
pub async fn trace(
    inventory: &Inventory,
    args: &Value,
    now: u64,
    snapshot: &Value,
) -> Result<Value> {
    let id = args["id"]
        .as_str()
        .ok_or(Error::Invalid("rule ID"))?
        .parse::<GraphId>()?;
    let bound = |key: &'static str, default: u64, max: u64| {
        args.get(key)
            .map_or(Some(default), Value::as_u64)
            .filter(|v| (1..=max).contains(v))
            .ok_or(Error::Invalid(key))
    };
    let minutes = bound("minutes", 60, 10080)?;
    let limit = bound("limit", 100, 500)? as usize;
    let hub = inventory.lease().hub.as_ref();
    let (graph, logs) = tokio::join!(
        query::graph(hub, &id),
        hub.read(ReadMethod::GetLog, json!({"num":0}), READ_TIMEOUT)
    );
    let graph = graph?;
    let version = graph.revisions()?;
    if snapshot
        .get("graphHash")
        .is_some_and(|hash| hash != version.hash.as_str())
        || snapshot
            .get("graphId")
            .is_some_and(|other| other != graph.id())
        || snapshot["graph"]
            .get("id")
            .is_some_and(|other| other != graph.id())
    {
        return Err(Error::Conflict("rule changed during snapshot"));
    }
    let history = history(
        &graph,
        logs.as_ref().ok().and_then(Value::as_str),
        now,
        minutes,
        limit,
    );
    let current = evaluate(&graph, snapshot, now, &history.receipts);
    let mut warnings = vec![
        "日志仅表示已记录的活动，不能把同一窗口内的所有卡片当作同一次执行。当前条件和设备状态不能证明历史触发原因或动作结果。",
    ];
    if graph.nodes().iter().any(|n| n["type"] == "timeRange") {
        warnings.push("固定时段按北京时间、起点包含终点不包含、跨夜归起始日推算。节假日、运行时记忆和持续时长无法由单次快照确定。");
    }
    if snapshot["complete"] == false {
        warnings.push("部分当前值缺失或过期，未知条件不等于不满足。");
    }
    if !history.complete {
        warnings.push("日志读取失败或存在无法关联当前卡片的记录，执行路径可能不完整。");
    }
    if history.result["truncated"] == true {
        warnings.push("仅保留最新的日志条目。");
    }
    if history.result["branchEvidence"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        warnings.push("分支证据统计所选时段内与当前连线匹配的日志条数。一张卡片可连接多个目标，条数不能直接换算为运行次数。");
    }
    if history.result["branchEvidenceTruncated"] == true {
        warnings.push("分支证据仅列最近活跃的 128 个输出端口。");
    }
    if !graph.enabled() {
        warnings.push("规则当前未启用。");
    }
    let complete = history.complete && snapshot["complete"] != false;
    Ok(
        json!({"id":graph.id(),"name":graph.name(),"enable":graph.enabled(),"hash":version.hash,
        "layoutHash":version.layout_hash,"history":history.result,"current":current,
        "complete":complete,"warnings":warnings}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_fault_signal_cannot_establish_numeric_or_boolean_conditions() {
        let snapshot = json!({"devices":[{"did":"fountain","properties":[{
            "siid":2,"piid":1,"source":"hub","value":true,
            "faultCodeKnown":false,"faultActive":true,"declaredDtype":"uint8","dtype":"bool"
        }]}]});
        let samples = Samples::new(&snapshot);
        for expected in [json!(1), json!(true)] {
            let node = json!({"type":"deviceGet","props":{"did":"fountain","siid":2,"piid":1,
               "operator":"=","v1":expected}});
            assert_eq!(
                observed(&node, &samples, &mut json!({}), 0),
                Err("fault_code_unknown")
            );
            assert_eq!(
                compare(&node, &samples, &mut json!({})),
                Err("fault_code_unknown")
            );
        }
    }
}
