use mijia_rules::language::msg;
use mijia_rules::localized_format;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use futures_util::{StreamExt, stream};
use mijia_rules::{
    GraphId,
    validation::{Definitions, hub_flag, supported_format},
};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, OnceCell};

use crate::{
    Error, Result,
    ports::{Clock, HubReader, Lease, Models, ReadMethod},
};

pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
const DEVICE_TTL: u64 = 30_000;
const GRAPH_TTL: u64 = 300_000;
pub const SCAN_LIMIT: usize = 12;
const MODEL_LIMIT: usize = 512;
/// Keep the source beside the editor projection. One fetch and one eviction
/// per versioned URN, even when evidence and ordinary reads overlap.
#[derive(Clone)]
struct Model {
    source: Arc<Value>,
    editor: Arc<Value>,
}
type ModelSlot = Arc<OnceCell<Model>>;

#[derive(Default)]
struct Devices {
    loaded: Option<(u64, Arc<Map<String, Value>>)>,
    forced: Option<u64>,
}

struct CachedGraph {
    version: u64,
    read_at: u64,
    nodes: Arc<Vec<Value>>,
}

#[derive(Default)]
struct GraphCache {
    revision: u64,
    entries: HashMap<String, CachedGraph>,
}

pub struct ScannedGraph {
    pub summary: Value,
    pub nodes: Option<Arc<Vec<Value>>>,
}

/// Each instance holds exactly one connection lease. A new generation gets
/// fresh caches. Old RPCs can only fill their own generation's cache.
pub struct Inventory {
    connection: Lease,
    clock: Arc<dyn Clock>,
    definitions: Arc<dyn Models>,
    devices: Mutex<Devices>,
    models: Mutex<HashMap<String, ModelSlot>>,
    graphs: Mutex<GraphCache>,
}

pub async fn graph_list(reader: &dyn HubReader) -> Result<Vec<Value>> {
    let response = reader
        .read(ReadMethod::GetGraphList, json!({}), READ_TIMEOUT)
        .await?;
    let Value::Array(rows) = response else {
        return Err(Error::Protocol("missing graph list"));
    };
    let mut seen = HashSet::new();
    for item in &rows {
        let id = item["id"]
            .as_str()
            .ok_or(Error::Protocol("missing graph ID"))?
            .parse::<GraphId>()?;
        if !seen.insert(id) {
            return Err(Error::Protocol("duplicate graph ID"));
        }
    }
    Ok(rows)
}

fn usable_nodes(value: &Value, summary: &Value) -> bool {
    let mut seen = HashSet::new();
    let cfg = &value["cfg"];
    // 列表与详情来自两次读取，版本冲突的卡片不能作为删除变量的依据。
    if let (Some(listed), Some(detail)) = (
        summary["userData"].get("lastUpdateTime"),
        cfg["userData"].get("lastUpdateTime"),
    ) && !mijia_rules::same_value(listed, detail)
    {
        return false;
    }
    value
        .get("id")
        .is_none_or(|actual| *actual == summary["id"])
        && cfg.get("id").is_none_or(|actual| *actual == summary["id"])
        && value["nodes"].as_array().is_some_and(|nodes| {
            nodes.iter().all(|n| {
                n["id"]
                    .as_str()
                    .is_some_and(|key| !key.trim().is_empty() && seen.insert(key))
                    && n["type"].as_str().is_some_and(|t| !t.is_empty())
                    && n["props"].is_object()
            })
        })
}

