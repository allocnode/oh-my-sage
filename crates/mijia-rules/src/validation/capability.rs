use super::{Issue, error, geek::Flags, warn};
use crate::language::msg;
use crate::localized_format;
use crate::same_value;
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// 规格以带版本的 URN 共享，网关上报的三个可用性标记只属于设备。
pub type Definitions = HashMap<String, Arc<Value>>;

#[derive(Default)]
pub struct Index<'a> {
    entries: HashMap<(&'static str, u64, u64), &'a Value>,
}

fn number_key(value: &Value) -> Option<u64> {
    // 与 same_value 一样接受 2 和 2.0。
    value
        .as_f64()
        .map(|n| if n == 0. { 0 } else { n.to_bits() })
}

impl<'a> Index<'a> {
    pub fn build(model: &'a Value) -> Self {
        let mut index = Self::default();
        for (field, id) in [
            ("properties", "piid"),
            ("events", "eiid"),
            ("actions", "aiid"),
        ] {
            for entry in model[field].as_array().into_iter().flatten() {
                if let (Some(siid), Some(iid)) =
                    (number_key(&entry["siid"]), number_key(&entry[id]))
                {
                    index.entries.entry((id, siid, iid)).or_insert(entry);
                }
            }
        }
        index
    }

    pub fn get(&self, kind: &'static str, service: &Value, id: &Value) -> Option<&'a Value> {
        self.entries
            .get(&(kind, number_key(service)?, number_key(id)?))
            .copied()
    }
}

fn integer_range(dtype: &str) -> Option<std::ops::Range<f64>> {
    // 开区间上界避免 i64::MAX 转浮点后进位。
    Some(match dtype {
        "uint8" => 0.0..256.0,
        "uint16" => 0.0..65_536.0,
        "uint32" => 0.0..4_294_967_296.0,
        "uint64" => 0.0..18_446_744_073_709_551_616.0,
        "int8" => -128.0..128.0,
        "int16" => -32_768.0..32_768.0,
        "int32" => -2_147_483_648.0..2_147_483_648.0,
        "int64" => i64::MIN as f64..-(i64::MIN as f64),
        _ => return None,
    })
}

fn integer(dtype: &str) -> bool {
    integer_range(dtype).is_some()
}

/// MIoT Spec 的属性 format，与设备类别 URN、规则节点 dtype 分开处理。
/// https://iot.mi.com/v2/new/doc/introduction/knowledge/spec
pub fn supported_format(dtype: &str) -> bool {
    integer(dtype) || matches!(dtype, "bool" | "float" | "string" | "hex")
}

fn compatible(property: &Value, field: &Value, variable: bool) -> bool {
    let Some(dtype) = property["dtype"].as_str() else {
        return false;
    };
    if variable && field == "number" {
        return integer(dtype) || dtype == "float";
    }
    match dtype {
        "bool" => field == "boolean",
        t if integer(t) => field == "int",
        "hex" => !variable && matches!(field.as_str(), Some("hex" | "string")),
        "string" | "float" => field == dtype,
        _ => false,
    }
}

pub fn valid(value: &Value, dtype: &str) -> bool {
    match dtype {
        "bool" => value.is_boolean(),
        "string" => value.is_string(),
        "hex" => value
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "float" => value.as_f64().is_some_and(f64::is_finite),
        "int64" if value.is_i64() => true,
        "uint64" if value.is_u64() => true,
        t => integer_range(t).is_some_and(|range| {
            value
                .as_f64()
                .is_some_and(|n| n.fract() == 0. && range.contains(&n))
        }),
    }
}

fn in_range(value: &Value, property: &Value) -> bool {
    let Some(range) = property.get("range") else {
        return true;
    };
    let (Some(value), Some(min), Some(max)) =
        (value.as_f64(), range["min"].as_f64(), range["max"].as_f64())
    else {
        return false;
    };
    if value < min || value > max {
        return false;
    }
    let Some(step) = range["step"].as_f64().filter(|n| *n > 0.) else {
        return true;
    };
    let residual = (value - min) % step;
    residual < 1e-6 || step - residual < 1e-6
}

fn member(value: &Value, prop: &Value) -> bool {
    prop["list"].as_array().is_none_or(|entries| {
        entries
            .iter()
            .any(|entry| same_value(&entry["value"], value))
    })
}

fn known_property(node: &Value, property: &Value, issues: &mut Vec<Issue>) -> bool {
    let dtype = property["dtype"].as_str().unwrap_or_default();
    if supported_format(dtype) {
        return true;
    }
    let reason = property["typeError"].as_str().unwrap_or_else(|| {
        if dtype.is_empty() || dtype == "unknown" {
            msg("规格未声明数据格式", "No data format declared")
        } else {
            msg("暂不支持此数据格式", "Unsupported data format")
        }
    });
    issues.push(error(
        node,
        "unknown_property_type",
        localized_format!(
            "服务 {} 的属性 {}（{}）{reason}，无法确认取值或绑定变量",
            "Service {}, property {} ({}): {reason}. Cannot validate a value or bind a variable.",
            node["props"]["siid"],
            property["piid"],
            if dtype.is_empty() {
                msg("未提供", "not provided")
            } else {
                dtype
            }
        ),
    ));
    false
}

pub fn accepts_literal(property: &Value, value: &Value) -> bool {
    scalar_error(property, value).is_none()
}

fn scalar_error(property: &Value, value: &Value) -> Option<&'static str> {
    if !valid(value, property["dtype"].as_str().unwrap_or_default()) {
        Some("action_input_type")
    } else if !member(value, property) {
        Some("action_input_enum")
    } else if !in_range(value, property) {
        Some("action_input_range")
    } else {
        None
    }
}

