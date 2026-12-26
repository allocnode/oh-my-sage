use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::{Context, Diagnostic, Neighbors, Parse, Targets, parse, parse_with_boundary};
use crate::{NodeId, nodes::lookup, notes, revision::canonical};

fn logical(node: &Value) -> Value {
    let mut copy = node.clone();
    if let Some(map) = copy.get_mut("cfg").and_then(Value::as_object_mut) {
        map.shift_remove("pos");
    }
    copy
}

fn lossless(original: &Value, decoded: &Value) -> bool {
    let (Ok(expected), Ok(actual)) = (canonical(original), canonical(decoded)) else {
        return false;
    };
    expected == actual
        && ["inputs", "outputs"].iter().all(|key| {
            match (original[key].as_object(), decoded[key].as_object()) {
                (Some(a), Some(b)) => a.keys().eq(b.keys()),
                (None, None) => true,
                _ => false,
            }
        })
}

fn variable(value: &Value, ctx: &Context) -> Option<String> {
    let id = value["id"].as_str()?;
    Some(match value["scope"].as_str()? {
        "global" => format!("${id}"),
        scope if scope == ctx.scope.as_str() => format!("$R.{id}"),
        scope => format!("${scope}.{id}"),
    })
}

fn expression(items: &Value, ctx: &Context) -> Option<String> {
    let mut value = String::new();
    for element in items.as_array()? {
        match element["type"].as_str()? {
            "const" => value.push_str(element["value"].as_str()?),
            "var" => value.push_str(&format!("{{{{{}}}}}", variable(element, ctx)?)),
            _ => return None,
        }
    }
    Some(json!(value).to_string())
}

fn format_clock(time: &Value) -> Option<String> {
    Some(format!(
        "{:02}:{:02}:{:02}",
        time["hour"].as_u64()?,
        time["minute"].as_u64()?,
        time["second"].as_u64()?
    ))
}

fn days(filter: &Value) -> Option<String> {
    let map = filter.as_object()?;
    if map.is_empty() {
        return Some(String::new());
    }
    if map.len() != 1 {
        return None;
    }
    if let Some(holiday) = filter["inHoliday"].as_bool() {
        return Some(
            if holiday {
                " days=holiday"
            } else {
                " days=workday"
            }
            .to_owned(),
        );
    }
    Some(format!(
        " days={}",
        filter["day"]
            .as_array()?
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(",")
    ))
}

