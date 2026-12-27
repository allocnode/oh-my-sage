//! Compact rule text. Parsing resolves links after collecting the whole edit.
mod decode;
mod encode;
mod lex;
mod macros;

use crate::{
    NodeId, Scope,
    nodes::{Inputs, links, lookup},
    notes, same_value,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

pub use encode::{blocks, matching_blocks, render};
pub use lex::tokens;
use lex::{literal, variable};

type Parse<T> = Result<T, &'static str>;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {message}")]
pub struct Diagnostic {
    pub line: usize,
    pub message: &'static str,
}

#[derive(Clone)]
pub struct Context {
    pub scope: Scope,
    /// Records keyed by DID, with the original URN and normalized capabilities.
    pub devices: Map<String, Value>,
}

impl Context {
    pub fn empty(scope: Scope) -> Self {
        Self {
            scope,
            devices: Map::new(),
        }
    }

    pub fn resolve(&self, token: &str) -> Parse<String> {
        self.resolve_name(token, false)
    }

    /// Only enable aliases after replacing any hub-provided aliases with
    /// this household's validated preferences.
    pub fn resolve_name(&self, token: &str, trusted_aliases: bool) -> Parse<String> {
        let name = if token.starts_with('"') {
            serde_json::from_str::<String>(token).map_err(|_| "invalid device name")?
        } else {
            token.to_owned()
        };
        if self.devices.contains_key(&name) {
            return Ok(name);
        }
        let wanted = name.trim();
        let mut matches = self.devices.iter().filter(|(_, item)| {
            let matches_name = |s: &str| {
                !s.is_empty()
                    && (item["name"].as_str().is_some_and(|n| n.trim() == s)
                        || trusted_aliases
                            && item["aliases"].as_array().is_some_and(|aliases| {
                                aliases
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .any(|a| a.trim() == s)
                            }))
            };
            matches_name(wanted)
                || trusted_aliases
                    && wanted.split_once('/').is_some_and(|(room, candidate)| {
                        !room.trim().is_empty()
                            && item["roomName"]
                                .as_str()
                                .is_some_and(|r| r.trim() == room.trim())
                            && matches_name(candidate.trim())
                    })
        });
        match (matches.next(), matches.next()) {
            (Some((id, _)), None) => Ok(id.clone()),
            (None, _) => Ok(name),
            _ => Err("ambiguous device name; use the device ID"),
        }
    }

    fn property(&self, did: &str, siid: u64, piid: u64) -> Option<&Value> {
        self.devices.get(did)?["properties"]
            .as_array()?
            .iter()
            .find(|p| same_value(&p["siid"], &json!(siid)) && same_value(&p["piid"], &json!(piid)))
    }
}

#[derive(Default, Debug)]
pub struct Parsed {
    pub nodes: Vec<Value>,
    pub variables: Vec<Value>,
}

struct Line {
    node: Value,
    diff: Option<Value>,
    raw: bool,
    line: usize,
}

fn checked_id(id: &str) -> Parse<()> {
    NodeId::for_edit(id.to_owned())
        .map(|_| ())
        .map_err(|_| "invalid node ID")
}

fn declaration(fields: &[&str], ctx: &Context) -> Parse<Value> {
    let ["var", name, kind, text, rest @ ..] = fields else {
        return Err("invalid variable declaration");
    };
    let (scope, id) = variable(name, ctx)?;
    let value = literal(text)?;
    if !((*kind == "number" && value.is_number()) || (*kind == "string" && value.is_string())) {
        return Err("wrong initial variable type");
    }
    let mut result = json!({"id":id,"scope":scope,"type":kind,"value":value});
    match rest {
        [] => (),
        [display] => {
            let label = literal(display)?;
            if !label.is_string() {
                return Err("invalid variable name");
            }
            if label != "" {
                result["name"] = label;
            }
        }
        _ => return Err("unexpected variable field"),
    }
    Ok(result)
}

/// A quoted JSON string or a bare token; bare tokens must not look like JSON.
fn raw_id(token: &str) -> Parse<String> {
    let id = if token.starts_with('"') {
        serde_json::from_str::<String>(token).map_err(|_| "invalid raw node ID")?
    } else if token.contains(['"', '[', ']', '{', '}']) {
        return Err("invalid raw node ID");
    } else {
        token.to_owned()
    };
    id.parse::<NodeId>().map_err(|_| "invalid raw node ID")?;
    Ok(id)
}

fn edit_id(token: &str, saved: &HashSet<&str>) -> Parse<String> {
    if NodeId::valid_new(token) {
        return Ok(token.to_owned());
    }
    let id = raw_id(token)?;
    if !saved.contains(id.as_str()) {
        return Err("only saved nodes may use a legacy ID");
    }
    Ok(id)
}

fn output_ports(node: &mut Value, body: &str) -> Parse<()> {
    let kind = node["type"].as_str().ok_or("missing node type")?.to_owned();
    let defaults = lookup(&kind).map_or(&["output"][..], |card| card.outputs);
    let mut seen = HashSet::new();
    for (index, part) in body.split('|').enumerate() {
        let (port, targets) = if let Some((name, targets)) = part.trim().split_once(':') {
            checked_id(name)?;
            (name.to_owned(), targets)
        } else if kind == "modeSwitch" {
            (format!("output{index}"), part)
        } else {
            (
                defaults
                    .get(index)
                    .ok_or("unknown output port")?
                    .to_string(),
                part,
            )
        };
        if !seen.insert(port.clone()) {
            return Err("duplicate output port");
        }
        node["outputs"][port] = Value::Array(
            targets
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|target| json!(target))
                .collect(),
        );
    }
    Ok(())
}

