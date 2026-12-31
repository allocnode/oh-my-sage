//! 设备别名与分组仅保存在本机。以已核实的中枢身份分区，不使用连接地址或显示名作为键。
use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    Error, Result,
    directory::valid_capability,
    inventory::Inventory,
    ports::{Document, HubIdentity, State},
};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    devices: BTreeMap<String, Device>,
    groups: BTreeMap<String, Group>,
}

#[derive(Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct Device {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    category: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    favorite: bool,
    #[serde(rename = "offlineReason", skip_serializing_if = "String::is_empty")]
    offline_reason: String,
    #[serde(rename = "offlineModel", skip_serializing_if = "String::is_empty")]
    offline_model: String,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
enum Group {
    Static { dids: Vec<String> },
    Dynamic { filter: Map<String, Value> },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {},
    SetDevice {
        did: String,
        aliases: Option<Vec<String>>,
        category: Option<String>,
        favorite: Option<bool>,
        #[serde(rename = "offlineReason")]
        offline_reason: Option<String>,
    },
    SetGroup {
        name: String,
        dids: Option<Vec<String>>,
        filter: Option<Map<String, Value>>,
    },
    EditGroup {
        name: String,
        did: String,
        add: bool,
        expected_dids: Vec<String>,
        hub_key: String,
    },
    DeleteGroup {
        name: String,
    },
}

fn key(hub: HubIdentity) -> String {
    use std::fmt::Write;
    let mut key = String::with_capacity(64);
    for byte in hub.0 {
        write!(&mut key, "{byte:02x}").expect("writing to String");
    }
    key
}

fn text(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && !value.chars().any(char::is_control)
        && value.chars().count() <= limit
}

fn group_name(name: &str) -> Result<()> {
    if !text(name, 64)
        || name == "收藏"
        || name.eq_ignore_ascii_case("favorites")
        || name == "$serde_json::private::Number"
    {
        return Err(Error::Invalid("分组名称无效或已保留"));
    }
    Ok(())
}

impl Group {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Static { dids } => {
                let mut ids = HashSet::new();
                if !(1..=512).contains(&dids.len())
                    || dids.iter().any(|id| !text(id, 256) || !ids.insert(id))
                {
                    return Err(Error::Invalid("静态分组需要 1 至 512 个不重复的设备 ID"));
                }
            }
            Self::Dynamic { filter } => {
                if filter.is_empty()
                    || filter.iter().any(|(name, value)| match name.as_str() {
                        "online" => !value.is_boolean(),
                        "room" | "category" | "query" => {
                            !value.as_str().is_some_and(|s| text(s, 128))
                        }
                        "capability" => !value
                            .as_str()
                            .is_some_and(|s| text(s, 128) && valid_capability(s)),
                        _ => true,
                    })
                {
                    return Err(Error::Invalid("动态分组需要有效且非空的筛选条件"));
                }
            }
        }
        Ok(())
    }
}

pub fn validate_aliases(aliases: &[String], names: &mut HashSet<String>) -> Result<()> {
    if aliases.len() > 32 {
        return Err(Error::Invalid("设备别名最多 32 个"));
    }
    for alias in aliases {
        if !text(alias, 64) || alias.contains('/') {
            return Err(Error::Invalid("设备别名须为 1 至 64 个字符，不能包含斜杠"));
        }
        if !names.insert(alias.to_lowercase()) {
            return Err(Error::Conflict("同一中枢下的设备别名不能重复"));
        }
    }
    Ok(())
}

impl Preferences {
    fn read(document: &Value, key: &str) -> Result<Self> {
        let invalid = || Error::Storage("invalid device preferences");
        let Some(value) = document.as_object().ok_or_else(invalid)?.get(key) else {
            return Ok(Self::default());
        };
        let prefs: Self = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
        prefs.validate().map_err(|_| invalid())?;
        Ok(prefs)
    }

