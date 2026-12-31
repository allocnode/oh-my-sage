//! 网关清单是设备存在性的唯一依据。偏好只补充显示、检索与名称解析。
use crate::{
    Error, Result,
    inventory::{Inventory, device_header},
    query,
};
use mijia_rules::text::{self, Context};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

// 同时支持按大类、中英文子类检索。类别不参与写入权限判断。
const CATEGORIES: &[(&str, &str, &str)] = &[
    ("light", "灯", "照明"),
    ("ceiling-light", "吸顶灯", "照明"),
    ("lamp", "台灯", "照明"),
    ("light-strip", "灯带", "照明"),
    ("downlight", "筒灯", "照明"),
    ("ambient-light", "氛围灯", "照明"),
    ("switch", "开关", "开关"),
    ("wireless-switch", "无线开关", "开关"),
    ("wall-switch", "墙壁开关", "开关"),
    ("outlet", "插座", "开关"),
    ("power-strip", "插排", "开关"),
    ("remote-control", "遥控器", "开关"),
    ("temperature-humidity-sensor", "温湿度传感器", "环境"),
    ("temperature-sensor", "温度传感器", "环境"),
    ("humidity-sensor", "湿度传感器", "环境"),
    ("illumination-sensor", "光照传感器", "环境"),
    ("air-monitor", "空气质量监测器", "环境"),
    ("occupancy-sensor", "人体存在传感器", "环境"),
    ("motion-sensor", "人体移动传感器", "环境"),
    ("magnet-sensor", "门窗传感器", "安防"),
    ("lock", "门锁", "安防"),
    ("water-leak-sensor", "水浸传感器", "安防"),
    ("smoke-sensor", "烟雾报警器", "安防"),
    ("camera", "摄像头", "安防"),
    ("video-doorbell", "可视门铃", "安防"),
    ("air-conditioner", "空调", "空气调节"),
    ("air-condition-outlet", "空调伴侣", "空气调节"),
    ("fan", "风扇", "空气调节"),
    ("heater", "取暖器", "空气调节"),
    ("bath-heater", "浴霸", "空气调节"),
    ("humidifier", "加湿器", "空气调节"),
    ("dehumidifier", "除湿机", "空气调节"),
    ("air-purifier", "空气净化器", "空气调节"),
    ("vacuum", "扫地机器人", "清洁"),
    ("floor-scrubber", "洗地机", "清洁"),
    ("speaker", "音箱", "影音"),
    ("television", "电视", "影音"),
    ("projector", "投影仪", "影音"),
    ("curtain", "窗帘", "遮阳"),
    ("roller-shade", "卷帘", "遮阳"),
    ("gateway", "网关", "基础设施"),
    ("router", "路由器", "基础设施"),
    ("printer", "打印机", "其他"),
    ("pet-drinking-fountain", "宠物饮水机", "其他"),
    ("scale", "体重秤", "其他"),
];

fn canonical(key: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let key = key.trim().to_ascii_lowercase().replace('_', "-");
    let key = match key.as_str() {
        "plug" | "socket" => "outlet",
        "air-condition" => "air-conditioner",
        "tv" => "television",
        "door-lock" => "lock",
        "vacuum-cleaner" => "vacuum",
        "lights" | "灯具" => "light",
        _ => key.as_str(),
    };
    CATEGORIES
        .iter()
        .copied()
        .find(|(k, zh, _)| *k == key || *zh == key)
}

/// The fourth field identifies the device family. Product and firmware
/// revisions may change the remaining fields without changing this family.
pub fn device_kind(urn: &str) -> Option<&str> {
    urn.strip_prefix("urn:miot-spec-v2:device:")?
        .split(':')
        .next()
        .filter(|s| !s.is_empty())
}

fn kind(device: &Value) -> Option<&str> {
    device_kind(device["urn"].as_str()?)
}

fn infer(device: &Value) -> Option<&'static str> {
    let has = |key: &str| {
        device["properties"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p.get("typeError").is_none() && text::capability_matches(p, key))
    };
    if has("brightness") && (has("color-temperature") || has("rgb")) {
        Some("light")
    } else if has("temperature")
        && has("relative-humidity")
        && !has("on")
        && !has("target-temperature")
    {
        Some("temperature-humidity-sensor")
    } else {
        None
    }
}