impl Inventory {
    pub fn new(connection: Lease, clock: Arc<dyn Clock>, definitions: Arc<dyn Models>) -> Self {
        Self {
            connection,
            clock,
            definitions,
            devices: Mutex::default(),
            models: Mutex::default(),
            graphs: Mutex::default(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.connection.generation
    }
    pub fn lease(&self) -> &Lease {
        &self.connection
    }

    pub async fn devices(&self, tokens: &[String]) -> Result<Arc<Map<String, Value>>> {
        let mut cache = self.devices.lock().await;
        let now = self.clock.millis();
        let fresh = |at| now.checked_sub(at).is_some_and(|age| age < DEVICE_TTL);
        if !cache.loaded.as_ref().is_some_and(|(at, _)| fresh(*at)) {
            // 刚向中枢读取的设备表无需因为同一个请求未命中而再读取一次。
            let updated = self.fetch_devices().await?;
            cache.loaded = Some((now, updated.clone()));
            cache.forced = None;
            return Ok(updated);
        }
        let current = cache.loaded.as_ref().expect("cache filled").1.clone();
        if tokens.is_empty() || cache.forced.is_some_and(fresh) {
            return Ok(current);
        }
        let names: HashSet<_> = current
            .values()
            .filter_map(|d| d["name"].as_str().map(str::trim))
            .collect();
        if tokens
            .iter()
            .all(|token| current.contains_key(token) || names.contains(token.trim()))
        {
            return Ok(current);
        }
        let updated = self.fetch_devices().await?;
        cache.forced = Some(now);
        cache.loaded = Some((now, updated.clone()));
        Ok(updated)
    }

    pub async fn refresh_devices(&self) -> Result<Arc<Map<String, Value>>> {
        let mut cache = self.devices.lock().await;
        let current = self.fetch_devices().await?;
        let now = self.clock.millis();
        cache.loaded = Some((now, current.clone()));
        cache.forced = Some(now);
        Ok(current)
    }

    async fn fetch_devices(&self) -> Result<Arc<Map<String, Value>>> {
        let mut response = self
            .connection
            .hub
            .read(ReadMethod::GetDevList, json!({}), READ_TIMEOUT)
            .await?;
        let Value::Object(items) = response
            .get_mut("devList")
            .ok_or(Error::Protocol("device list"))?
            .take()
        else {
            return Err(Error::Protocol("device list"));
        };
        if items
            .iter()
            .any(|(id, device)| id.trim().is_empty() || !device.is_object())
        {
            return Err(Error::Protocol("invalid device"));
        }
        Ok(Arc::new(items))
    }

    pub(crate) async fn cached_definition(&self, urn: &str) -> Option<Arc<Value>> {
        self.models
            .lock()
            .await
            .get(urn)?
            .get()
            .map(|model| model.editor.clone())
    }

    pub async fn definition(&self, urn: &str) -> Result<Arc<Value>> {
        Ok(self.model(urn).await?.editor)
    }

    async fn model(&self, urn: &str) -> Result<Model> {
        let slot = {
            let mut cache = self.models.lock().await;
            if cache.len() >= MODEL_LIMIT && !cache.contains_key(urn) {
                let victim = cache
                    .iter()
                    .find(|(_, slot)| slot.initialized() || Arc::strong_count(slot) == 1)
                    .map(|(key, _)| key.clone());
                let Some(victim) = victim else {
                    return Err(Error::Busy("model cache"));
                };
                cache.remove(&victim);
            }
            cache.entry(urn.to_owned()).or_default().clone()
        };
        // OnceCell coalesces requests and leaves failed lookups retryable.
        slot.get_or_try_init(|| async {
            let source = self.definitions.definition(urn.to_owned()).await?;
            let editor = Arc::new(Value::Object(normalize(&source)?));
            Ok(Model { source, editor })
        })
        .await
        .cloned()
    }

    pub async fn detail(&self, ids: &[String]) -> Result<Vec<Value>> {
        let (mut records, models) = self.catalog(ids).await?;
        for record in &mut records {
            if let Some(model) = record["urn"].as_str().and_then(|u| models.get(u)) {
                record
                    .as_object_mut()
                    .unwrap()
                    .extend(model.as_object().expect("normalized model").clone());
            }
        }
        Ok(records)
    }

    /// 读写校验直接使用共享规格，避免为每台同型号设备复制完整的能力数组。
    pub async fn catalog(&self, ids: &[String]) -> Result<(Vec<Value>, Definitions)> {
        self.catalog_with_sources(ids, None).await
    }

    pub(crate) async fn catalog_with_sources(
        &self,
        ids: &[String],
        mut sources: Option<&mut Definitions>,
    ) -> Result<(Vec<Value>, Definitions)> {
        if ids.is_empty() {
            return Ok(Default::default());
        }
        let devices = self.devices(ids).await?;
        let urns: HashSet<String> = ids
            .iter()
            .filter_map(|id| devices.get(id)?.get("urn")?.as_str())
            .filter(|urn| !urn.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let specs: HashMap<_, _> = stream::iter(urns)
            .map(|urn| async move {
                let definition = self.model(&urn).await;
                (urn, definition)
            })
            .buffer_unordered(SCAN_LIMIT)
            .collect()
            .await;
        let records = ids
            .iter()
            .map(|id| {
                let Some(device) = devices.get(id) else {
                    return json!({"did":id,"found":false});
                };
                let mut result = device_header(id, device);
                result["found"] = json!(true);
                for key in ["model", "urn"] {
                    if device[key].is_string() {
                        result[key] = device[key].clone();
                    }
                }
                for key in ["specV2Access", "pushAvailable"] {
                    if let Some(flag) = hub_flag(&device[key]) {
                        result[key] = json!(flag);
                    }
                }
                match device["urn"].as_str().and_then(|urn| specs.get(urn)) {
                    Some(Ok(_)) => {}
                    Some(Err(error)) => result["specError"] = json!(spec_error(error)),
                    None => {
                        result["specError"] = json!(msg(
                            "网关未提供设备规格 URN，无法校验属性",
                            "The hub did not provide a URN. Cannot validate device properties."
                        ))
                    }
                }
                result
            })
            .collect();
        let models = specs
            .into_iter()
            .filter_map(|(urn, model)| {
                let model = model.ok()?;
                if let Some(raw) = sources.as_deref_mut() {
                    raw.insert(urn.clone(), model.source);
                }
                Some((urn, model.editor))
            })
            .collect();
        Ok((records, models))
    }

    pub(crate) async fn invalidate_all_graphs(&self) {
        let mut cache = self.graphs.lock().await;
        cache.revision = cache.revision.wrapping_add(1);
        cache.entries.clear();
    }

    pub async fn invalidate(&self, id: &GraphId) {
        let mut cache = self.graphs.lock().await;
        cache.revision = cache.revision.wrapping_add(1);
        cache.entries.remove(id.as_str());
    }

    async fn scan_item(
        &self,
        summary: &Value,
        fresh: bool,
        revision: u64,
    ) -> Result<Arc<Vec<Value>>> {
        let id = summary["id"].as_str().ok_or(Error::Protocol("graph ID"))?;
        let version = summary["userData"]["lastUpdateTime"].as_u64();
        let now = self.clock.millis();
        {
            let mut cache = self.graphs.lock().await;
            if cache.revision == revision {
                if !fresh
                    && let Some(hit) = cache.entries.get(id)
                    && Some(hit.version) == version
                    && now
                        .checked_sub(hit.read_at)
                        .is_some_and(|age| age < GRAPH_TTL)
                {
                    return Ok(hit.nodes.clone());
                }
                cache.entries.remove(id);
            }
        }
        let mut graph = self
            .connection
            .hub
            .read(ReadMethod::GetGraph, json!({"id":id}), READ_TIMEOUT)
            .await?;
        if !usable_nodes(&graph, summary) {
            return Err(Error::Protocol("incomplete graph"));
        }
        let Value::Array(nodes) = graph["nodes"].take() else {
            unreachable!()
        };
        let nodes = Arc::new(nodes);
        if let Some(version) = version {
            let mut cache = self.graphs.lock().await;
            if cache.revision == revision {
                cache.entries.insert(
                    id.to_owned(),
                    CachedGraph {
                        version,
                        read_at: now,
                        nodes: nodes.clone(),
                    },
                );
            }
        }
        Ok(nodes)
    }

    pub async fn scan(&self, fresh: bool) -> Result<Vec<ScannedGraph>> {
        self.scan_only(fresh, None).await
    }

    pub async fn scan_only(
        &self,
        fresh: bool,
        ids: Option<&[String]>,
    ) -> Result<Vec<ScannedGraph>> {
        let selected = ids.map(|list| list.iter().map(String::as_str).collect::<HashSet<_>>());
        self.scan_filtered(fresh, |row| {
            selected.as_ref().is_none_or(|set| {
                set.contains(row["id"].as_str().expect("validated graph list ID"))
            })
        })
        .await
    }

    pub async fn scan_filtered(
        &self,
        fresh: bool,
        keep: impl Fn(&Value) -> bool,
    ) -> Result<Vec<ScannedGraph>> {
        let revision = self.graphs.lock().await.revision;
        let mut rows = graph_list(self.connection.hub.as_ref()).await?;
        let live: HashSet<_> = rows.iter().filter_map(|s| s["id"].as_str()).collect();
        {
            let mut cache = self.graphs.lock().await;
            if cache.revision == revision {
                cache.entries.retain(|id, _| live.contains(id.as_str()));
            }
        }
        rows.retain(keep);
        Ok(stream::iter(rows)
            .map(|summary| async move {
                let nodes = self.scan_item(&summary, fresh, revision).await.ok();
                ScannedGraph { summary, nodes }
            })
            .buffered(SCAN_LIMIT)
            .collect()
            .await)
    }
}

fn spec_error(error: &Error) -> &'static str {
    match error {
        Error::Invalid(_) => msg(
            "设备规格 URN 无效或不受支持",
            "Invalid or unsupported device URN",
        ),
        Error::Timeout(_) => msg(
            "查询设备规格超时，请稍后重试",
            "Device specification lookup timed out. Try again later.",
        ),
        Error::Protocol("MIOT model mismatch") => msg(
            "返回的规格与设备 URN 不匹配",
            "The returned specification does not match the device URN",
        ),
        Error::Protocol(_) => msg(
            "设备规格不完整或格式错误，无法校验属性",
            "Incomplete or invalid specification. Cannot validate device properties.",
        ),
        Error::Unavailable("MIOT definition not found") => msg(
            "规格库中找不到该设备 URN",
            "Device URN not found in the specification library",
        ),
        _ => msg(
            "暂时无法获取设备规格，请稍后重试",
            "Unable to fetch device specifications. Try again later.",
        ),
    }
}

fn label(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown") && *s != "未知")
}

/// URN 的命名空间与名称仅用于展示分组，不决定属性格式或读写权限。
pub(crate) fn urn_parts<'a>(value: &'a Value, kind: &str) -> Option<(&'a str, &'a str)> {
    let urn = value.as_str()?;
    if urn.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let mut parts = urn.split(':');
    let prefix = parts.next()?;
    let namespace = parts.next()?;
    if prefix != "urn" || namespace.is_empty() || parts.next()? != kind {
        return None;
    }
    let name = parts.next()?;
    (!name.is_empty() && !parts.next()?.is_empty() && !parts.any(str::is_empty))
        .then_some((namespace, name))
}

fn model_label(device: &Value) -> Option<String> {
    if let Some(name) = label(&device["modelName"]) {
        return Some(name.to_owned());
    }
    let category = urn_parts(&device["urn"], "device").map(|(_, name)| name);
    match (category, label(&device["model"])) {
        (Some(kind), Some(model)) => Some(localized_format!(
            "{kind}（型号 {model}）",
            "{kind} (model {model})"
        )),
        (Some(kind), None) => Some(localized_format!(
            "设备类别 {kind}",
            "Device category {kind}"
        )),
        (None, Some(model)) => Some(localized_format!("型号 {model}", "Model {model}")),
        (None, None) => None,
    }
}

/// 列表和详情共用同一份基础信息。缺失的在线状态不能当成离线。
pub(crate) fn device_header(id: &str, device: &Value) -> Value {
    let mut row = json!({"did":id});
    for key in ["name", "roomName"] {
        if device[key].is_string() {
            row[key] = device[key].clone();
        }
    }
    if let Some(online) = hub_flag(&device["online"]) {
        row["online"] = json!(online);
    }
    if let Some(name) = model_label(device) {
        row["modelName"] = json!(name);
    }
    row
}

pub(crate) fn item_label(item: &Value, kind: &str, fallback: &str) -> String {
    label(&item["description"])
        .or_else(|| urn_parts(&item["type"], kind).map(|(_, name)| name))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{fallback} {}", item["iid"]))
}

fn array<'a>(item: &'a Value, key: &str) -> Result<&'a [Value]> {
    match item.get(key) {
        None => Ok(&[]),
        Some(Value::Array(data)) => Ok(data),
        _ => Err(Error::Protocol("malformed model list")),
    }
}