pub(super) fn permits(property: &Value, permission: &str) -> bool {
    property["access"]
        .as_array()
        .is_some_and(|values| values.iter().any(|v| v == permission))
}

/// Match a literal deviceOutput value against a normalized device definition.
/// Policy, identity and transport checks remain the caller's responsibility.
pub fn validate_property_write(model: &Value, siid: u64, piid: u64, value: &Value) -> bool {
    validate_property(model, siid, piid, value, "write")
}

pub fn validate_property(
    model: &Value,
    siid: u64,
    piid: u64,
    value: &Value,
    permission: &str,
) -> bool {
    let mut matches = model["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["siid"].as_u64() == Some(siid) && p["piid"].as_u64() == Some(piid));
    matches
        .next()
        .is_some_and(|p| permits(p, permission) && scalar_error(p, value).is_none())
        && matches.next().is_none()
}

fn check_scalar(node: &Value, property: &Value, value: &Value, issues: &mut Vec<Issue>) {
    let Some(code) = scalar_error(property, value) else {
        return;
    };
    issues.push(error(
        node,
        code,
        localized_format!(
            "属性 {} 不接受该值",
            "Property {} does not accept this value",
            property["piid"]
        ),
    ));
}

fn check_comparison(node: &Value, property: &Value, issues: &mut Vec<Issue>) {
    let dtype = property["dtype"].as_str().unwrap_or_default();
    let p = &node["props"];
    let op = p["operator"].as_str().unwrap_or_default();
    let v = &p["v1"];
    if property["list"].is_array() && (op != "include" || !v.is_array()) {
        issues.push(error(
            node,
            "enum_filter",
            msg(
                "枚举字段比较需要 include 和数组",
                "Use include and an array for an enumeration",
            ),
        ));
        return;
    }
    if op == "include" {
        let Some(values) = v.as_array().filter(|_| integer(dtype)) else {
            issues.push(error(
                node,
                "invalid_operator",
                msg(
                    "include 需要整数数组",
                    "include expects an array of integers",
                ),
            ));
            return;
        };
        for value in values {
            if property["list"].is_array() && (!valid(value, dtype) || !member(value, property)) {
                issues.push(error(
                    node,
                    "enum_value",
                    msg("不支持的枚举值", "Unsupported enumeration value"),
                ));
            } else if !valid(value, dtype) {
                issues.push(error(
                    node,
                    "value_type",
                    msg("需要整数", "Expected an integer"),
                ));
            } else if !in_range(value, property) {
                issues.push(error(
                    node,
                    "range_value",
                    msg("值超出范围或不符合步长", "Value out of range or off step"),
                ));
            }
        }
        return;
    }
    let allowed = match dtype {
        t if integer(t) => matches!(op, "=" | "!=" | ">" | "<" | ">=" | "<=" | "between"),
        "float" => matches!(op, ">" | "<" | "between"),
        _ => op == "=",
    };
    if !allowed {
        issues.push(error(
            node,
            "invalid_operator",
            msg("不支持的比较符", "Unsupported comparison operator"),
        ));
        return;
    }
    if op == "between" && p.get("v2").is_none() {
        issues.push(error(
            node,
            "range_between",
            msg("缺少上限", "Missing upper bound"),
        ));
        return;
    }
    for value in std::iter::once(v).chain((op == "between").then_some(&p["v2"])) {
        if !valid(value, dtype) {
            issues.push(error(
                node,
                "value_type",
                msg(
                    "值的类型与设备属性不一致",
                    "Value type does not match the device property",
                ),
            ));
        } else if !in_range(value, property) {
            issues.push(error(
                node,
                "range_value",
                msg("值超出范围或不符合步长", "Value out of range or off step"),
            ));
        }
    }
    if op == "between"
        && let (Some(low), Some(high)) = (v.as_f64(), p["v2"].as_f64())
        && low > high
    {
        issues.push(error(
            node,
            "range_order",
            msg("下限不能大于上限", "Lower bound cannot exceed upper bound"),
        ));
    }
}

fn arguments(node: &Value, definition: &Value, event: bool, issues: &mut Vec<Issue>) {
    let (input_key, spec_key) = if event {
        ("arguments", "arguments")
    } else {
        ("ins", "in")
    };
    let expected = definition[spec_key]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if event
        && (expected.is_empty()
            || node["props"][input_key]
                .as_array()
                .is_some_and(Vec::is_empty))
    {
        issues.push(error(
            node,
            "missing_event_arguments",
            msg(
                "事件赋值需要带参数的事件和至少一个参数映射",
                "Event capture requires a payload and at least one argument mapping",
            ),
        ));
        return;
    }
    let Some(inputs) = node["props"][input_key].as_array() else {
        if event || !expected.is_empty() {
            issues.push(error(
                node,
                if event {
                    "missing_event_arguments"
                } else {
                    "missing_action_input"
                },
                msg("缺少参数", "Missing argument"),
            ));
        }
        return;
    };
    let piid = |v: &Value| v.as_f64().map(f64::to_bits);
    let mut seen = HashSet::new();
    for entry in inputs {
        if !entry.is_object() {
            issues.push(error(
                node,
                if event {
                    "invalid_event_argument"
                } else {
                    "invalid_action_input"
                },
                msg("参数格式错误", "Invalid argument format"),
            ));
            continue;
        }
        let Some(property) = expected
            .iter()
            .find(|p| p["piid"].is_number() && same_value(&p["piid"], &entry["piid"]))
        else {
            issues.push(error(
                node,
                if event {
                    "unknown_event_argument"
                } else {
                    "unknown_action_input"
                },
                msg("不支持的参数", "Unsupported argument"),
            ));
            continue;
        };
        if !seen.insert(piid(&property["piid"])) {
            issues.push(error(
                node,
                if event {
                    "duplicate_event_argument"
                } else {
                    "duplicate_action_input"
                },
                msg("参数重复", "Duplicate argument"),
            ));
            continue;
        }
        if !known_property(node, property, issues) {
            continue;
        }
        let reference = entry["id"].is_string() && entry["scope"].is_string();
        if event && !reference {
            issues.push(error(
                node,
                "missing_event_argument_variable",
                msg("缺少变量 ID 或作用域", "Missing variable ID or scope"),
            ));
        }
        if event || reference {
            if !compatible(property, &entry["dtype"], true) {
                issues.push(error(
                    node,
                    if event {
                        "event_argument_type"
                    } else {
                        "action_input_type"
                    },
                    msg(
                        "变量类型与参数不兼容",
                        "Variable type does not match the argument",
                    ),
                ));
            }
        } else {
            check_scalar(node, property, &entry["value"], issues);
        }
    }
    if !event {
        for property in expected {
            if !seen.contains(&piid(&property["piid"])) {
                issues.push(error(
                    node,
                    "missing_action_input",
                    localized_format!("缺少参数 {}", "Missing argument {}", property["piid"]),
                ));
            }
        }
    }
}

// 仅跳过第七段数字修订号。设备类型、UUID、型号和后缀必须逐段一致。
fn differs_only_in_revision(saved: &str, current: &str) -> bool {
    const PREFIX: &str = "urn:miot-spec-v2:device:";
    let (Some(saved), Some(current)) = (saved.strip_prefix(PREFIX), current.strip_prefix(PREFIX))
    else {
        return false;
    };
    let (mut left, mut right) = (saved.split(':'), current.split(':'));
    for _ in 0..3 {
        if left.next() != right.next() {
            return false;
        }
    }
    let (Some(old), Some(new)) = (left.next(), right.next()) else {
        return false;
    };
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    old != new && numeric(old) && numeric(new) && left.eq(right)
}

fn check_device(
    node: &Value,
    device: &Value,
    index: &Index<'_>,
    kind: &str,
    issues: &mut Vec<Issue>,
) {
    let p = &node["props"];
    if node["cfg"]["urn"] != device["urn"] {
        let saved = node["cfg"]["urn"]
            .as_str()
            .unwrap_or(msg("缺失", "missing"));
        let current = device["urn"].as_str().unwrap_or(msg("缺失", "missing"));
        let did = p["did"].as_str().unwrap_or_default();
        if !differs_only_in_revision(saved, current) {
            issues.push(error(
                node,
                "urn_mismatch",
                localized_format!(
                    "节点 URN ({saved}) 与设备 {did} 的 URN ({current}) 不一致",
                    "Node URN ({saved}) does not match device {did} URN ({current})"
                ),
            ));
            return;
        }
        issues.push(warn(
            node,
            "urn_mismatch",
            localized_format!("节点 URN ({saved}) 与设备 {did} 当前 URN ({current}) 版本不同，按当前设备能力继续校验", "Node URN ({saved}) differs in version from device {did} URN ({current}). Checking current capabilities."),
        ));
    }
    if !p["siid"].is_number() {
        issues.push(error(
            node,
            if p.get("aiid").is_some() {
                "missing_action"
            } else {
                "missing_siid"
            },
            msg("缺少服务 ID", "Missing service ID"),
        ));
        return;
    }
    if let Some(reason) =
        Flags::from(device).blocked(matches!(kind, "deviceInput" | "deviceInputSetVar"))
    {
        let reason = super::editor_reason(reason);
        issues.push(warn(node, "geek_unavailable", localized_format!(
            "极客版编辑器当前不可选此卡片（{reason}），请核对中枢状态",
            "This card is currently unavailable in the Geek Mode editor ({reason}). Check the hub status."
        )));
    }
    let lookup = |id: &'static str| index.get(id, &p["siid"], &p[id]);
    if matches!(kind, "deviceInput" | "deviceInputSetVar") && p["eiid"].is_number() {
        if let Some(event) = lookup("eiid") {
            if kind == "deviceInputSetVar" {
                arguments(node, event, true, issues);
            }
        } else {
            issues.push(error(
                node,
                "unknown_event",
                msg("找不到该事件", "Event not found"),
            ));
        }
        return;
    }
    if kind == "deviceOutput" && p["aiid"].is_number() {
        if let Some(action) = lookup("aiid") {
            arguments(node, action, false, issues);
        } else {
            issues.push(error(
                node,
                "unknown_action",
                msg("找不到该动作", "Action not found"),
            ));
        }
        return;
    }
    let Some(property) = lookup("piid") else {
        issues.push(error(
            node,
            "unknown_property",
            msg("找不到该属性", "Property not found"),
        ));
        return;
    };
    if !known_property(node, property, issues) {
        return;
    }
    let access = match kind {
        "deviceInput" | "deviceInputSetVar" => "notify",
        "deviceGet" | "deviceGetSetVar" => "read",
        _ => "write",
    };
    if !permits(property, access) {
        issues.push(error(
            node,
            "access_denied",
            localized_format!(
                "该属性不支持 {access}",
                "This property does not support {access}"
            ),
        ));
    }
    let capture = matches!(kind, "deviceInputSetVar" | "deviceGetSetVar");
    let dynamic = kind == "deviceOutput"
        && ["id", "scope", "dtype"]
            .iter()
            .any(|key| p.get(key).is_some());
    if property["dtype"] == "hex" && (capture || dynamic) {
        issues.push(error(
            node,
            "dtype_mismatch",
            msg("hex 属性需要明确的十六进制字符串，无法验证动态变量", "Hex properties require a literal hexadecimal string. Dynamic variables cannot be validated."),
        ));
        return;
    }
    if let Some(dtype) = p.get("dtype")
        && !compatible(property, dtype, capture || dynamic)
    {
        issues.push(error(
            node,
            "dtype_mismatch",
            msg("属性类型不匹配", "Property type mismatch"),
        ));
    }
    if dynamic {
        if !["id", "scope", "dtype"]
            .iter()
            .all(|key| p[key].is_string())
        {
            issues.push(error(
                node,
                "incomplete_variable_reference",
                msg("变量引用不完整", "Incomplete variable reference"),
            ));
        } else if let Some(range) = property.get("range")
            && ["min", "max", "step"]
                .iter()
                .any(|k| !same_value(&range[k], &p[k]))
        {
            issues.push(error(
                node,
                "range_mismatch",
                msg(
                    "变量范围与设备属性不符",
                    "Variable range does not match the device property",
                ),
            ));
        }
    } else if kind == "deviceOutput" {
        check_scalar(node, property, &p["value"], issues);
    } else if !capture {
        check_comparison(node, property, issues);
    }
}

pub fn capabilities(nodes: &[Value], devices: &Map<String, Value>) -> Vec<Issue> {
    capabilities_with_models(nodes, devices, &Definitions::new())
}

pub fn capabilities_with_models(
    nodes: &[Value],
    devices: &Map<String, Value>,
    models: &Definitions,
) -> Vec<Issue> {
    let mut issues = vec![];
    let mut unavailable = HashSet::new();
    let mut indices = HashMap::new();
    let mut checked = HashSet::new();
    for did in nodes.iter().filter_map(|n| n["props"]["did"].as_str()) {
        if !checked.insert(did) {
            continue;
        }
        let device = devices.get(did);
        let reason = match device {
            None => Some((
                "unknown_device",
                msg(
                    "网关设备列表中没有该设备",
                    "Device not found in the hub inventory",
                ),
            )),
            Some(d) if d["found"] == false => Some((
                "unknown_device",
                msg(
                    "网关设备列表中没有该设备",
                    "Device not found in the hub inventory",
                ),
            )),
            Some(d) if d["urn"].as_str().is_none_or(|s| s.trim().is_empty()) => Some((
                "spec_unavailable",
                msg(
                    "网关未提供设备规格 URN",
                    "The hub did not provide a specification URN",
                ),
            )),
            Some(d) if d.get("specError").is_some() => Some((
                "spec_unavailable",
                d["specError"]
                    .as_str()
                    .unwrap_or(msg("设备规格不可用", "Device specification unavailable")),
            )),
            _ => None,
        };
        if let Some((kind, reason)) = reason {
            unavailable.insert(did);
            issues.push(Issue {
                node_id: "(graph)".into(),
                kind,
                message: localized_format!("设备 {did}：{reason}", "Device {did}: {reason}"),
                warning: false,
            });
        }
    }
    for node in nodes {
        if !node["props"].is_object() {
            issues.push(error(
                node,
                "missing_props",
                msg("缺少属性对象", "Missing properties object"),
            ));
            continue;
        }
        let Some(
            kind @ ("deviceInput" | "deviceOutput" | "deviceGet" | "deviceInputSetVar"
            | "deviceGetSetVar"),
        ) = node["type"].as_str()
        else {
            continue;
        };
        let Some(did) = node["props"]["did"].as_str() else {
            issues.push(error(
                node,
                "unknown_device",
                msg("缺少设备 ID", "Missing device ID"),
            ));
            continue;
        };
        if !unavailable.contains(did)
            && let Some(device) = devices.get(did)
        {
            let urn = device["urn"].as_str().unwrap_or_default();
            // 独立调用的内嵌规格不能假定同一 URN 的两条输入完全相同。
            let (key, model) = match models.get(urn) {
                Some(model) => ((true, urn), model.as_ref()),
                None => ((false, did), device),
            };
            let index = indices.entry(key).or_insert_with(|| Index::build(model));
            check_device(node, device, index, kind, &mut issues);
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn literal_local_writes_require_one_writable_definition_and_a_valid_value() {
        let mut model = json!({"properties":[
            {"siid":2,"piid":1,"dtype":"uint8","access":["write"],"range":{"min":2,"max":10,"step":2}},
            {"siid":2,"piid":2,"dtype":"uint8","access":["read"]},
            {"siid":2,"piid":3,"dtype":"future","access":["write"]},
            {"siid":2,"piid":4,"dtype":"uint8","access":["write"],"list":[{"value":3}]}
        ]});
        assert!(validate_property_write(&model, 2, 1, &json!(8)));
        assert!(validate_property_write(&model, 2, 4, &json!(3)));
        for invalid in [json!(3), json!(12), json!("4"), json!(true), json!(null)] {
            assert!(!validate_property_write(&model, 2, 1, &invalid));
        }
        for id in [2, 3, 4, 5] {
            assert!(!validate_property_write(&model, 2, id, &json!(8)));
        }
        model["properties"][1] = model["properties"][0].clone();
        assert!(!validate_property_write(&model, 2, 1, &json!(8)));
    }

    #[test]
    fn button_without_a_payload_is_a_trigger_but_not_a_value_source() {
        let devices = json!({"button":{"urn":"u","events":[{"siid":2,"eiid":1,"arguments":[]}] }});
        let mut card = json!({"id":"press","type":"deviceInput","cfg":{"urn":"u"},"props":{"did":"button","siid":2.0,"eiid":1,"arguments":[]}});
        let check =
            |node: &Value| capabilities(std::slice::from_ref(node), devices.as_object().unwrap());
        assert!(check(&card).is_empty());
        card["type"] = json!("deviceInputSetVar");
        let issues = check(&card);
        assert_eq!(issues[0].kind, "missing_event_arguments");
        assert!(!issues[0].warning);
        card["props"]["arguments"] = json!([{"piid":9,"id":"x","scope":"global"}]);
        assert_eq!(check(&card)[0].kind, "missing_event_arguments");
    }

    #[test]
    fn scalar_limits_follow_declared_widths_even_without_ranges() {
        assert!(valid(&json!(255.0), "uint8"));
        assert!(!valid(&json!(256), "uint8"));
        assert!(!valid(&json!(-1), "uint32"));
        assert!(valid(&json!(-128), "int8"));
        assert!(!valid(&json!(-129), "int8"));
        assert!(valid(&json!(u64::MAX), "uint64"));
        assert!(!valid(&json!(-1), "uint64"));
        assert!(!valid(&json!(1.5), "uint64"));
        assert!(!valid(&json!(18_446_744_073_709_551_616.0), "uint64"));
        assert!(valid(&json!(i64::MAX), "int64"));
        assert!(!valid(&json!(i64::MAX as u64 + 1), "int64"));
        for dtype in ["", "unknown", "opaque", "uint127", "int0"] {
            assert!(!supported_format(dtype));
            assert!(!valid(&json!(1), dtype));
        }
    }

    #[test]
    fn unknown_types_block_only_references_that_use_them() {
        let devices = json!({"lamp":{"urn":"model","properties":[
            {"siid":2,"piid":1,"dtype":"opaque","access":["write","read"]},
            {"siid":2,"piid":2,"dtype":"bool","access":["write"]}
        ],"actions":[{"siid":2,"aiid":1,"in":[{"piid":1,"dtype":"opaque"}]}],
        "events":[{"siid":2,"eiid":1,"arguments":[{"piid":1,"dtype":"unknown"}]}]}});
        let check = |kind: &str, props: Value| {
            capabilities(
                &[json!({"id":"n","type":kind,"cfg":{"urn":"model"},"props":props})],
                devices.as_object().unwrap(),
            )
        };
        assert!(
            check(
                "deviceOutput",
                json!({"did":"lamp","siid":2,"piid":2,"value":true})
            )
            .is_empty()
        );
        for (kind, props) in [
            (
                "deviceOutput",
                json!({"did":"lamp","siid":2,"piid":1,"value":5}),
            ),
            (
                "deviceOutput",
                json!({"did":"lamp","siid":2,"piid":1,"scope":"global","id":"x","dtype":"opaque"}),
            ),
            (
                "deviceGet",
                json!({"did":"lamp","siid":2,"piid":1,"operator":"=","v1":5}),
            ),
            (
                "deviceGetSetVar",
                json!({"did":"lamp","siid":2,"piid":1,"scope":"global","id":"x"}),
            ),
            (
                "deviceOutput",
                json!({"did":"lamp","siid":2,"aiid":1,"ins":[{"piid":1,"value":5}]}),
            ),
            (
                "deviceInputSetVar",
                json!({"did":"lamp","siid":2,"eiid":1,"arguments":[{"piid":1,"scope":"global","id":"x","dtype":"unknown"}]}),
            ),
        ] {
            let issues = check(kind, props);
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].kind, "unknown_property_type");
            assert!(issues[0].message.contains("服务 2 的属性 1"));
        }
    }
}