fn classify<'a>(
    raw: &'a Value,
    detail: Option<&'a Value>,
    prefs: &'a Value,
) -> (&'a str, &'a str, &'a str, &'static str) {
    let label = |key: &'a str, source| {
        let (code, zh, group) = canonical(key).unwrap_or((key, key, "其他"));
        (code, zh, group, source)
    };
    if let Some(c) = prefs["category"].as_str() {
        return label(c, "user");
    }
    // 只在官方大类明确时根据型号描述细分，不能从用户起的设备名称推导控制能力。
    let model_name = raw["modelName"].as_str().unwrap_or_default();
    let variants: &[(&str, &str)] = match kind(raw) {
        Some("light") => &[
            ("吸顶灯", "ceiling-light"),
            ("灯带", "light-strip"),
            ("筒灯", "downlight"),
            ("台灯", "lamp"),
            ("氛围灯", "ambient-light"),
        ],
        Some("switch") => &[("无线开关", "wireless-switch"), ("墙壁开关", "wall-switch")],
        Some("outlet") => &[("插排", "power-strip"), ("插线板", "power-strip")],
        _ => &[],
    };
    if let Some((_, subtype)) = variants.iter().find(|(word, _)| model_name.contains(word)) {
        return label(subtype, "model");
    }
    if let Some(c) = kind(raw).filter(|c| canonical(c).is_some()) {
        return label(c, "urn");
    }
    let model = raw["model"].as_str().unwrap_or_default();
    if let Some(key) = model.split('.').nth(1).filter(|k| canonical(k).is_some()) {
        return label(key, "model");
    }
    if let Some(c) = detail.and_then(infer) {
        return label(c, "capabilities");
    }
    if let Some(c) = kind(raw) {
        return label(c, "urn");
    }
    ("other", "其他", "其他", "unclassified")
}

fn device_prefs<'a>(prefs: &'a Value, did: &str) -> &'a Value {
    &prefs["devices"][did]
}

pub fn attach_aliases(map: &mut Map<String, Value>, prefs: &Value) {
    for (did, d) in map {
        // 仅采用私有配置的别名，不信任网关清单中可能出现的同名扩展字段。
        if let Some(obj) = d.as_object_mut() {
            obj.shift_remove("aliases");
        }
        if let Some(a) = device_prefs(prefs, did).get("aliases") {
            d["aliases"] = a.clone();
        }
    }
}

pub fn resolve(ctx: &Context, prefs: &Value, token: &str) -> Result<String> {
    let decoded = token
        .starts_with('"')
        .then(|| serde_json::from_str::<String>(token))
        .transpose()
        .map_err(|_| Error::Invalid("invalid device name"))?;
    let plain = decoded.as_deref().unwrap_or(token).trim();
    if !ctx.devices.contains_key(plain) {
        let last = plain.split_once('/').map_or(plain, |(_, s)| s.trim());
        if prefs["devices"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(id, d)| {
                !ctx.devices.contains_key(id)
                    && d["aliases"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|a| a == last))
            })
        {
            return Err(Error::Conflict(
                "别名绑定的设备已不在网关清单中，请先核对原设备 ID",
            ));
        }
    }
    ctx.resolve_name(token, true).map_err(|e| {
        if !e.contains("ambiguous") {
            return Error::Invalid(e);
        }
        let last = plain.split_once('/').map_or(plain, |(_, s)| s.trim());
        let mut candidates = ctx
            .devices
            .iter()
            .filter(|(_, d)| {
                let room = d["roomName"].as_str().unwrap_or("").trim();
                let matches = |n: &str| {
                    n.trim() == plain
                        || (n.trim() == last
                            && plain.split_once('/').is_some_and(|(r, _)| r.trim() == room))
                };
                d["name"].as_str().is_some_and(matches)
                    || d["aliases"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(matches)
            })
            .map(|(id, d)| {
                format!(
                    "{}/{} ({id})",
                    room(d),
                    d["name"].as_str().unwrap_or("未命名")
                )
            })
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.truncate(10);
        Error::Validation(format!(
            "设备名称不唯一，请用 房间/名称 或设备 ID 指定：{}",
            candidates.join("、")
        ))
    })
}

