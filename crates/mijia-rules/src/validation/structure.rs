use crate::language::msg;
use crate::localized_format;
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{Issue, error, id, warn};
use crate::{
    NodeId,
    nodes::{WireIndex, links},
    notes, same_value,
};

fn split(wire: &str) -> Option<(&str, &str)> {
    let (id, port) = wire.rsplit_once('.')?;
    (!id.is_empty() && !port.is_empty()).then_some((id, port))
}

fn valid_range_target<'a>(wire: &'a str, map: &HashMap<String, &'a Value>) -> bool {
    let mut queue = vec![(wire, false)];
    let mut seen = HashSet::new();
    while let Some((target, via_logic)) = queue.pop() {
        let Some((id, port)) = split(target) else {
            continue;
        };
        let Some(node) = map.get(id) else {
            continue;
        };
        if node["inputs"].get(port).is_none() {
            continue;
        }
        match node["type"].as_str() {
            Some("condition") if port == "condition" => return true,
            // 时间段本身不能直连设备动作，必须先经过已声明的逻辑输入。
            Some("deviceOutput") if via_logic && port == "trigger" => return true,
            Some("logicNot") if port == "input" => {}
            Some("logicAnd" | "logicOr")
                if port
                    .strip_prefix("input")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())) => {}
            _ => continue,
        }
        if seen.insert(id) {
            queue.extend(links(node).filter_map(|(p, t)| (p == "output").then_some((t, true))));
        }
    }
    false
}

fn state(kind: &str) -> bool {
    matches!(
        kind,
        "timeRange" | "alarmClock" | "onLoad" | "deviceInputSetVar" | "varChange"
    )
}
fn event(kind: &str) -> bool {
    matches!(
        kind,
        "deviceGet"
            | "varGet"
            | "condition"
            | "delay"
            | "deviceOutput"
            | "signalOr"
            | "loop"
            | "onlyNTimes"
            | "varSetNumber"
            | "varSetString"
            | "deviceGetSetVar"
            | "eventSequence"
            | "modeSwitch"
    )
}

fn clock(value: &Value) -> bool {
    [("hour", 24.), ("minute", 60.), ("second", 60.)]
        .iter()
        .all(|(field, limit)| {
            value[field]
                .as_f64()
                .is_some_and(|n| n.fract() == 0. && (0.0..*limit).contains(&n))
        })
}

fn whole(value: &Value, positive: bool) -> bool {
    value.as_f64().is_some_and(|n| {
        n.is_finite() && n.fract() == 0. && if positive { n > 0. } else { n >= 0. }
    })
}