fn parse_line(fields: &[&str], ctx: &Context, line: usize, saved: &HashSet<&str>) -> Parse<Line> {
    let cut = fields
        .iter()
        .position(|t| *t == "->")
        .unwrap_or(fields.len());
    let [id, kind, args @ ..] = &fields[..cut] else {
        return Err("expected node ID and type");
    };
    if *kind == "raw" {
        if fields.len() != 3 || cut != 3 {
            return Err("raw requires one object with embedded links");
        }
        let id = raw_id(id)?;
        let mut node = literal(args[0])?;
        if !node["type"].is_string()
            || node
                .get("id")
                .is_some_and(|v| v.as_str() != Some(id.as_str()))
        {
            return Err("invalid raw card");
        }
        node["id"] = json!(id);
        return Ok(Line {
            node,
            diff: None,
            raw: true,
            line,
        });
    }
    let id = edit_id(id, saved)?;
    let (args, diff) = match args.split_last() {
        Some((last, rest)) if last.starts_with("+{") => (rest, Some(literal(&last[1..])?)),
        _ => (args, None),
    };
    let mut node = decode::head(&id, kind, args, ctx)?;
    if cut < fields.len() {
        output_ports(&mut node, &fields[cut + 1..].join(" "))?;
    }
    Ok(Line {
        node,
        diff,
        raw: false,
        line,
    })
}

fn apply_diff(node: &mut Value, diff: &Value) -> Parse<()> {
    let fields = diff.as_object().ok_or("invalid difference")?;
    for (section, changes) in fields {
        if section == "ports" {
            let mut ports = Map::new();
            for port in changes.as_array().ok_or("invalid port list")? {
                let key = port.as_str().ok_or("invalid port")?;
                if ports
                    .insert(
                        key.to_owned(),
                        node["outputs"]
                            .get(key)
                            .cloned()
                            .unwrap_or_else(|| json!([])),
                    )
                    .is_some()
                {
                    return Err("duplicate port");
                }
            }
            node["outputs"] = Value::Object(ports);
        } else if matches!(section.as_str(), "cfg" | "props" | "inputs") {
            let map = node[section].as_object_mut().ok_or("invalid field map")?;
            for (key, v) in changes.as_object().ok_or("invalid difference section")? {
                if v.is_null() {
                    map.shift_remove(key);
                } else {
                    map.insert(key.clone(), v.clone());
                }
            }
        } else {
            return Err("unsupported difference section");
        }
    }
    Ok(())
}

// 导出时每张卡片都要回读校验。整图共用一次索引，避免逐行扫描所有连线。
#[derive(Default)]
struct Targets {
    kinds: HashMap<String, String>,
    counts: HashMap<String, usize>,
}

impl Targets {
    fn build(parsed: &[Line], existing: &[Value]) -> Result<Self, Diagnostic> {
        let mut index = Self::default();
        for item in parsed {
            let id = item.node["id"].as_str().unwrap();
            if index.kinds.contains_key(id) {
                return Err(Diagnostic {
                    line: item.line,
                    message: "duplicate node ID",
                });
            }
            index.add(&item.node);
        }
        for node in existing {
            if node["id"]
                .as_str()
                .is_some_and(|id| !index.kinds.contains_key(id))
            {
                index.add(node);
            }
        }
        Ok(index)
    }

