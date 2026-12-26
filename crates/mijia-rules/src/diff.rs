use crate::localized_format;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

use crate::{
    NodeId,
    model::ModelError,
    nodes::{WireIndex, lookup},
    notes,
    revision::{canonical, position_key},
};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub moved: Vec<String>,
    pub reordered: bool,
    pub note_changed: bool,
    pub warnings: Vec<String>,
}

fn id(node: &Value) -> Result<&str, ModelError> {
    node["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(ModelError::Incomplete("node ID"))
}

fn index(nodes: &[Value]) -> Result<HashMap<&str, &Value>, ModelError> {
    let mut seen = HashMap::new();
    for node in nodes {
        if seen.insert(id(node)?, node).is_some() {
            return Err(ModelError::Conflict("duplicate node ID"));
        }
    }
    Ok(seen)
}

fn logic(node: &Value) -> Result<String, ModelError> {
    let mut copy = node.clone();
    if let Some(cfg) = copy.get_mut("cfg").and_then(Value::as_object_mut) {
        cfg.shift_remove("pos");
    }
    Ok(canonical(&copy)?)
}

pub fn carry(before: &[Value], after: &mut [Value]) -> Result<(), ModelError> {
    let previous = index(before)?;
    for node in after {
        let Some(old) = previous.get(id(node)?) else {
            continue;
        };
        let same_type = node["type"] == old["type"];
        let note = node["type"] == "nop";
        let Some(cfg) = node.get_mut("cfg").and_then(Value::as_object_mut) else {
            return Err(ModelError::Incomplete("cfg"));
        };
        for key in ["pos", "simplified"] {
            if (key == "pos" || same_type)
                && !cfg.contains_key(key)
                && let Some(value) = old["cfg"].get(key)
            {
                cfg.insert(key.into(), value.clone());
            }
        }
        // 整卡替换只给出 x、y 时，也要保留已测量的尺寸和网关扩展字段。
        if let Some(previous) = old["cfg"]["pos"].as_object()
            && let Some(pos) = cfg.get_mut("pos").and_then(Value::as_object_mut)
        {
            for (key, value) in previous {
                if !pos.contains_key(key) {
                    pos.insert(key.clone(), value.clone());
                }
            }
        }
        if note
            && cfg.get("contents") != old["cfg"].get("contents")
            && let Some(md) = cfg.get("contents").and_then(notes::markdown)
            && let Some(pos) = cfg.get_mut("pos").and_then(Value::as_object_mut)
        {
            pos.insert("height".into(), json!(notes::height(&md)));
        }
    }
    Ok(())
}

/// Apply one atomic patch to a private candidate. Replacements retain the
/// original order. A removal also removes all links to that node.
pub fn patch(
    before: &[Value],
    upsert: Vec<Value>,
    merge: &[Value],
    remove: &[String],
) -> Result<Vec<Value>, ModelError> {
    let removed: HashSet<_> = remove.iter().map(String::as_str).collect();
    if removed.len() != remove.len() {
        return Err(ModelError::Conflict("unknown or duplicate removal"));
    }
    let mut seen = HashSet::new();
    for node in upsert.iter().chain(merge) {
        let key = id(node)?;
        if removed.contains(key) || !seen.insert(key) {
            return Err(ModelError::Conflict("duplicate edit ID"));
        }
    }
    // 保留旧顺序，用原卡片的 ID 建立索引，批量修改无需逐项全表查找。
    let mut next = Vec::with_capacity(before.len());
    let mut offsets = HashMap::with_capacity(before.len());
    for node in before {
        let key = id(node)?;
        if offsets.insert(key, next.len()).is_some() {
            return Err(ModelError::Conflict("duplicate node ID"));
        }
        if !removed.contains(key) {
            next.push(node.clone());
        }
    }
    for key in &removed {
        if offsets.remove(key).is_none() {
            return Err(ModelError::Conflict("unknown or duplicate removal"));
        }
    }
    if !remove.is_empty() {
        let wires = WireIndex::new(before);
        for node in &mut next {
            if let Some(ports) = node.get_mut("outputs").and_then(Value::as_object_mut) {
                for targets in ports.values_mut().filter_map(Value::as_array_mut) {
                    let mut ambiguous = false;
                    targets.retain(|value| {
                        value.as_str().is_none_or(|wire| {
                            if let Some(dest) = wires.destination(wire) {
                                !removed.contains(dest)
                            } else {
                                ambiguous = true;
                                true
                            }
                        })
                    });
                    if ambiguous {
                        return Err(ModelError::Conflict("ambiguous wire target"));
                    }
                }
            }
        }
    }
    for mut node in upsert {
        let key = id(&node)?;
        if let Some(&offset) = offsets.get(key) {
            let old = &mut next[offset];
            if node["type"] != old["type"] {
                return Err(ModelError::Conflict("cannot change node type in patch"));
            }
            if let Some(current) = old["cfg"].get("pos")
                && node["cfg"].get("pos").is_none()
                && node["cfg"].is_object()
            {
                node["cfg"]["pos"] = current.clone();
            }
            *old = node;
        } else {
            NodeId::for_edit(key.to_owned())?;
            next.push(node);
        }
    }
    for change in merge {
        let key = id(change)?;
        let offset = offsets
            .get(key)
            .ok_or(ModelError::Incomplete("unknown merge ID"))?;
        let node = &mut next[*offset];
        if lookup(node["type"].as_str().unwrap_or_default()).is_none() {
            return Err(ModelError::Unsupported(key.into()));
        }
        for name in ["inputs", "outputs", "props", "cfg"] {
            let Some(fields) = change.get(name) else {
                continue;
            };
            let fields = fields
                .as_object()
                .ok_or(ModelError::Incomplete("invalid merge"))?;
            let destination = node[name]
                .as_object_mut()
                .ok_or(ModelError::Incomplete("missing merge fields"))?;
            for (field, value) in fields {
                if name == "outputs" && !value.is_array() {
                    return Err(ModelError::Incomplete("output links"));
                }
                if value.is_null() {
                    destination.shift_remove(field);
                } else if name == "cfg"
                    && field == "pos"
                    && let Some(current) = destination.get_mut(field).and_then(Value::as_object_mut)
                {
                    current.extend(
                        value
                            .as_object()
                            .ok_or(ModelError::Incomplete("position"))?
                            .clone(),
                    );
                } else {
                    destination.insert(field.clone(), value.clone());
                }
            }
        }
    }
    Ok(next)
}

pub fn note(
    nodes: &mut Vec<Value>,
    note_id: Option<&str>,
    operations: &[Value],
) -> Result<(), ModelError> {
    let selected = nodes
        .iter()
        .position(|n| note_id.map_or(n["type"] == "nop", |id| n["id"] == id));
    let index = if let Some(index) = selected {
        index
    } else {
        let id = note_id.unwrap_or("note1");
        NodeId::for_edit(id.to_owned())?;
        if nodes.iter().any(|node| node["id"] == id) {
            return Err(ModelError::Conflict("note ID is in use"));
        }
        nodes.push(lookup("nop").unwrap().template(id));
        nodes.len() - 1
    };
    let node = &mut nodes[index];
    if node["type"] != "nop" {
        return Err(ModelError::Conflict("not a note"));
    }
    let old = notes::markdown(&node["cfg"]["contents"]).ok_or(ModelError::Incomplete(
        "use raw notes to preserve formatting",
    ))?;
    let md = notes::apply(&old, operations).map_err(ModelError::Conflict)?;
    node["cfg"]["contents"] = notes::from_markdown(&md).map_err(ModelError::Conflict)?;
    Ok(())
}

impl Changes {
    pub fn between(before: &[Value], after: &[Value]) -> Result<Self, ModelError> {
        let prior = index(before)?;
        let next = index(after)?;
        let mut changes = Self::default();
        for node in after {
            let name = id(node)?;
            let Some(previous) = prior.get(name) else {
                changes.added.push(name.into());
                changes.note_changed |= node["type"] == "nop";
                continue;
            };
            if logic(node)? != logic(previous)? {
                changes.changed.push(name.into());
                changes.note_changed |= node["type"] == "nop" || previous["type"] == "nop";
                if matches!(node["type"].as_str(), Some("timeRange" | "alarmClock"))
                    && node["props"].get("filter") != previous["props"].get("filter")
                {
                    changes.warnings.push(localized_format!(
                        "{name} 的日期过滤从 {} 改为 {}",
                        "Date filter for {name} changed from {} to {}",
                        previous["props"]["filter"],
                        node["props"]["filter"]
                    ));
                }
            }
            if position_key(node)? != position_key(previous)? {
                changes.moved.push(name.into());
            }
        }
        for node in before {
            let name = id(node)?;
            if !next.contains_key(name) {
                changes.removed.push(name.to_owned());
                changes.note_changed |= node["type"] == "nop";
            }
        }
        changes.moved.sort();
        changes.reordered = changes.added.is_empty()
            && changes.removed.is_empty()
            && before.iter().zip(after).any(|(a, b)| a["id"] != b["id"]);
        Ok(changes)
    }

    pub fn any(&self) -> bool {
        self.reordered
            || !(self.added.is_empty()
                && self.changed.is_empty()
                && self.moved.is_empty()
                && self.removed.is_empty())
    }

    pub fn conflicts(&self, overlaps: &[[String; 2]], placed: &[String]) -> bool {
        let touched: HashSet<_> = self.moved.iter().chain(placed).chain(&self.added).collect();
        overlaps.iter().flatten().any(|id| touched.contains(id))
    }
}