/// Raw cards, JSON replacements and differences can bypass the shorthand
/// parser. Check new values before layout can fill in missing coordinates.
/// An untouched legacy field must survive an unrelated change.
pub fn edited_fields(before: &[Value], nodes: &[Value]) -> Vec<Issue> {
    let known: HashMap<_, _> = before
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let mut issues = vec![];
    for node in nodes {
        let old = node["id"]
            .as_str()
            .and_then(|id| known.get(id))
            .copied()
            .unwrap_or(&Value::Null);
        if old.is_null() && !node["id"].as_str().is_some_and(NodeId::valid_new) {
            issues.push(error(
                node,
                "invalid_id",
                msg(
                    "新增节点 ID 只能包含英文字母和数字",
                    "New node IDs must contain only ASCII letters and digits",
                ),
            ));
        }
        if let Some(pos) = node["cfg"].get("pos")
            && Some(pos) != old["cfg"].get("pos")
        {
            let valid = ["x", "y"].iter().all(|key| {
                pos[key]
                    .as_f64()
                    .is_some_and(|n| n.abs() <= 9_007_199_254_740_991.)
            }) && ["width", "height"].iter().all(|key| {
                pos.get(key).is_none_or(|v| {
                    v.as_f64()
                        .is_some_and(|n| n > 0. && n <= 9_007_199_254_740_991.)
                })
            });
            if !valid {
                issues.push(error(
                    node,
                    "invalid_position",
                    msg(
                        "卡片需要有效的 x、y 和正数尺寸",
                        "Cards require valid x and y coordinates and positive dimensions",
                    ),
                ));
            }
        }
        let p = &node["props"];
        if old["type"] == node["type"] && same_value(p, &old["props"]) {
            continue;
        }
        match node["type"].as_str() {
            Some("statusLast" | "eventSequence") if !whole(&p["timeout"], true) => {
                issues.push(error(
                    node,
                    "invalid_duration",
                    msg(
                        "需要大于 0 的整数毫秒数",
                        "Expected a positive whole number of milliseconds",
                    ),
                ))
            }
            Some(kind @ ("delay" | "loop")) => {
                let key = if kind == "delay" {
                    "timeout"
                } else {
                    "interval"
                };
                if let Some(value) = p.get(key)
                    && !whole(value, kind == "loop")
                {
                    issues.push(error(
                        node,
                        "invalid_duration",
                        msg("无效时长", "Invalid duration"),
                    ));
                }
            }
            _ => (),
        }
        if !matches!(node["type"].as_str(), Some("alarmClock" | "timeRange")) {
            continue;
        }
        let valid = if node["type"] == "timeRange" {
            clock(&p["start"]) && clock(&p["end"])
        } else {
            match p["type"].as_str() {
                Some("periodicAlarm") => clock(p),
                Some("sunset") => {
                    p["offset"].as_f64().is_some_and(|n| n.fract() == 0.)
                        && p["latitude"].as_f64().is_some_and(|n| n.abs() <= 90.)
                        && p["longitude"].as_f64().is_some_and(|n| n.abs() <= 180.)
                }
                _ => true,
            }
        };
        if !valid {
            issues.push(error(
                node,
                "invalid_time",
                msg("请检查时分秒、经纬度和日出日落的整数分钟偏移", "Check time, latitude, longitude and the sunrise or sunset offset in whole minutes"),
            ));
        }
        if let Some(filter) = p.get("filter")
            && (!filter.is_object()
                || filter.get("day").is_some_and(|days| {
                    days.as_array().is_none_or(|values| {
                        values.iter().any(|v| {
                            v.as_f64()
                                .is_none_or(|d| d.fract() != 0. || !(0.0..=6.).contains(&d))
                        })
                    })
                })
                || filter.get("inHoliday").is_some_and(|v| !v.is_boolean())
                || (filter.get("day").is_some() && filter.get("inHoliday").is_some()))
        {
            issues.push(error(
                node,
                "invalid_day_filter",
                msg("请检查日期过滤条件：星期编号为 0 到 6，day 与 inHoliday 不能同时出现", "Check the date filter. Weekdays use 0 through 6. Do not combine day and inHoliday."),
            ));
        }
    }
    issues
}

pub fn structure(nodes: &[Value]) -> Vec<Issue> {
    structure_for_edit(&[], nodes)
}

