use jiff::{Timestamp, tz::Offset};
use mijia_rules::language::msg;
use mijia_rules::{
    GraphId,
    model::Graph,
    nodes::{WireIndex, links},
    notes,
    text::{self, Context},
    validation::{Definitions, EditorModel, mentions_variable},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};

use crate::{
    Error, Result,
    inventory::{Inventory, READ_TIMEOUT, graph_list},
    ports::{HubReader, ReadMethod},
};

mod card_checks;
pub use card_checks::{CardChecks, check_cards};
mod evidence;
pub use evidence::device_evidence;

/// Shared by the request reader and the serialized feedback check.
pub async fn request_timestamp(
    hub: &dyn HubReader,
    graph: &GraphId,
    variable: &mijia_rules::VariableId,
) -> Result<u64> {
    let scope = graph.scope();
    let data = hub
        .read(
            ReadMethod::GetVarValue,
            json!({"scope":scope,"id":variable}),
            READ_TIMEOUT,
        )
        .await?;
    bridge_timestamp(&data, graph, variable)
}

pub fn bridge_timestamp(
    data: &Value,
    graph: &GraphId,
    variable: &mijia_rules::VariableId,
) -> Result<u64> {
    let scope = graph.scope();
    if data.get("scope").is_some_and(|s| s != scope.as_str())
        || data.get("id").is_some_and(|i| i != variable.as_str())
    {
        return Err(Error::Protocol("bridge variable"));
    }
    data["value"]
        .as_f64()
        .filter(|v| v.fract() == 0. && (0.0..=9_007_199_254_740_991.).contains(v))
        .map(|v| v as u64)
        .or_else(|| {
            let s = data["value"].as_str()?;
            if s.len() > 16 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse().ok().filter(|n| *n <= 9_007_199_254_740_991)
        })
        .ok_or(Error::Protocol("bridge timestamp"))
}

pub async fn graph(reader: &dyn HubReader, id: &GraphId) -> Result<Graph> {
    let (detail, list) = tokio::try_join!(
        reader.read(ReadMethod::GetGraph, json!({"id":id}), READ_TIMEOUT),
        graph_list(reader)
    )?;
    Ok(Graph::from_split(id, detail, &list)?)
}

/// Verify an editable file using the server-provided full graph and locally
/// supplied device descriptors. No client or mutation interface is available.
pub fn check_round_trip(raw: Value, devices: &mut Map<String, Value>) -> Result<usize> {
    let graph = Graph::try_from(raw)?;
    let ctx = Context {
        scope: graph.id().parse::<GraphId>()?.scope(),
        devices: std::mem::take(devices),
    };
    // 同一批规则共享一次设备清单。即使解析失败也归还清单。
    let result = verify_text(&graph, &ctx);
    *devices = ctx.devices;
    result
}

fn verify_text(graph: &Graph, ctx: &Context) -> Result<usize> {
    let text = text::render(graph.nodes(), ctx)?;
    let parsed = text::parse(&text, ctx, &[])?;
    if graph.revisions()?.hash != mijia_rules::revision::Revisions::of(&parsed.nodes)?.hash {
        return Err(Error::Conflict("rule round trip"));
    }
    Ok(parsed.nodes.len())
}

pub fn valid_file_revision(value: &str) -> bool {
    value.parse::<mijia_rules::ContentRevision>().is_ok()
}