pub async fn resolve_many(
    inventory: &Inventory,
    prefs: &Value,
    tokens: &[String],
) -> Result<Vec<String>> {
    if tokens.is_empty() {
        return Ok(vec![]);
    }
    let devices = inventory.devices(tokens).await?;
    if tokens.iter().all(|id| devices.contains_key(id)) {
        return Ok(tokens.to_vec());
    }
    let mut ctx = Context {
        scope: "global".parse()?,
        devices: devices.as_ref().clone(),
    };
    attach_aliases(&mut ctx.devices, prefs);
    tokens.iter().map(|s| resolve(&ctx, prefs, s)).collect()
}

fn room(item: &Value) -> &str {
    item["roomName"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("未分组")
}

fn tags(detail: &Value) -> Vec<String> {
    let mut labels = BTreeSet::new();
    for field in ["properties", "actions", "events"] {
        for p in detail[field].as_array().into_iter().flatten() {
            if p.get("typeError").is_some() || (field == "actions" && !p["aiid"].is_number()) {
                continue;
            }
            let aliases = text::capability_aliases(p);
            if let Some(name) = aliases
                .first()
                .map(String::as_str)
                .or_else(|| p["name"].as_str())
                .or_else(|| p["desc"].as_str())
            {
                labels.insert(name.to_owned());
            }
        }
    }
    labels.into_iter().collect()
}

pub fn annotate(raw: &Value, device: &mut Value, prefs: &Value) {
    if device["found"] == false {
        return;
    }
    let pref = device_prefs(prefs, device["did"].as_str().unwrap_or_default());
    let (code, zh, group, source) = classify(raw, Some(device), pref);
    let fields =
        json!({"category":code,"categoryName":zh,"categoryGroup":group,"categorySource":source});
    device
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    for field in ["aliases", "favorite"] {
        if let Some(value) = pref.get(field) {
            device[field] = value.clone()
        }
    }
    if device["properties"].is_array() {
        device["capabilities"] = json!(tags(device));
    }
}

pub(crate) fn valid_capability(filter: &str) -> bool {
    !filter.trim().is_empty()
        && filter.split_once(':').is_none_or(|(mode, token)| {
            matches!(mode, "read" | "write" | "notify" | "event" | "action")
                && !token.trim().is_empty()
        })
}

pub(crate) fn capability(detail: &Value, filter: &str) -> bool {
    let (mode, word) = filter.split_once(':').unwrap_or(("", filter));
    let has = |field: &str| {
        detail[field].as_array().into_iter().flatten().any(|p| {
            if field == "actions" && !p["aiid"].is_number() {
                return false;
            }
            p.get("typeError").is_none()
                && text::capability_matches(p, word.trim())
                && (mode.is_empty()
                    || field != "properties"
                    || p["access"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|s| s == mode)))
        })
    };
    match mode {
        "" => has("properties") || has("actions") || has("events"),
        "read" | "write" | "notify" => has("properties"),
        "action" => has("actions"),
        "event" => has("events"),
        _ => false,
    }
}

