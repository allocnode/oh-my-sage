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
    fn reasons(self, input: bool) -> Vec<&'static str> {
        let mut reasons = vec![];
        let push = if input { self.push } else { Some(true) };
        for (flag, reason) in [
            (self.online, "offline"),
            (self.access, "no_spec_access"),
            (push, "no_push"),
        ] {
            if flag == Some(false) {
                reasons.push(reason);
            }
        }
        for (flag, reason) in [
            (self.online, "online_unknown"),
            (self.access, "access_unknown"),
            (push, "push_unknown"),
        ] {
            if flag.is_none() {
                reasons.push(reason);
            }
        }
        reasons
    }

    fn state(self, supported: bool, input: bool, missing: bool) -> &'static str {
        if self.blocked(input).is_some() || (!missing && !supported) {
            "unavailable"
        } else if missing
            || self.online.is_none()
            || self.access.is_none()
            || (input && self.push.is_none())
        {
            "unknown"
        } else {
            "available"
        }
    }
}

/// Native editor eligibility. Per-item and whole-model queries use the same
/// rules. Neither result asserts that a stored card executed on the device.
#[derive(Default)]
pub struct EditorModel {
    trigger: bool,
    capture: bool,
    query: bool,
    query_capture: bool,
    set: bool,
    action: bool,
    missing: bool,
}

#[derive(Default)]
pub struct CardOptions {
    pub available: Vec<&'static str>,
    pub unconfirmed: Vec<&'static str>,
}

fn supported(property: &Value) -> bool {
    property["dtype"]
        .as_str()
        .is_some_and(super::supported_format)
}

fn capturable(property: &Value) -> bool {
    supported(property) && property["dtype"] != "hex"
}

impl EditorModel {
    fn include(&mut self, key: &str, item: &Value) -> Result<(), &'static str> {
        match key {
            "piid" => {
                if !supported(item) {
                    return Err("unsupported_format");
                }
                let has = |right: &str| super::capability::permits(item, right);
                let (notify, read, write) = (has("notify"), has("read"), has("write"));
                if !notify && !read && !write {
                    return Err("no_access");
                }
                self.trigger |= notify;
                self.capture |= notify && capturable(item);
                self.query |= read;
                self.query_capture |= read && capturable(item);
                self.set |= write;
            }
            "eiid" => {
                self.trigger = true;
                self.capture |= item["arguments"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(capturable));
            }
            "aiid" if item["type"] == "action" => {
                if item["in"]
                    .as_array()
                    .is_some_and(|a| !a.iter().all(supported))
                {
                    return Err("unsupported_format");
                }
                self.action = true;
            }
            _ => return Err("missing_argument"),
        }
        Ok(())
    }

    pub fn from_model(model: &Value) -> Self {
        let mut result = Self {
            missing: true,
            ..Self::default()
        };
        for (field, key) in [
            ("properties", "piid"),
            ("events", "eiid"),
            ("actions", "aiid"),
        ] {
            if let Some(entries) = model[field].as_array() {
                result.missing = false;
                for entry in entries {
                    let _ = result.include(key, entry);
                }
            }
        }
        result
    }

    pub fn from_entry(key: &str, item: &Value) -> Result<Self, &'static str> {
        let mut result = Self::default();
        result.include(key, item)?;
        Ok(result)
    }

    /// Device flags are never shared between instances of the same model.
    /// An unavailable push channel blocks triggers, not queries or outputs.
    pub fn cards(&self, device: &Value) -> (&'static str, Vec<&'static str>, CardOptions) {
        let flags = Flags::from(device);
        let state = flags.state(true, !self.query && !self.set && !self.action, false);
        let mut cards = CardOptions::default();
        for (card, enabled, input) in [
            ("deviceInput", self.trigger, true),
            ("deviceInputSetVar", self.capture, true),
            ("deviceGet", self.query, false),
            ("deviceGetSetVar", self.query_capture, false),
            ("deviceOutput", self.set || self.action, false),
        ] {
            match flags.state(enabled, input, false) {
                "available" => cards.available.push(card),
                "unknown" => cards.unconfirmed.push(card),
                _ => {}
            }
        }
        (state, flags.reasons(self.trigger), cards)
    }

    pub fn for_device(&self, device: &Value) -> Value {
        let flags = Flags::from(device);
        let missing = device.get("specError").is_some() || self.missing;
        let mut reasons = flags.reasons(true);
        if missing {
            reasons.push("spec_unavailable");
        }
        let state = |supported, input| flags.state(supported, input, missing);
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