/// 仅网关已经保存的 ID 可以沿用旧格式。新建或改名节点仍使用当前格式。
pub fn structure_for_edit(before: &[Value], nodes: &[Value]) -> Vec<Issue> {
    let mut issues = vec![];
    let saved = WireIndex::new(before);
    let wires = WireIndex::new(nodes);
    let mut map = HashMap::new();
    for node in nodes {
        if map.insert(id(node), node).is_some() {
            issues.push(error(
                node,
                "duplicate_id",
                msg("节点 ID 重复", "Duplicate node ID"),
            ));
        }
    }
    let mut incoming: HashMap<&str, Vec<(String, &Value)>> = HashMap::new();
    let mut order = vec![];
    for node in nodes {
        for (port, destinations) in node["outputs"].as_object().into_iter().flatten() {
            for item in destinations.as_array().into_iter().flatten() {
                let Some((target, (to, _))) = item.as_str().and_then(|s| Some((s, split(s)?)))
                else {
                    issues.push(error(
                        node,
                        "invalid_format",
                        localized_format!(
                            "outputs.{port} 的目标必须是 节点ID.端口名",
                            "Targets of outputs.{port} must use nodeId.portName"
                        ),
                    ));
                    continue;
                };
                // 整图替换也要参考旧图，防止删除其中一个同名候选后悄悄改变目标。
                if wires.ambiguous(target) || saved.destination(target) != Some(to) {
                    issues.push(error(
                        node,
                        "ambiguous_target",
                        localized_format!(
                            "连线 {target} 无法唯一确定目标节点和端口",
                            "Link {target} does not uniquely identify a target node and port"
                        ),
                    ));
                    continue;
                }
                if !map.contains_key(to) {
                    issues.push(error(
                        node,
                        "target_not_found",
                        localized_format!("节点 {to} 不存在", "Node {to} does not exist"),
                    ));
                    continue;
                }
                let sources = incoming.entry(target).or_insert_with(|| {
                    order.push(target);
                    vec![]
                });
                let source = format!("{}.{port}", id(node));
                if !sources.iter().any(|(name, _)| name == &source) {
                    sources.push((source, node));
                }
            }
        }
    }
    for node in nodes {
        let name = node["id"].as_str().unwrap_or_default();
        if !(NodeId::valid_new(name) || saved.contains(name) && name.parse::<NodeId>().is_ok()) {
            issues.push(error(
                node,
                "invalid_id",
                msg(
                    "新增节点 ID 只能包含英文字母和数字",
                    "New node IDs must contain only ASCII letters and digits",
                ),
            ));
        }
        let Some(kind) = node["type"].as_str().filter(|s| !s.is_empty()) else {
            issues.push(error(
                node,
                "missing_type",
                msg("缺少 type", "Missing type"),
            ));
            continue;
        };
        for (key, code) in [
            ("props", "missing_props"),
            ("inputs", "missing_inputs"),
            ("outputs", "missing_outputs"),
        ] {
            if !node[key].is_object() {
                issues.push(error(
                    node,
                    code,
                    localized_format!("缺少 {key} 对象", "Missing {key} object"),
                ));
            }
        }
        let Some(outputs) = node["outputs"].as_object() else {
            continue;
        };
        for v in outputs.values() {
            if !v.is_array() {
                issues.push(error(
                    node,
                    "invalid_output",
                    msg("outputs 必须是数组", "outputs must be an array"),
                ));
            }
        }
        let Some(inputs) = node["inputs"].as_object() else {
            continue;
        };
        if (state(kind) || kind == "deviceInput") && !inputs.is_empty() {
            issues.push(error(
                node,
                "state_has_inputs",
                msg("源节点不能有输入", "Source nodes cannot have inputs"),
            ));
        }
        match kind {
            "nop" => {
                if !inputs.is_empty() {
                    issues.push(error(
                        node,
                        "nop_has_inputs",
                        msg("备注不接收输入", "Note cards cannot accept inputs"),
                    ));
                }
                if outputs
                    .values()
                    .any(|v| v.as_array().is_some_and(|values| !values.is_empty()))
                {
                    issues.push(error(
                        node,
                        "nop_has_outputs",
                        msg(
                            "备注不能连接下游节点",
                            "Note cards cannot have outgoing links",
                        ),
                    ));
                }
                if notes::plain(&node["cfg"]["contents"]).trim().is_empty() {
                    issues.push(warn(node, "nop_empty", msg("备注内容为空", "Empty note")));
                }
            }
            "loop" if !inputs.contains_key("start") || !inputs.contains_key("stop") => {
                issues.push(error(
                    node,
                    "loop_wrong_inputs",
                    msg("loop 需要 start 和 stop", "loop requires start and stop"),
                ))
            }
            "condition" => {
                for (port, code) in [
                    ("trigger", "cond_no_trigger"),
                    ("condition", "cond_no_condition"),
                ] {
                    if !incoming.contains_key(format!("{name}.{port}").as_str()) {
                        issues.push(error(
                            node,
                            code,
                            localized_format!(
                                "condition {port} 无信号来源",
                                "condition {port} has no signal source"
                            ),
                        ));
                    }
                }
            }
            "varGet" | "deviceGet" | "deviceGetSetVar" => {
                if !outputs.contains_key("output") {
                    issues.push(error(
                        node,
                        "missing_output",
                        msg("缺少 output", "Missing output"),
                    ));
                }
                if kind != "deviceGetSetVar" && !outputs.contains_key("output2") {
                    issues.push(error(
                        node,
                        "missing_output2",
                        msg("缺少 output2", "Missing output2"),
                    ));
                }
            }
            "delay" if !inputs.contains_key("input") => issues.push(error(
                node,
                "delay_wrong_input",
                msg("delay 需要 input", "delay requires input"),
            )),
            "timeRange" => {
                if outputs.contains_key("output2") {
                    issues.push(error(
                        node,
                        "tr_has_output2",
                        msg("timeRange 没有 output2", "timeRange has no output2"),
                    ));
                }
                for (port, wire) in links(node) {
                    if port == "output" && !valid_range_target(wire, &map) {
                        issues.push(error(
                            node,
                            "tr_wrong_target",
                            localized_format!("timeRange.output 只能连 condition.condition，或经 logicOr/logicAnd/logicNot 连到 condition.condition / deviceOutput.trigger，当前连到 \"{wire}\"", "timeRange.output must connect to condition.condition, or through logicOr, logicAnd or logicNot to condition.condition or deviceOutput.trigger. Current link: \"{wire}\""),
                        ));
                    }
                }
            }
            _ => (),
        }
        if matches!(kind, "varGet" | "deviceGet") {
            for (port, wire) in links(node) {
                if port == "output2"
                    && let Some((to, _)) = split(wire)
                    && map
                        .get(to)
                        .is_some_and(|v| v["type"].as_str().is_some_and(state))
                {
                    issues.push(error(
                        node,
                        "output2_to_state",
                        localized_format!(
                            "output2 不能连到状态源 {to}",
                            "output2 cannot connect to state source {to}"
                        ),
                    ));
                }
            }
        }
        if matches!(kind, "deviceInputSetVar" | "deviceGetSetVar")
            && matches!(node["props"]["dtype"].as_str(), Some("int" | "float"))
        {
            issues.push(warn(
                node,
                "var_dtype",
                msg("数值变量应使用 number", "Use number for numeric variables"),
            ));
        }
    }
    for wire in order {
        let (target, port) = split(wire).unwrap();
        let node = map[target];
        let kind = node["type"].as_str().unwrap_or_default();
        let sources = &incoming[wire];
        let source_only = state(kind) || kind == "deviceInput" || kind == "nop";
        for (source, _) in sources {
            let code = if source_only && kind != "nop" {
                "state_has_incoming"
            } else if kind == "nop" {
                "nop_has_incoming"
            } else if node["inputs"].is_object() && node["inputs"].get(port).is_none() {
                "undeclared_input"
            } else {
                continue;
            };
            issues.push(error(
                node,
                code,
                localized_format!(
                    "{source} → {wire}：没有可接收的输入端口 \"{port}\"",
                    "{source} → {wire}: no matching input port \"{port}\""
                ),
            ));
        }
        if source_only {
            continue;
        }
        if sources.len() > 1 {
            issues.push(warn(
                node,
                "multiple_incoming",
                localized_format!("{wire} 接了多条线，米家 App 可能无法编辑，请用 signalOr 汇合", "Multiple links to {wire} can prevent edits in Xiaomi Home. Combine them with signalOr."),
            ));
        }
        if kind == "statusLast" && port == "input" {
            for (source, n) in sources {
                if n["type"].as_str().is_some_and(event) {
                    issues.push(warn(
                        node,
                        "event_to_status_last",
                        localized_format!(
                            "{source} 是瞬时事件，无法保持状态",
                            "{source} is a momentary event and cannot retain state"
                        ),
                    ));
                }
            }
        }
    }
    issues.sort_by_key(|issue| issue.warning);
    issues
}