    fn add(&mut self, node: &Value) {
        if let (Some(id), Some(kind)) = (node["id"].as_str(), node["type"].as_str()) {
            self.kinds.insert(id.to_owned(), kind.to_owned());
        }
        // 编号输入必须显式指定，解析隐式端口前就能统计最大下标。
        for (_, target) in links(node) {
            if let Some((id, port)) = target.rsplit_once('.')
                && let Some(digits) = port
                    .strip_prefix("input")
                    .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                && let Ok(index) = digits.parse::<usize>()
            {
                let max = self.counts.entry(id.to_owned()).or_insert(1);
                *max = (*max).max(index);
            }
        }
    }
}

enum Neighbors<'a> {
    Existing(&'a [Value]),
    Replace(&'a [Value]),
    Export(&'a Targets),
}

fn resolve_targets(parsed: &mut [Line], neighbors: Neighbors<'_>) -> Result<(), Diagnostic> {
    let built;
    let Targets { kinds, counts } = match neighbors {
        Neighbors::Existing(nodes) => {
            built = Targets::build(parsed, nodes)?;
            &built
        }
        Neighbors::Replace(_) => {
            built = Targets::build(parsed, &[])?;
            &built
        }
        Neighbors::Export(index) => index,
    };
    for item in parsed.iter_mut().filter(|line| !line.raw) {
        let fail = |message| Diagnostic {
            line: item.line,
            message,
        };
        for targets in item.node["outputs"].as_object_mut().unwrap().values_mut() {
            for target in targets.as_array_mut().unwrap() {
                let text = target.as_str().ok_or_else(|| fail("invalid wire"))?;
                let (id, port) = text
                    .rsplit_once('.')
                    .map_or((text, None), |(id, port)| (id, Some(port)));
                let kind = kinds.get(id).ok_or_else(|| fail("unknown wire target"))?;
                if let Some(port) = port {
                    if kinds.contains_key(text) {
                        return Err(fail("ambiguous wire target; use raw JSON to preserve it"));
                    }
                    if port.is_empty() {
                        return Err(fail("invalid target port"));
                    }
                } else {
                    let port = lookup(kind)
                        .and_then(|card| card.primary())
                        .ok_or_else(|| fail("target requires an explicit port"))?;
                    let explicit = format!("{id}.{port}");
                    if kinds.contains_key(&explicit) {
                        return Err(fail("ambiguous wire target; use raw JSON to preserve it"));
                    }
                    *target = json!(explicit);
                }
            }
        }
    }
    for item in parsed {
        let fail = |message| Diagnostic {
            line: item.line,
            message,
        };
        if !item.raw
            && lookup(item.node["type"].as_str().unwrap())
                .is_some_and(|card| card.inputs == Inputs::Numbered)
        {
            let last = *counts.get(item.node["id"].as_str().unwrap()).unwrap_or(&1);
            if last > 4095 {
                return Err(fail("input port index exceeds limit"));
            }
            for index in 2..=last {
                item.node["inputs"][format!("input{index}")] = Value::Null;
            }
        }
        if let Some(diff) = &item.diff {
            apply_diff(&mut item.node, diff).map_err(fail)?;
        }
        let p = &item.node["props"];
        if matches!(
            item.node["type"].as_str(),
            Some("eventSequence" | "statusLast")
        ) && p["timeout"].as_f64().is_some_and(|n| n <= 0.)
        {
            return Err(fail("positive timeout required"));
        }
        if item.node["type"] == "alarmClock"
            && p["type"] == "sunset"
            && p["offset"]
                .as_f64()
                .is_none_or(|n| !n.is_finite() || n.fract() != 0.)
        {
            return Err(fail("solar offset must be whole minutes"));
        }
    }
    Ok(())
}

pub fn parse(text: &str, ctx: &Context, existing: &[Value]) -> Result<Parsed, Diagnostic> {
    parse_with_boundary(text, ctx, Neighbors::Existing(existing), None)
}

/// 整图替换可以引用原来的旧 ID，但不能把本次已删除的卡片当作连线目标。
pub fn replacement(text: &str, ctx: &Context, before: &[Value]) -> Result<Parsed, Diagnostic> {
    parse_with_boundary(text, ctx, Neighbors::Replace(before), None)
}

fn parse_with_boundary(
    text: &str,
    ctx: &Context,
    neighbors: Neighbors<'_>,
    split: Option<usize>,
) -> Result<Parsed, Diagnostic> {
    let saved: HashSet<_> = match neighbors {
        Neighbors::Existing(nodes) | Neighbors::Replace(nodes) => {
            nodes.iter().filter_map(|n| n["id"].as_str()).collect()
        }
        Neighbors::Export(_) => HashSet::new(),
    };
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = normalized.lines().enumerate();
    let mut entries = vec![];
    let mut variables = vec![];
    let mut declared = HashSet::new();
    while let Some((index, raw)) = lines.next() {
        let line = index + 1;
        let fail = |message| Diagnostic { line, message };
        let text = raw.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if let Some(header) = text.strip_prefix("<<<") {
            let fields = tokens(header.trim()).map_err(fail)?;
            let (id, diff) = match fields.as_slice() {
                [id] => (*id, None),
                [id, delta] if delta.starts_with("+{") => {
                    (*id, Some(literal(&delta[1..]).map_err(fail)?))
                }
                _ => return Err(fail("invalid note header")),
            };
            let id = edit_id(id, &saved).map_err(fail)?;
            if diff
                .as_ref()
                .is_some_and(|d| d["cfg"].get("contents").is_some())
            {
                return Err(fail("note differences cannot replace the body"));
            }
            let mut body = Vec::new();
            loop {
                let (_, part) = lines
                    .next()
                    .ok_or_else(|| fail("missing note terminator"))?;
                if split
                    .is_some_and(|boundary| line <= boundary && index + body.len() + 2 > boundary)
                {
                    return Err(fail("note crosses edit boundary"));
                }
                if part.trim() == ">>>" {
                    break;
                }
                body.push(part);
            }
            let mut node = lookup("nop").unwrap().template(&id);
            node["cfg"]["contents"] = notes::from_markdown(&body.join("\n")).map_err(fail)?;
            entries.push(Line {
                node,
                diff,
                raw: false,
                line,
            });
            continue;
        }
        let fields = tokens(text).map_err(fail)?;
        let mut push_var = |v: Value| {
            if !declared.insert((v["scope"].to_string(), v["id"].to_string())) {
                return Err(fail("duplicate variable declaration"));
            }
            variables.push(v);
            Ok(())
        };
        if fields.first() == Some(&"var") && fields.get(1).is_some_and(|v| v.starts_with('$')) {
            push_var(declaration(&fields, ctx).map_err(fail)?)?;
        } else if text.starts_with('@') {
            let (expanded, variable) = macros::expand(&fields, ctx).map_err(fail)?;
            if let Some(v) = variable {
                push_var(v)?;
            }
            for part in expanded {
                entries.push(
                    parse_line(&tokens(&part).map_err(fail)?, ctx, line, &saved).map_err(fail)?,
                );
            }
        } else {
            entries.push(parse_line(&fields, ctx, line, &saved).map_err(fail)?);
        }
    }
    if let Some(last_add) = split {
        for item in &entries {
            let id = item.node["id"].as_str().unwrap();
            let exists = saved.contains(id);
            if !exists && !NodeId::valid_new(id) {
                return Err(Diagnostic {
                    line: item.line,
                    message: "only saved nodes may use a legacy ID",
                });
            }
            if exists == (item.line <= last_add) {
                return Err(Diagnostic {
                    line: item.line,
                    message: if exists {
                        "added ID already exists"
                    } else {
                        "replacement ID not found"
                    },
                });
            }
        }
    }
    resolve_targets(&mut entries, neighbors)?;
    Ok(Parsed {
        nodes: entries.into_iter().map(|item| item.node).collect(),
        variables,
    })
}

/// Resolve both halves of a patch in one pass. The pre-existing IDs control
/// whether a line can add or replace a card; a macro may generate several.
pub fn combined(
    add: &str,
    replace: &str,
    ctx: &Context,
    existing: &[Value],
) -> Result<Parsed, Diagnostic> {
    let normalize = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    let (add, replace) = (normalize(add), normalize(replace));
    let boundary = add.split('\n').count();
    parse_with_boundary(
        &format!("{add}\n{replace}"),
        ctx,
        Neighbors::Existing(existing),
        Some(boundary),
    )
}

pub fn device_tokens(text: &str) -> Vec<String> {
    let mut devices = vec![];
    let mut in_note = false;
    for line in text.lines().map(str::trim) {
        if in_note {
            in_note = line != ">>>";
            continue;
        }
        if line.starts_with("<<<") {
            in_note = true;
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Ok(fields) = tokens(line) else {
            continue;
        };
        if let [kind, alias, token, ..] = fields.as_slice()
            && (*kind == "@tts" || matches!(*alias, "in" | "get" | "set" | "do" | "getvar"))
        {
            let name = serde_json::from_str::<String>(token).unwrap_or_else(|_| token.to_string());
            if !devices.contains(&name) {
                devices.push(name);
            }
        }
    }
    devices
}

mod capability;
pub use capability::{capability_aliases, capability_matches};