fn head(node: &Value, ctx: &Context) -> Option<String> {
    let kind = node["type"].as_str()?;
    let p = &node["props"];
    let cfg = &node["cfg"];
    let preload = if p["preload"] == true && matches!(kind, "deviceInput" | "varChange") {
        " preload"
    } else {
        ""
    };
    let did = || {
        p["did"].as_str().map(|id| {
            if id.chars().any(char::is_whitespace) {
                json!(id).to_string()
            } else {
                id.to_owned()
            }
        })
    };
    let comparison = || {
        Some(format!(
            "{} {}{}",
            p["operator"].as_str()?,
            p.get("v1")?,
            p.get("v2").map(|v| format!(" {v}")).unwrap_or_default()
        ))
    };
    let text = match kind {
        "nop" => return None,
        "deviceInput" if p["eiid"].is_number() => {
            let args = if p["arguments"].as_array().is_some_and(|a| !a.is_empty()) {
                format!(" args={}", p["arguments"])
            } else {
                String::new()
            };
            format!("in {} {}.e{}{args}{preload}", did()?, p["siid"], p["eiid"])
        }
        "deviceInput" | "deviceGet" => format!(
            "{} {} {}/{} {}{preload}",
            if kind == "deviceInput" { "in" } else { "get" },
            did()?,
            p["siid"],
            p["piid"],
            comparison()?
        ),
        "deviceOutput" if p["aiid"].is_number() => format!(
            "do {} {}.a{} {}",
            did()?,
            p["siid"],
            p["aiid"],
            p.get("ins").cloned().unwrap_or_else(|| json!([]))
        ),
        "deviceOutput" => format!(
            "set {} {}/{} = {}",
            did()?,
            p["siid"],
            p["piid"],
            variable(p, ctx).or_else(|| p.get("value").map(Value::to_string))?
        ),
        "deviceGetSetVar" => format!(
            "getvar {} {}/{} {}",
            did()?,
            p["siid"],
            p["piid"],
            variable(p, ctx)?
        ),
        "varGet" | "varChange" => format!(
            "{} {} {}{preload}",
            if kind == "varGet" { "vget" } else { "vchange" },
            variable(p, ctx)?,
            comparison()?
        ),
        "varSetNumber" | "varSetString" => format!(
            "{} {} = {}",
            if kind == "varSetNumber" {
                "vset"
            } else {
                "sset"
            },
            variable(p, ctx)?,
            expression(&p["elements"], ctx)?
        ),
        "delay" | "loop" | "statusLast" => {
            let alias = if kind == "statusLast" { "last" } else { kind };
            let millis = p[if kind == "loop" {
                "interval"
            } else {
                "timeout"
            }]
            .as_u64()?;
            let unit = match cfg["unit"].as_str() {
                Some("hour") => "h",
                Some(unit) => unit,
                None => "",
            };
            let value = format!("{}{unit}", cfg["value"]);
            let duration = if super::lex::duration(&value).is_ok_and(|(n, _)| n == millis) {
                value
            } else {
                format!("{millis}ms")
            };
            format!("{alias} {duration}")
        }
        "counter" | "onlyNTimes" => format!(
            "{} {}",
            if kind == "onlyNTimes" {
                "ntimes"
            } else {
                "counter"
            },
            p["n"]
        ),
        "timeRange" => format!(
            "range {}-{}{}",
            format_clock(&p["start"])?,
            format_clock(&p["end"])?,
            days(&p["filter"])?
        ),
        "alarmClock" if p["type"] == "periodicAlarm" => {
            format!("at {}{}", format_clock(p)?, days(&p["filter"])?)
        }
        "alarmClock" if p["type"] == "sunset" => format!(
            "{} {:+} @{},{}{}",
            if p["isSunset"] == false {
                "sunrise"
            } else {
                "sunset"
            },
            p["offset"].as_i64()?,
            p["latitude"],
            p["longitude"],
            days(&p["filter"])?
        ),
        _ => lookup(kind)?.name.to_owned(),
    };
    Some(format!("{} {text}", node["id"].as_str()?))
}

fn outputs(node: &Value, types: &HashMap<String, String>) -> Option<String> {
    let card = lookup(node["type"].as_str()?)?;
    let outputs = node["outputs"].as_object()?;
    let mut names: Vec<_> = card.outputs.iter().map(|s| s.to_string()).collect();
    if card.name == "modeSwitch" {
        while outputs.contains_key(&format!("output{}", names.len())) {
            names.push(format!("output{}", names.len()));
        }
    }
    let targets = |field: &Value| -> Option<String> {
        let mut list = vec![];
        for entry in field.as_array()? {
            let wire = entry.as_str()?;
            let (id, port) = wire.rsplit_once('.')?;
            let implicit = types
                .get(id)
                .and_then(|t| lookup(t))
                .and_then(|c| c.primary());
            list.push(if implicit == Some(port) && !id.contains('.') {
                id.to_owned()
            } else {
                wire.to_owned()
            });
        }
        Some(list.join(", "))
    };
    let mut parts = vec![];
    for name in &names {
        parts.push(if let Some(v) = outputs.get(name) {
            targets(v)?
        } else {
            String::new()
        });
    }
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    for (name, links) in outputs {
        if names.contains(name) {
            continue;
        }
        let body = targets(links)?;
        if !body.is_empty() {
            parts.push(format!("{name}: {body}"));
        }
    }
    Some(if parts.is_empty() {
        String::new()
    } else {
        format!(" -> {}", parts.join(" | "))
    })
}