pub(crate) fn basic_filter(raw: &Value, id: &str, pref: &Value, f: &Value) -> bool {
    if f.get("online")
        .is_some_and(|online| raw["online"] != *online)
    {
        return false;
    }
    if f["room"].as_str().is_some_and(|r| room(raw) != r.trim()) {
        return false;
    }
    let Some(q) = f["query"].as_str() else {
        return true;
    };
    let q = q.trim().to_lowercase();
    [
        Some(id),
        raw["name"].as_str(),
        raw["roomName"].as_str(),
        raw["model"].as_str(),
        raw["modelName"].as_str(),
    ]
    .into_iter()
    .flatten()
    .chain(
        pref["aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
    .any(|v| v.to_lowercase().contains(&q))
}

pub(crate) fn category_matches(field: &Value, key: &str) -> bool {
    let key = key.trim();
    let normalized = canonical(key).map_or(key, |(code, _, _)| code);
    let label = field["categoryName"].as_str().unwrap_or("");
    field["category"] == normalized
        || label == key
        || field["categoryGroup"] == key
        || (normalized == "light" && field["categoryGroup"] == "照明")
        || (normalized == "switch"
            && matches!(
                field["category"].as_str(),
                Some("wall-switch" | "wireless-switch")
            ))
        || (key == "传感器" && label.ends_with("传感器"))
}

pub async fn list(inventory: &Inventory, prefs: &Value, args: &Value) -> Result<Value> {
    let devices = inventory.devices(&[]).await?;
    let mut filters = vec![args];
    let mut members = None;
    let mut missing = vec![];
    let mut favorite = false;
    if let Some(name) = args["group"].as_str() {
        let group = &prefs["groups"][name];
        if name == "收藏" || name.eq_ignore_ascii_case("favorites") {
            favorite = true;
            for (did, p) in prefs["devices"].as_object().into_iter().flatten() {
                if p["favorite"] == true && !devices.contains_key(did) {
                    missing.push(did.clone())
                }
            }
        } else if let Some(filter) = group.get("filter") {
            filters.push(filter)
        } else if let Some(ids) = group.get("dids") {
            let selected: HashSet<String> = query::strings(ids)?.into_iter().collect();
            missing.extend(
                selected
                    .iter()
                    .filter(|id| !devices.contains_key(*id))
                    .cloned(),
            );
            members = Some(selected);
        } else {
            return Err(Error::Invalid("设备组不存在"));
        }
    }
    let capabilities: Vec<_> = filters
        .iter()
        .filter_map(|f| f["capability"].as_str())
        .collect();
    if capabilities.iter().any(|s| !valid_capability(s)) {
        return Err(Error::Invalid(
            "capability 支持 read/write/notify/event/action 前缀",
        ));
    }
    let categories: Vec<_> = filters
        .iter()
        .filter_map(|f| f["category"].as_str())
        .collect();
    let include = args["includeCapabilities"] == true;
    let mut rows = vec![];
    let mut lookup = vec![];
    for (did, raw) in devices.iter() {
        let p = device_prefs(prefs, did);
        if (favorite && p["favorite"] != true)
            || members.as_ref().is_some_and(|m| !m.contains(did))
            || !filters.iter().all(|f| basic_filter(raw, did, p, f))
        {
            continue;
        }
        let mut row = device_header(did, raw);
        if let Some(model) = raw["model"].as_str() {
            row["model"] = json!(model);
        }
        annotate(raw, &mut row, prefs);
        let fallback = matches!(row["categorySource"].as_str(), Some("unclassified"))
            || (row["categorySource"] == "urn"
                && row["category"].as_str().and_then(canonical).is_none());
        if !fallback && !categories.iter().all(|c| category_matches(&row, c)) {
            continue;
        }
        if include || !capabilities.is_empty() || (fallback && !categories.is_empty()) {
            lookup.push(did.clone());
        }
        rows.push(row);
    }
    let mut unresolved = vec![];
    if !lookup.is_empty() {
        let details: BTreeMap<_, _> = lookup
            .iter()
            .zip(inventory.detail(&lookup).await?)
            .collect();
        rows.retain_mut(|row| {
            let did = row["did"].as_str().unwrap().to_owned();
            if let Some(d) = details.get(&did) {
                if let Some(reason) = d.get("specError") {
                    unresolved.push(json!({"did":did,"reason":reason}));
                    row["specError"] = reason.clone();
                } else if d["found"] == false {
                    unresolved.push(json!({"did":did,"reason":"设备已不在网关清单中"}));
                    return false;
                } else {
                    let (code, zh, group, source) =
                        classify(&devices[&did], Some(d), device_prefs(prefs, &did));
                    row["category"] = json!(code);
                    row["categoryName"] = json!(zh);
                    row["categoryGroup"] = json!(group);
                    row["categorySource"] = json!(source);
                    if include {
                        row["capabilities"] = json!(tags(d));
                    }
                }
                if !capabilities.iter().all(|c| capability(d, c)) {
                    return false;
                }
            }
            categories.iter().all(|c| category_matches(row, c))
        })
    }
    let mut output = json!({"count":rows.len(),"devices":rows});
    if !missing.is_empty() {
        missing.sort();
        output["missingDids"] = json!(missing)
    }
    if !unresolved.is_empty() {
        output["unresolved"] = json!(unresolved)
    }
    Ok(output)
}

pub fn rooms(devices: &Map<String, Value>) -> Value {
    let mut rooms = BTreeMap::new();
    for d in devices.values() {
        let counts = rooms.entry(room(d)).or_insert([0usize; 3]);
        counts[match d["online"].as_bool() {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        }] += 1;
    }
    let rows:Vec<_>=rooms.into_iter().map(|(name,[online,offline,unreported])|json!({
        "name":name,"count":online+offline+unreported,"online":online,"offline":offline,"unreported":unreported
    })).collect();
    json!({"count":rows.len(),"deviceCount":devices.len(),"rooms":rows})
}
