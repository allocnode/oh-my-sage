//! 与参考编辑器 getGivenData / getAvailableSpecs 对齐。可选不代表运行成功。
use crate::language::msg;
use serde_json::{Value, json};

pub fn editor_reason(code: &str) -> &'static str {
    match code {
        "offline" => msg("中枢报告离线", "The hub reports this device offline"),
        "no_spec_access" => msg("中枢未开放规格访问", "The hub disallows spec access"),
        "no_push" => msg("中枢未开放设备上报", "The hub disallows device reports"),
        "online_unknown" => msg("在线状态未知", "Online status unknown"),
        "access_unknown" => msg("规格访问状态未知", "Spec access unknown"),
        "push_unknown" => msg("上报状态未知", "Device reporting status unknown"),
        "spec_unavailable" => msg("缺少设备规格", "Model specification unavailable"),
        _ => msg("原因未知", "Unknown reason"),
    }
}

/// 某些固件使用 0/1，不能把缺失值或字符串当成布尔值。
pub fn hub_flag(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_f64()? {
        0.0 => Some(false),
        1.0 => Some(true),
        _ => None,
    })
}

#[derive(Clone, Copy)]
pub(super) struct Flags {
    online: Option<bool>,
    access: Option<bool>,
    push: Option<bool>,
}

impl Flags {
    pub(super) fn from(device: &Value) -> Self {
        Self {
            online: hub_flag(&device["online"]),
            access: hub_flag(&device["specV2Access"]),
            push: hub_flag(&device["pushAvailable"]),
        }
    }

    pub(super) fn blocked(self, input: bool) -> Option<&'static str> {
        if self.online == Some(false) {
            Some("offline")
        } else if self.access == Some(false) {
            Some("no_spec_access")
        } else if input && self.push == Some(false) {
            Some("no_push")
        } else {
            None
        }
    }
}

/// 按服务筛选后，每个型号只分析一次。编辑器候选项与数据格式校验相互独立。
pub struct EditorModel {
    trigger: bool,
    capture: bool,
    query: bool,
    set: bool,
    action: bool,
    missing: bool,
}

impl EditorModel {
    pub fn from_model(model: &Value) -> Self {
        let entries = |key: &str| model[key].as_array().map(Vec::as_slice).unwrap_or_default();
        let has = |permission: &str| {
            entries("properties").iter().any(|p| {
                p["dtype"].as_str().is_some_and(super::supported_format)
                    && p["access"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == permission))
            })
        };
        let notify = has("notify");
        let events = entries("events");
        Self {
            trigger: notify || !events.is_empty(),
            capture: notify
                || events.iter().any(|item| {
                    item["arguments"].as_array().is_some_and(|a| {
                        a.iter()
                            .any(|p| p["dtype"].as_str().is_some_and(super::supported_format))
                    })
                }),
            query: has("read"),
            set: has("write"),
            action: entries("actions").iter().any(|item| {
                item["type"] == "action"
                    && item["in"].as_array().is_none_or(|a| {
                        a.iter()
                            .all(|p| p["dtype"].as_str().is_some_and(super::supported_format))
                    })
            }),
            missing: !["properties", "events", "actions"]
                .iter()
                .any(|k| model[*k].is_array()),
        }
    }

    pub fn for_device(&self, device: &Value) -> Value {
        let flags = Flags::from(device);
        let missing = device.get("specError").is_some() || self.missing;
        let mut reasons = vec![];
        for (flag, reason) in [
            (flags.online, "offline"),
            (flags.access, "no_spec_access"),
            (flags.push, "no_push"),
        ] {
            if flag == Some(false) {
                reasons.push(reason);
            }
        }
        for (flag, reason) in [
            (flags.online, "online_unknown"),
            (flags.access, "access_unknown"),
            (flags.push, "push_unknown"),
        ] {
            if flag.is_none() {
                reasons.push(reason);
            }
        }
        if missing {
            reasons.push("spec_unavailable");
        }
        let state = |supported: bool, input: bool| {
            if flags.blocked(input).is_some() || (!missing && !supported) {
                "unavailable"
            } else if missing
                || flags.online.is_none()
                || flags.access.is_none()
                || (input && flags.push.is_none())
            {
                "unknown"
            } else {
                "available"
            }
        };

        json!({
            "trigger":state(self.trigger, true),
            "query":state(self.query, false),
            "set":state(self.set, false),
            "action":state(self.action, false),
            "capture":state(self.capture, true),
            "reasons":reasons
        })
    }
}