    fn validate(&self) -> Result<()> {
        let mut names = HashSet::new();
        for (id, device) in &self.devices {
            if !matches!(
                device.offline_reason.as_str(),
                "" | "removable" | "event_only" | "local_unreachable"
            ) || (device.offline_reason.is_empty() != device.offline_model.is_empty())
                || (!device.offline_model.is_empty() && !text(&device.offline_model, 128))
            {
                return Err(Error::Invalid("invalid offline exception"));
            }
            if !text(id, 256)
                || id == "$serde_json::private::Number"
                || (!device.category.is_empty() && !text(&device.category, 64))
            {
                return Err(Error::Invalid("设备 ID 或分类无效"));
            }
            validate_aliases(&device.aliases, &mut names)?;
        }
        let mut groups = HashSet::new();
        for (name, group) in &self.groups {
            group_name(name)?;
            if !groups.insert(name.to_lowercase()) {
                return Err(Error::Conflict("已有同名分组，请沿用原拼写"));
            }
            group.validate()?;
        }
        Ok(())
    }

    fn apply(&mut self, request: Request, roster: &Map<String, Value>) -> Result<()> {
        match request {
            Request::SetDevice {
                did,
                aliases,
                category,
                favorite,
                offline_reason,
            } => {
                if aliases.is_none()
                    && category.is_none()
                    && favorite.is_none()
                    && offline_reason.is_none()
                {
                    return Err(Error::Invalid("请至少提供一项设备偏好"));
                }
                // 设备被移除后只接受清理旧配置，不能把同名设备当作原设备。
                if !roster.contains_key(&did)
                    && (!self.devices.contains_key(&did)
                        || aliases.as_ref().is_some_and(|a| !a.is_empty())
                        || category.as_ref().is_some_and(|s| !s.is_empty())
                        || favorite == Some(true))
                {
                    return Err(Error::Invalid("中枢清单中找不到该设备 ID"));
                }
                if let Some(aliases) = &aliases {
                    // 已失效的 ID 仍可能出现在旧规则和静态分组中，不能让新别名覆盖它。
                    let mut occupied: HashSet<_> =
                        self.devices.keys().map(|id| id.to_lowercase()).collect();
                    for group in self.groups.values() {
                        if let Group::Static { dids } = group {
                            occupied.extend(dids.iter().map(|id| id.to_lowercase()));
                        }
                    }
                    for (id, entry) in roster {
                        occupied.insert(id.to_lowercase());
                        if let Some(name) = entry["name"].as_str() {
                            occupied.insert(name.trim().to_lowercase());
                        }
                    }
                    if aliases.iter().any(|a| occupied.contains(&a.to_lowercase())) {
                        return Err(Error::Conflict("别名不能与设备名称或 ID 冲突"));
                    }
                }
                let device = self.devices.entry(did.clone()).or_default();
                if let Some(aliases) = aliases {
                    device.aliases = aliases;
                }
                if let Some(category) = category {
                    device.category = category;
                }
                if let Some(favorite) = favorite {
                    device.favorite = favorite;
                }
                if let Some(reason) = offline_reason {
                    if reason == "normal" {
                        device.offline_reason.clear();
                        device.offline_model.clear();
                    } else {
                        device.offline_model = roster
                            .get(&did)
                            .and_then(|row| row["model"].as_str())
                            .filter(|m| text(m, 128))
                            .ok_or(Error::Invalid(
                                "offline exception requires a verified model",
                            ))?
                            .to_owned();
                        device.offline_reason = reason;
                    }
                }
                if *device == Device::default() {
                    self.devices.remove(&did);
                }
            }
            Request::SetGroup { name, dids, filter } => {
                let group = match (dids, filter) {
                    (Some(dids), None) => {
                        // 允许保留或清理同一分组中的失效成员，但不允许引入无效的新记录。
                        let existing = self.groups.get(&name);
                        if dids.iter().any(|id| {
                            !roster.contains_key(id)
                                && !matches!(existing, Some(Group::Static { dids }) if dids.contains(id))
                        }) {
                            return Err(Error::Invalid("分组含中枢清单中不存在的新设备 ID"));
                        }
                        Group::Static { dids }
                    }
                    (None, Some(filter)) => Group::Dynamic { filter },
                    _ => return Err(Error::Invalid("静态成员和动态筛选必须二选一")),
                };
                self.groups.insert(name, group);
            }
            Request::EditGroup {
                name,
                did,
                add,
                expected_dids,
                ..
            } => {
                group_name(&name)?;
                let Some(Group::Static { dids }) = self.groups.get_mut(&name) else {
                    return Err(Error::Invalid("仅支持已有的静态分组"));
                };
                if *dids != expected_dids {
                    return Err(Error::Conflict("分组已有变化，请重新预览"));
                }
                if add {
                    if !roster.contains_key(&did) || dids.contains(&did) {
                        return Err(Error::Invalid("设备不存在或已在组内"));
                    }
                    dids.push(did);
                } else {
                    if !dids.contains(&did) || dids.len() == 1 {
                        return Err(Error::Invalid("设备不在组内或是最后一个成员"));
                    }
                    dids.retain(|v| *v != did);
                }
            }
            Request::DeleteGroup { name } => {
                group_name(&name)?;
                if self.groups.remove(&name).is_none() {
                    return Err(Error::Invalid("分组不存在"));
                }
            }
            Request::List {} => unreachable!("handled before taking the document lock"),
        }
        self.validate()
    }