pub(crate) fn device_information(service: &Value) -> bool {
    service["type"]
        .as_str()
        .and_then(|urn| urn.split(':').nth(3))
        == Some("device-information")
}

fn add_names(entry: &mut Value, service: &Value, item: &Value, kind: &str) {
    // A vendor extension may reuse a standard short name. Keep provenance
    // when projecting these controls into the normalized model.
    if let (
        Some(("miot-spec-v2", "light" | "speaker" | "play-control")),
        Some(("miot-spec-v2", _)),
    ) = (
        urn_parts(&service["type"], "service"),
        urn_parts(&item["type"], kind),
    ) {
        entry["standardControl"] = json!(true);
    }
    if let Some((_, short)) = urn_parts(&service["type"], "service") {
        entry["serviceName"] = json!(short);
    }
    if let Some((_, short)) = urn_parts(&item["type"], kind) {
        entry["name"] = json!(short);
    }
}

pub fn normalize(spec: &Value) -> Result<Map<String, Value>> {
    let mut properties = vec![];
    let mut events = vec![];
    let mut actions = vec![];
    let mut readable = vec![];
    let mut triggers = vec![];
    let services = array(spec, "services")?;
    if services.is_empty() {
        return Err(Error::Protocol("empty model"));
    }
    let mut service_ids = HashSet::new();
    for service in services {
        // 原生编辑器不提供设备信息服务。不要假定它总是第一个服务。
        if device_information(service) {
            continue;
        }
        let siid = service["iid"]
            .as_u64()
            .ok_or(Error::Protocol("service ID"))?;
        if !service_ids.insert(siid) {
            return Err(Error::Protocol("duplicate service"));
        }
        let service_name = item_label(service, "service", msg("服务", "Service"));
        let mut by_id = HashMap::new();
        for property in array(service, "properties")? {
            let piid = property["iid"]
                .as_u64()
                .ok_or(Error::Protocol("property ID"))?;
            let access = array(property, "access")?;
            let desc = format!(
                "{service_name}-{}",
                item_label(property, "property", msg("属性", "Property"))
            );
            let format = property["format"].as_str().filter(|s| !s.trim().is_empty());
            let dtype = format.unwrap_or("unknown");
            let mut p = json!({"siid":siid,"piid":piid,"desc":desc,"dtype":dtype});
            add_names(&mut p, service, property, "property");
            // 同一设备的其他属性仍可用。仅保留未识别属性的定义，不生成可执行动作。
            let supported = supported_format(dtype);
            if !supported {
                p["typeError"] = json!(if format.is_none() {
                    msg(
                        "规格未声明有效的属性数据格式",
                        "No valid property data format declared",
                    )
                } else {
                    msg("暂不支持该属性数据格式", "Unsupported property data format")
                });
                if property["type"].is_string() {
                    p["propertyUrn"] = property["type"].clone();
                }
            }
            if let Some(range) = property.get("value-range") {
                let Some([min, max, step]) = range.as_array().map(Vec::as_slice) else {
                    return Err(Error::Protocol("invalid property range"));
                };
                if ![min, max, step]
                    .iter()
                    .all(|v| v.as_f64().is_some_and(f64::is_finite))
                    || min.as_f64() > max.as_f64()
                    || step.as_f64() < Some(0.)
                {
                    return Err(Error::Protocol("invalid property range"));
                }
                p["range"] = json!({"min":min,"max":max,"step":step});
            }
            if let Some(values) = property.get("value-list") {
                let list = values
                    .as_array()
                    .filter(|items| {
                        items.iter().all(|i| {
                            i["description"].is_string()
                                && (i["value"].is_boolean()
                                    || i["value"].is_number()
                                    || i["value"].is_string())
                        })
                    })
                    .ok_or(Error::Protocol("invalid property list"))?;
                p["list"] = json!(list);
            }
            for (permission, target) in [("notify", &mut triggers), ("write", &mut actions)] {
                if supported && access.iter().any(|a| a == permission) {
                    let mut entry = p.clone();
                    entry["type"] = json!("prop");
                    target.push(entry);
                }
            }
            if property["unit"].is_string() {
                p["unit"] = property["unit"].clone();
            }
            if supported && access.iter().any(|a| a == "read") {
                readable.push(p.clone());
            }
            p["access"] = json!(access);
            if by_id.insert(piid, p.clone()).is_some() {
                return Err(Error::Protocol("duplicate property"));
            }
            properties.push(p);
        }
        for (key, id_key, args_key) in [("events", "eiid", "arguments"), ("actions", "aiid", "in")]
        {
            let mut capability_ids = HashSet::new();
            'capability: for item in array(service, key)? {
                let id = item["iid"]
                    .as_u64()
                    .ok_or(Error::Protocol("capability ID"))?;
                if !capability_ids.insert(id) {
                    return Err(Error::Protocol("duplicate capability"));
                }
                let mut args = Vec::new();
                for arg in array(item, args_key)? {
                    let piid = arg.as_u64().ok_or(Error::Protocol("argument property"))?;
                    if let Some(property) = by_id.get(&piid) {
                        args.push(property.clone());
                    } else if key == "actions" {
                        // 输入属性缺失时无法验证参数类型和范围，不能将占位符用于写入。
                        continue 'capability;
                    } else {
                        args.push(json!({"siid":siid,"piid":piid,"desc":localized_format!("{service_name}-属性 {piid}", "{service_name} - Property {piid}"),"dtype":"unknown","access":[],"typeError":msg("同一服务中缺少该事件参数的属性定义", "Missing property definition for this event argument in the same service")}));
                    }
                }
                let name = if key == "events" {
                    item_label(item, "event", msg("事件", "Event"))
                } else {
                    item_label(item, "action", msg("动作", "Action"))
                };
                let mut entry = json!({"siid":siid, (id_key):id,"desc":format!("{service_name}-{name}"),(args_key):args});
                add_names(
                    &mut entry,
                    service,
                    item,
                    if key == "events" { "event" } else { "action" },
                );
                if key == "events" {
                    events.push(entry.clone());
                    if args.is_empty() {
                        entry.as_object_mut().unwrap().shift_remove(args_key);
                    }
                    entry["type"] = json!("event");
                    triggers.push(entry);
                } else {
                    entry["type"] = json!("action");
                    actions.push(entry);
                }
            }
        }
    }
    Ok([
        ("properties", properties),
        ("events", events),
        ("triggers", triggers),
        ("actions", actions),
        ("readable", readable),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), Value::Array(v)))
    .collect())
}