pub async fn list(reader: &dyn HubReader) -> Result<Value> {
    let rows = graph_list(reader).await?;
    let graphs = rows
        .iter()
        .map(|item| {
            let id = item["id"].as_str().expect("validated graph list ID");
            let name = item["userData"]["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            json!({"id": id, "name": name, "enable": item["enable"].as_bool().unwrap_or_default()})
        })
        .collect::<Vec<_>>();
    Ok(json!({"count":graphs.len(),"graphs":graphs}))
}

pub fn strings(value: &Value) -> Result<Vec<String>> {
    if value.is_null() {
        return Ok(vec![]);
    }
    value
        .as_array()
        .ok_or(Error::Invalid("array"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or(Error::Invalid("string item"))
        })
        .collect()
}

fn focus_ids<'a>(nodes: &'a [Value], focus: &[String], depth: u64) -> HashSet<&'a str> {
    let wires = WireIndex::new(nodes);
    let mut neighbors: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in nodes {
        let id = n["id"].as_str().unwrap();
        neighbors.entry(id).or_default();
    }
    for n in nodes {
        let id = n["id"].as_str().unwrap();
        for (_, target) in links(n) {
            if let Some(to) = wires.destination(target)
                && neighbors.contains_key(to)
            {
                neighbors.entry(id).or_default().push(to);
                neighbors.entry(to).or_default().push(id);
            }
        }
    }
    let mut found = HashSet::new();
    let mut queue = VecDeque::new();
    for id in focus {
        if let Some((&id, _)) = neighbors.get_key_value(id.as_str())
            && found.insert(id)
        {
            queue.push_back((id, 0));
        }
    }
    while let Some((id, step)) = queue.pop_front() {
        if step >= depth {
            continue;
        }
        for &other in &neighbors[id] {
            if found.insert(other) {
                queue.push_back((other, step + 1));
            }
        }
    }
    found
}

pub fn pick(value: &Value, fields: &[&str]) -> Map<String, Value> {
    fields
        .iter()
        .filter_map(|&k| value.get(k).map(|v| (k.to_owned(), v.clone())))
        .collect()
}

pub async fn devices(inventory: &Inventory) -> Result<Value> {
    let list = inventory.devices(&[]).await?;
    let rows = list
        .iter()
        .map(|(did, device)| crate::inventory::device_header(did, device))
        .collect::<Vec<_>>();
    Ok(json!({"count":rows.len(),"devices":rows}))
}

fn summarize_property(p: &Value) -> Value {
    let mut item = pick(
        p,
        &[
            "siid",
            "piid",
            "desc",
            "dtype",
            "unit",
            "range",
            "typeError",
            "propertyUrn",
        ],
    );
    let access = [("read", 'r'), ("write", 'w'), ("notify", 'n')]
        .into_iter()
        .filter_map(|(key, letter)| {
            p["access"]
                .as_array()?
                .iter()
                .any(|v| v == key)
                .then_some(letter)
        })
        .collect::<String>();
    item.insert("access".into(), json!(access));
    if let Some(values) = p["list"].as_array().filter(|list| !list.is_empty()) {
        item.insert(
            "values".into(),
            Value::Array(
                values
                    .iter()
                    .take(30)
                    .map(|v| json!({"v":v["value"],"d":v["description"]}))
                    .collect(),
            ),
        );
        if values.len() > 30 {
            item.insert("valuesTruncated".into(), json!(values.len() - 30));
        }
    }
    Value::Object(item)
}

fn summarize_model(device: &Value) -> Map<String, Value> {
    let mut summary = Map::new();
    summary.insert(
        "properties".into(),
        Value::Array(
            device["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .map(summarize_property)
                .collect(),
        ),
    );
    for (field, key, inputs, target) in [
        ("events", "eiid", "arguments", "args"),
        ("actions", "aiid", "in", "in"),
    ] {
        let list = device[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v[key].is_number())
            .map(|v| {
                let mut item = pick(v, &["siid", key, "desc"]);
                // 摘要通常只有参数编号。没有属性定义时保留参数问题，避免被当成可用输入。
                let unresolved: Vec<_> = v[inputs]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p.get("typeError").is_some())
                    .map(summarize_property)
                    .collect();
                if !unresolved.is_empty() {
                    item.insert("unresolvedInputs".into(), Value::Array(unresolved));
                }
                item.insert(
                    target.into(),
                    Value::Array(
                        v[inputs]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|p| p["piid"].clone())
                            .collect(),
                    ),
                );
                Value::Object(item)
            })
            .collect();
        summary.insert(field.into(), Value::Array(list));
    }
    summary
}