    fn encode(&self) -> Result<Value> {
        serde_json::to_value(self).map_err(|_| Error::Storage("cannot encode device preferences"))
    }
}

/// 只读模式没有已验证的中枢身份，不得借用其他家庭的设置。
pub async fn load(state: &dyn State, hub: Option<HubIdentity>) -> Result<Value> {
    let Some(hub) = hub else {
        return Ok(json!({"devices":{},"groups":{}}));
    };
    let doc = state.read(Document::Preferences).await?;
    Preferences::read(&doc, &key(hub))?.encode()
}

/// 调用方在切换连接和修改设置之间持有同一把写锁。这里不会调用网关写接口。
pub async fn manage(state: &dyn State, inventory: &Inventory, args: &Value) -> Result<Value> {
    let hub = &inventory.lease().hub;
    if !hub.is_connected() {
        return Err(Error::Disconnected);
    }
    let fields = args
        .as_object()
        .ok_or(Error::Invalid("设备偏好需要对象参数"))?;
    if fields.values().any(Value::is_null) {
        return Err(Error::Invalid("设备偏好字段不能为 null"));
    }
    let list = async {
        let id = hub.identity();
        let mut result = load(state, id).await?;
        if let Some(id) = id {
            result["hubKey"] = Value::String(key(id));
        }
        Ok(result)
    };
    if fields.is_empty() {
        return list.await;
    }
    let request = serde_json::from_value(args.clone())
        .map_err(|_| Error::Invalid("设备偏好操作或参数不匹配"))?;
    if matches!(request, Request::List {}) {
        return list.await;
    }
    let identity = hub
        .identity()
        .ok_or(Error::Unavailable("请先绑定并核实中枢身份"))?;
    let roster = if matches!(
        request,
        Request::SetDevice { .. }
            | Request::SetGroup { dids: Some(_), .. }
            | Request::EditGroup { add: true, .. }
    ) {
        inventory.refresh_devices().await?
    } else {
        Default::default()
    };
    let key = key(identity);
    if matches!(&request,Request::EditGroup{hub_key,..} if hub_key!=&key) {
        return Err(Error::Replaced);
    }
    let hub = hub.clone();
    state
        .update(
            Document::Preferences,
            Box::new(move |doc| {
                if !hub.is_connected() || hub.identity() != Some(identity) {
                    return Err(Error::Replaced);
                }
                let mut current = Preferences::read(doc, &key)?;
                current.apply(request, &roster)?;
                let value = current.encode()?;
                // 避免写入成功后配置过大，MCP 连 list 都无法返回完整结果。
                if value.to_string().len() > 512 * 1024 {
                    return Err(Error::Invalid("单个中枢的设备偏好不能超过 512 KiB"));
                }
                doc[key] = value.clone();
                Ok(value)
            }),
        )
        .await
}