fn delta(base: &Value, desired: &Value) -> Option<String> {
    let mut changes = Map::new();
    for key in ["props", "cfg", "inputs"] {
        let old = base[key].as_object()?;
        let new = desired[key].as_object()?;
        let mut diff = Map::new();
        for (k, v) in new {
            if old.get(k) != Some(v) {
                if v.is_null() || (key == "cfg" && k == "contents") {
                    return None;
                }
                diff.insert(k.clone(), v.clone());
            }
        }
        for k in old.keys() {
            if !new.contains_key(k) {
                diff.insert(k.clone(), Value::Null);
            }
        }
        if !diff.is_empty() {
            changes.insert(key.into(), Value::Object(diff));
        }
    }
    let ports = desired["outputs"].as_object()?;
    if !base["outputs"].as_object()?.keys().eq(ports.keys()) {
        changes.insert("ports".into(), json!(ports.keys().collect::<Vec<_>>()));
    }
    Some(if changes.is_empty() {
        String::new()
    } else {
        format!(" +{}", Value::Object(changes))
    })
}

fn shorthand(node: &Value, ctx: &Context, index: &Targets) -> Option<String> {
    let (begin, end) = if node["type"] == "nop" {
        let md = notes::markdown(&node["cfg"]["contents"])?;
        (
            format!("<<< {}", node["id"].as_str()?),
            format!("\n{md}\n>>>"),
        )
    } else {
        (head(node, ctx)?, outputs(node, &index.kinds)?)
    };
    let original = logical(node);
    let decode = |line: &str| {
        let mut decoded = parse_with_boundary(line, ctx, Neighbors::Export(index), None).ok()?;
        if decoded.nodes.len() != 1 || !decoded.variables.is_empty() {
            return None;
        }
        decoded.nodes.pop()
    };
    let baseline = decode(&format!("{begin}{end}"))?;
    let suffix = delta(&baseline, &original)?;
    let line = format!("{begin}{suffix}{end}");
    let decoded = if suffix.is_empty() {
        baseline
    } else {
        decode(&line)?
    };
    if !lossless(&original, &decoded) {
        return None;
    }
    Some(line)
}

fn raw(node: &Value) -> Parse<String> {
    let mut object = logical(node);
    let id = object
        .as_object_mut()
        .ok_or("invalid card")?
        .shift_remove("id")
        .ok_or("missing ID")?;
    let id = id.as_str().ok_or("invalid ID")?;
    if id.parse::<NodeId>().is_err() {
        return Err("unrepresentable node ID");
    }
    if !object["type"].is_string() {
        return Err("unrepresentable node type");
    }
    if id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        Ok(format!("{id} raw {object}"))
    } else {
        Ok(format!("{} raw {object}", json!(id)))
    }
}

pub fn blocks(nodes: &[Value], ctx: &Context) -> Result<Vec<String>, Diagnostic> {
    matching_blocks(nodes, ctx, |_| true)
}

/// Select before rendering. Preserve full graph context for links and keep
/// original line numbers for diagnostics even when a query selects one card.
pub fn matching_blocks(
    nodes: &[Value],
    ctx: &Context,
    select: impl Fn(&Value) -> bool,
) -> Result<Vec<String>, Diagnostic> {
    let mut selected = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| select(node))
        .peekable();
    if selected.peek().is_none() {
        return Ok(vec![]);
    }
    let index = Targets::build(&[], nodes)?;
    selected
        .map(|(i, node)| {
            if let Some(line) = shorthand(node, ctx, &index) {
                return Ok(line);
            }
            raw(node).map_err(|message| Diagnostic {
                line: i + 1,
                message,
            })
        })
        .collect()
}

pub fn render(nodes: &[Value], ctx: &Context) -> Result<String, Diagnostic> {
    let text = blocks(nodes, ctx)?.join("\n");
    let checked = parse(&text, ctx, &[])?;
    if checked.nodes.len() != nodes.len() {
        return Err(Diagnostic {
            line: 1,
            message: "card count changed on export",
        });
    }
    for (index, (original, decoded)) in nodes.iter().zip(&checked.nodes).enumerate() {
        if !lossless(&logical(original), decoded) {
            return Err(Diagnostic {
                line: index + 1,
                message: "card cannot be represented without loss",
            });
        }
    }
    Ok(text)
}