const MODEL_FIELDS: [&str; 5] = ["properties", "events", "actions", "triggers", "readable"];

fn filter_services(model: &mut Value, services: &[u64]) {
    if services.is_empty() {
        return;
    }
    for key in MODEL_FIELDS {
        if let Some(values) = model.get_mut(key).and_then(Value::as_array_mut) {
            values.retain(|entry| {
                entry["siid"]
                    .as_u64()
                    .is_some_and(|id| services.contains(&id))
            });
        }
    }
}

pub fn device_detail(devices: Vec<Value>, services: &[u64], full: bool) -> Value {
    describe_devices(devices, &Definitions::new(), services, full)
}

pub fn describe_devices(
    mut devices: Vec<Value>,
    models: &Definitions,
    services: &[u64],
    full: bool,
) -> Value {
    let mut missing = vec![];
    // 按型号筛选一次，摘要模式下不为每个 DID 展开整套规格。
    let mut projections = HashMap::new();
    for (urn, model) in models {
        let mut selected = std::borrow::Cow::Borrowed(model.as_ref());
        if !services.is_empty() {
            filter_services(selected.to_mut(), services);
        }
        let summary = (!full).then(|| summarize_model(&selected));
        let editor = EditorModel::from_model(&selected);
        projections.insert(urn.as_str(), (selected, summary, editor));
    }
    for device in &mut devices {
        if device["found"] == false {
            missing.push(device["did"].clone());
            if full {
                *device = json!({"did":device["did"],"found":false,"name":"","model":"","modelName":"","online":false,"roomName":"","urn":""});
            }
            continue;
        }
        if let Some((model, summary, editor)) =
            device["urn"].as_str().and_then(|u| projections.get(u))
        {
            device["geek"] = editor.for_device(device);
            let fields = summary
                .as_ref()
                .unwrap_or_else(|| model.as_object().expect("normalized model"));
            device.as_object_mut().unwrap().extend(fields.clone());
        } else {
            filter_services(device, services);
            device["geek"] = EditorModel::from_model(device).for_device(device);
            if !full {
                let summary = summarize_model(device);
                let record = device.as_object_mut().unwrap();
                record.retain(|k, _| !MODEL_FIELDS.contains(&k.as_str()));
                record.extend(summary);
            }
        }
        if let Some(record) = device.as_object_mut() {
            record.shift_remove("pushAvailable");
            record.shift_remove("specV2Access");
        }
    }
    let mut result = json!({"count":devices.len(),"notFound":missing});
    result["devices"] = Value::Array(devices);
    result
}

pub(crate) fn device_role(node: &Value) -> Option<&'static str> {
    match node["type"].as_str()? {
        "deviceInput" | "deviceInputSetVar" => Some("trigger"),
        "deviceGet" | "deviceGetSetVar" => Some("read"),
        "deviceOutput" => Some("write"),
        _ => None,
    }
}

pub async fn usage(inventory: &Inventory, ids: &[String], query: &str) -> Result<Value> {
    let query = query.trim().to_lowercase();
    let mut selected = ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if query.is_empty() && selected.is_empty() {
        return Err(Error::Invalid("provide dids or query"));
    }
    let (devices, rows) = tokio::try_join!(inventory.devices(&selected), inventory.scan(false))?;
    if !query.is_empty() {
        for (id, item) in devices.iter() {
            let matched = [
                Some(id.as_str()),
                item["name"].as_str(),
                item["model"].as_str(),
                item["modelName"].as_str(),
                item["roomName"].as_str(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
            .contains(&query);
            if matched && !selected.contains(id) {
                selected.push(id.clone());
            }
        }
    }
    if selected.is_empty() {
        return Err(Error::Unavailable("matching device"));
    }
    let mut report = Map::new();
    for did in selected {
        let device = devices.get(&did);
        let name = device
            .and_then(|v| v["name"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(msg("(设备表中不存在)", "(not in the device inventory)"));
        report.insert(
            did.clone(),
            json!({"did":did,"found":device.is_some(),"name":name,"nodeCount":0,"graphs":[]}),
        );
    }
    let mut missing = vec![];
    let mut orphans = Map::new();
    for row in &rows {
        let Some(nodes) = &row.nodes else {
            missing.push(row.summary["id"].clone());
            continue;
        };
        let name = row.summary["userData"]["name"]
            .as_str()
            .unwrap_or_else(|| row.summary["id"].as_str().unwrap());
        let mut hits: HashMap<&str, Vec<Value>> = HashMap::new();
        for node in nodes.iter() {
            let Some(did) = node["props"]["did"].as_str() else {
                continue;
            };
            let Some(role) = device_role(node) else {
                continue;
            };
            if !devices.contains_key(did) {
                let entry = orphans
                    .entry(did)
                    .or_insert_with(|| json!({"did":did,"graphs":[]}));
                let ids = entry["graphs"].as_array_mut().unwrap();
                if !ids.iter().any(|v| v == name) {
                    ids.push(json!(name));
                }
            }
            if !report.contains_key(did) {
                continue;
            }
            let target = ["siid", "piid", "eiid", "aiid"]
                .iter()
                .filter_map(|key| Some(format!("{key}={}", node["props"][key].as_u64()?)))
                .collect::<Vec<_>>()
                .join(" ");
            hits.entry(did).or_default().push(json!({"nodeId":node["id"],"nodeType":node["type"],"role":role,"target":if target.is_empty(){"-"}else{&target}}));
        }
        for (did, nodes) in hits {
            let record = report.get_mut(did).unwrap();
            record["nodeCount"] = json!(record["nodeCount"].as_u64().unwrap() + nodes.len() as u64);
            record["graphs"].as_array_mut().unwrap().push(json!({"graphId":row.summary["id"],"name":name,"enable":row.summary["enable"].as_bool().unwrap_or_default(),"nodes":nodes}));
        }
    }
    let mut ordered: Vec<_> = report.into_iter().map(|(_, value)| value).collect();
    ordered.sort_by_key(|v| std::cmp::Reverse(v["nodeCount"].as_u64()));
    Ok(
        json!({"devices":ordered,"scannedGraphs":rows.len(),"unreadableGraphs":missing,"orphans":orphans.values().collect::<Vec<_>>()}),
    )
}

pub async fn inspect(graph: Graph, args: Value, ctx: Context) -> Result<Value> {
    crate::compute(move || shape(&graph, &args, &ctx)).await
}

pub async fn layout(graph: Graph, args: Value) -> Result<Value> {
    crate::compute(move || layout_report(&graph, &args)).await
}

fn layout_report(graph: &Graph, args: &Value) -> Result<Value> {
    use mijia_rules::{
        diff::Changes,
        layout::{self, Layout},
        revision::Revisions,
    };
    let mut nodes = graph.nodes().to_vec();
    if let Some(positions) = args.get("positions") {
        layout::positions(&mut nodes, positions)?;
    }
    let (report, placed, preview) =
        if args.get("positions").is_some() || args.get("layout").is_some() {
            let options =
                serde_json::from_value(args.get("layout").cloned().unwrap_or_else(|| json!({})))
                    .map_err(|_| Error::Invalid("layout"))?;
            let Layout {
                nodes,
                placed,
                report,
            } = layout::arrange(&nodes, &options)?;
            (report, placed, nodes)
        } else {
            (layout::report(&nodes), vec![], nodes)
        };
    let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 200) as usize;
    let saved = graph.revisions()?.layout_hash;
    let after = Revisions::of(&preview)?.layout_hash;
    let regions = report
        .regions
        .iter()
        .map(|region| {
            let ids = region["ids"].as_array().expect("layout group IDs");
            json!({"count": ids.len(), "first": ids.first(), "box": region["box"]})
        })
        .collect::<Vec<_>>();
    let mut value = json!({
        "id": graph.id(), "layoutHash": saved, "placed": placed,
        "moved": Changes::between(graph.nodes(), &preview)?.moved,
        "nodeCount": report.node_count, "overlapCount": report.overlaps.len(),
        "overlaps": report.overlaps.iter().take(limit).collect::<Vec<_>>(),
        "possibleOverlapCount": report.possible_overlaps.len(),
        "possibleOverlaps": report.possible_overlaps.iter().take(limit).collect::<Vec<_>>(),
        "edgesThroughCardCount": report.edges_through_cards.len(),
        "edgesThroughCards": report.edges_through_cards.iter().take(limit).collect::<Vec<_>>(),
        "crossings": report.crossings, "backEdges": report.back_edges, "regions": regions,
        "model": report.model, "missingPositions": report.missing_positions
    });
    if saved != after {
        value["previewLayoutHash"] = json!(after);
    }
    Ok(value)
}

fn summary(node: &Value) -> Value {
    let mut item = json!({"id":node["id"],"type":node["type"]});
    let kind = node["type"].as_str().unwrap_or_default();
    let props = &node["props"];
    let params = match kind {
        t if t.starts_with("device") => pick(
            props,
            &[
                "did",
                "siid",
                "piid",
                "eiid",
                "aiid",
                "value",
                "operator",
                "v1",
                "v2",
                "preload",
                "id",
                "scope",
                "ins",
                "arguments",
            ],
        ),
        t if t.starts_with("var") => {
            let mut p = pick(
                props,
                &["id", "scope", "operator", "v1", "preload", "varType"],
            );
            if matches!(t, "varSetNumber" | "varSetString") {
                p.extend(pick(props, &["elements"]));
            }
            p
        }
        "delay" | "loop" | "statusLast" => {
            let mut p = pick(props, &["timeout", "interval"]);
            p.extend(pick(&node["cfg"], &["unit", "value"]));
            p
        }
        _ if props.to_string().encode_utf16().count() > 300 => {
            [("omitted".into(), Value::Bool(true))]
                .into_iter()
                .collect()
        }
        _ => props.as_object().cloned().unwrap_or_default(),
    };
    if !params.is_empty() {
        item["params"] = Value::Object(params);
    }
    let mut ports = node["outputs"].as_object().cloned().unwrap_or_default();
    ports.retain(|_, v| v.as_array().is_some_and(|a| !a.is_empty()));
    if !ports.is_empty() {
        item["out"] = Value::Object(ports);
    }
    item
}

pub fn shape(graph: &Graph, args: &Value, ctx: &Context) -> Result<Value> {
    let revisions = graph.revisions()?;
    let nodes = graph.nodes();
    let mut out = json!({"id":graph.id(),"name":graph.name(),"enable":graph.enabled(),"hash":revisions.hash,"layoutHash":revisions.layout_hash,"nodeCount":nodes.len()});
    // ifNoneMatch is a node-content hash only. Return fresh layout and
    // metadata even when we can omit the much larger graph body.
    if args["ifNoneMatch"] == out["hash"] {
        // Legacy callers without an explicit projection require the exact
        // compact envelope, even for an empty rule.
        if args.get("detail").is_none() && args.get("format").is_none() {
            return Ok(json!({"id":graph.id(),"unchanged":true,"hash":revisions.hash}));
        }
        out["unchanged"] = json!(true);
        return Ok(out);
    }
    let focus = strings(&args["focus"])?;
    let ids = strings(&args["node_ids"])?;
    let text_output = !focus.is_empty() || args["format"] == "text";
    let wanted = if text_output { &focus } else { &ids };
    if !wanted.is_empty() {
        let known: HashSet<_> = nodes.iter().filter_map(|n| n["id"].as_str()).collect();
        let missing = wanted
            .iter()
            .filter(|id| !known.contains(id.as_str()))
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            out["missingIds"] = json!(missing);
        }
    }
    if text_output {
        let depth = match args.get("depth") {
            Some(value) => value
                .as_u64()
                .filter(|n| *n <= 5)
                .ok_or(Error::Invalid("depth"))?,
            None => 1,
        };
        let text = if focus.is_empty() {
            text::render(nodes, ctx)?
        } else {
            let selected = focus_ids(nodes, &focus, depth);
            text::matching_blocks(nodes, ctx, |node| {
                selected.contains(node["id"].as_str().unwrap())
            })?
            .join("\n")
        };
        out["text"] = json!(text);
    } else if !ids.is_empty() {
        out["nodes"] = Value::Array(
            nodes
                .iter()
                .filter(|node| ids.iter().any(|id| &node["id"] == id))
                .cloned()
                .collect(),
        );
    } else if args["detail"] == "full" {
        return Ok(json!({"hash":revisions.hash,"layoutHash":revisions.layout_hash,"graph":graph}));
    } else {
        let mut cards = vec![];
        let mut note_ids = vec![];
        let mut lines = vec![];
        for node in nodes {
            if node["type"] == "nop" {
                note_ids.push(&node["id"]);
                let content = notes::plain(&node["cfg"]["contents"]);
                if !content.trim().is_empty() {
                    lines.push(content.trim().to_owned());
                }
            } else {
                cards.push(summary(node));
            }
        }
        out["nodes"] = Value::Array(cards);
        if !note_ids.is_empty() {
            out["noteIds"] = json!(note_ids);
        }
        if !lines.is_empty() {
            let text = lines.join("\n");
            let mut units = 0;
            let mut note = String::new();
            for ch in text.chars() {
                units += ch.len_utf16();
                if units > 1500 {
                    note.push_str("…(truncated)");
                    break;
                }
                note.push(ch);
            }
            out["note"] = json!(note);
        }
    }
    Ok(out)
}

pub async fn variable_list(reader: &dyn HubReader, scope: &str) -> Result<Vec<Value>> {
    let data = reader
        .read(ReadMethod::GetVarList, json!({"scope":scope}), READ_TIMEOUT)
        .await?;
    let mut entries = match data {
        Value::Object(fields) => fields
            .into_iter()
            .map(|(id, mut entry)| {
                if !entry.is_object() || entry.get("id").is_some_and(|v| v != &id) {
                    return Err(Error::Protocol("variable record"));
                }
                entry["id"] = json!(id);
                Ok(entry)
            })
            .collect::<Result<Vec<_>>>()?,
        Value::Array(list) => list,
        _ => return Err(Error::Protocol("variable list")),
    };
    let mut seen = HashSet::new();
    for item in &mut entries {
        if !item.is_object() {
            return Err(Error::Protocol("variable record"));
        }
        let key = item["id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Protocol("variable ID"))?
            .to_owned();
        if !seen.insert(key) {
            return Err(Error::Protocol("duplicate variable ID"));
        }
        if item.get("scope").is_some_and(|v| v != scope) {
            return Err(Error::Protocol("variable scope"));
        }
        if !matches!(item["type"].as_str(), Some("number" | "string")) {
            return Err(Error::Protocol("variable type"));
        }
        item["scope"] = json!(scope);
    }
    Ok(entries)
}

pub async fn diagnostic(
    reader: &dyn HubReader,
    method: &str,
    params: Value,
    timeout_ms: u64,
) -> Result<Value> {
    if !(1..=120000).contains(&timeout_ms) || !params.is_object() {
        return Err(Error::Invalid("diagnostic parameters"));
    }
    let read: ReadMethod = serde_json::from_value(json!(method))
        .map_err(|_| Error::Invalid("unsupported diagnostic read"))?;
    let result = reader
        .read(read, params.clone(), Duration::from_millis(timeout_ms))
        .await?;
    Ok(json!({"method":method,"params":params,"result":result}))
}

pub(crate) struct LogEntry<'a> {
    pub at: u64,
    pub kind: &'a str,
    pub rule: &'a str,
    pub source: &'a str,
    pub payload: &'a str,
}

pub(crate) fn log_entry(line: &str) -> Result<Option<LogEntry<'_>>> {
    let mut fields = line.splitn(6, '|');
    let (_, time, kind) = (fields.next(), fields.next(), fields.next());
    let Some(kind) = kind else {
        return Err(Error::Protocol("incomplete log"));
    };
    if !matches!(kind, "i" | "l") {
        return Ok(None);
    }
    let at = time
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or(Error::Protocol("invalid log timestamp"))?;
    let rule = fields
        .next()
        .filter(|id| !id.is_empty())
        .ok_or(Error::Protocol("missing log graph"))?;
    let source = fields
        .next()
        .filter(|id| !id.is_empty())
        .ok_or(Error::Protocol("missing log source"))?;
    let tail = fields.next().ok_or(Error::Protocol("incomplete log"))?;
    let payload = if kind == "l" {
        tail.split('|').next().unwrap_or_default()
    } else {
        tail
    };
    Ok(Some(LogEntry {
        at,
        kind,
        rule,
        source,
        payload,
    }))
}

pub fn logs(raw: &str, query: &Value, now: u64) -> Result<Value> {
    let minutes = query
        .get("minutes")
        .map_or(Some(60.), Value::as_f64)
        .filter(|n| *n > 0. && *n <= 10080.)
        .ok_or(Error::Invalid("minutes"))?;
    let limit = query
        .get("limit")
        .map_or(Some(200), Value::as_u64)
        .filter(|n| *n > 0 && *n <= 2000)
        .ok_or(Error::Invalid("limit"))? as usize;
    let since = now as f64 - minutes * 60000.;
    let graph = query["graph"].as_str().filter(|s| !s.is_empty());
    let ids = strings(&query["nodes"])?;
    let summary = query["summary"] == true;
    let mut lines = std::collections::BTreeMap::new();
    let mut counts = Map::new();
    let mut activity = Map::new();
    fn endpoint(name: &str) -> &str {
        name.rsplit_once('.').map_or(name, |(node, _)| node)
    }
    let mut total = 0u64;
    for (seq, line) in raw.lines().enumerate() {
        let Ok(Some(LogEntry {
            at,
            kind,
            rule,
            source,
            payload: tail,
        })) = log_entry(line)
        else {
            continue;
        };
        if at > now || (at as f64) < since || graph.is_some_and(|g| g != rule) {
            continue;
        }
        let target = tail;
        let selected = |id: &str| ids.is_empty() || ids.iter().any(|item| item == id);
        let hit = if kind == "l" {
            selected(endpoint(source)) || selected(endpoint(target))
        } else {
            selected(source)
        };
        if !hit {
            continue;
        }
        if summary && kind == "i" && tail != "success" {
            let count = counts.entry(format!("{rule}/{source}")).or_insert(json!(0));
            *count = json!(count.as_u64().unwrap() + 1);
            total += 1;
        }
        if summary {
            let mut record = |node: &str, key: &str| {
                if !node.is_empty() && selected(node) {
                    let row = activity.entry(format!("{rule}/{node}")).or_insert_with(
                        || json!({"incoming":0,"outgoing":0,"values":0,"success":0,"failure":0}),
                    );
                    row[key] = json!(row[key].as_u64().unwrap() + 1);
                }
            };
            if kind == "l" {
                record(endpoint(source), "outgoing");
                record(endpoint(target), "incoming");
            } else {
                // Only exact markers count. A value may itself contain a pipe.
                let key = match tail {
                    "success" => "success",
                    "error" | "failed" | "fail" | "failure" => "failure",
                    _ => "values",
                };
                record(source, key);
            }
            continue;
        }
        let Some(timestamp) = i64::try_from(at)
            .ok()
            .and_then(|t| Timestamp::from_millisecond(t).ok())
        else {
            continue;
        };
        total += 1;
        lines.insert((at, seq), (timestamp, rule, source, kind, tail));
        if lines.len() > limit {
            lines.pop_first();
        }
    }
    if summary {
        return Ok(json!({"total":total,"counts":counts,"activity":activity}));
    }
    let display = lines
        .into_values()
        .map(|(timestamp, rule, source, kind, tail)| {
            let date = Offset::constant(8).to_datetime(timestamp);
            let label = if graph.is_some() {
                String::new()
            } else {
                format!("{rule} ")
            };
            let separator = if kind == "l" { " -> " } else { " = " };
            format!(
                "{}.{:03} {label}{source}{separator}{tail}",
                date.strftime("%Y-%m-%d %H:%M:%S"),
                date.millisecond()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(json!({"total":total,"lines":display}))
}

pub async fn search(inventory: &Inventory, query: &Value) -> Result<Value> {
    if !["variable", "device", "nodeType", "contains"]
        .iter()
        .any(|key| query[key].as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(Error::Invalid("missing search criteria"));
    }
    let tokens = query["device"]
        .as_str()
        .map(|d| vec![d.to_owned()])
        .unwrap_or_default();
    let graphs = strings(&query["graphs"])?;
    let filter = query.get("graphs").map(|_| graphs.as_slice());
    let mut hits = vec![];
    let mut unreadable = vec![];
    let property = query["property"].as_str().map(|v| {
        let (siid, piid) = v.split_once('/')?;
        if ![siid, piid]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        Some((siid.parse::<u64>().ok()?, piid.parse::<u64>().ok()?))
    });
    if property == Some(None) {
        return Err(Error::Invalid("property must be siid/piid"));
    }
    let (devices, rows) = tokio::try_join!(
        inventory.devices(&tokens),
        inventory.scan_only(false, filter)
    )?;
    let scanned = rows.len();
    let mut ctx = Context {
        scope: "global".parse()?,
        devices: devices.as_ref().clone(),
    };
    let did = tokens
        .first()
        .map(|name| ctx.resolve(name))
        .transpose()
        .map_err(Error::Invalid)?;
    for row in rows {
        let id = row.summary["id"]
            .as_str()
            .ok_or(Error::Protocol("missing rule ID"))?;
        let Some(nodes) = row.nodes else {
            unreadable.push(id.to_owned());
            continue;
        };
        ctx.scope = id.parse::<GraphId>()?.scope();
        let mut lines = text::matching_blocks(&nodes, &ctx, |node| {
            if let Some(var) = query["variable"].as_str() {
                let token = var.strip_prefix('$').unwrap_or(var);
                let (scope, key) = match token.split_once('.') {
                    Some(("R", key)) => (Some(ctx.scope.as_str()), key),
                    Some((scope, key)) => (Some(scope), key),
                    None => (var.starts_with('$').then_some("global"), token),
                };
                if !mentions_variable(&node["props"], scope, Some(key)) {
                    return false;
                }
            }
            if did.as_ref().is_some_and(|id| &node["props"]["did"] != id)
                || query["nodeType"]
                    .as_str()
                    .is_some_and(|t| node["type"] != t)
            {
                return false;
            }
            property
                .flatten()
                .is_none_or(|(s, p)| node["props"]["siid"] == s && node["props"]["piid"] == p)
        })?;
        if let Some(text) = query["contains"].as_str() {
            lines.retain(|block| block.contains(text));
        }
        if !lines.is_empty() {
            hits.push(json!({"graphId":id,"name":row.summary["userData"]["name"].as_str().unwrap_or(id),"enable":row.summary["enable"].as_bool().unwrap_or_default(),"lines":lines.join("\n")}));
        }
    }
    let mut output = json!({"scanned":scanned,"hits":hits});
    if !unreadable.is_empty() {
        output["unreadableGraphs"] = json!(unreadable);
    }
    Ok(output)
}
