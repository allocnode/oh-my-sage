//! The TypeScript reference sorts keys by UTF-16 code unit, then constructs
//! objects. ECMAScript enumerates integer index keys first on serialization.
use std::{cmp::Ordering, collections::HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

use crate::{ContentRevision, InvalidId, LayoutRevision};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RevisionError {
    #[error("invalid saved node or position")]
    Node,
    #[error("numeric value would change in the legacy client")]
    LossyNumber,
    #[error("invalid JSON string")]
    String,
    #[error(transparent)]
    InvalidId(#[from] InvalidId),
    #[error("stale baseHash")]
    Stale,
    #[error("missing or stale baseLayoutHash")]
    Layout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Revisions {
    pub hash: ContentRevision,
    pub layout_hash: LayoutRevision,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Base {
    pub base_hash: ContentRevision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_layout_hash: Option<LayoutRevision>,
}

impl Revisions {
    pub fn check(&self, base: &Base, moving: bool) -> Result<(), RevisionError> {
        if self.hash != base.base_hash {
            return Err(RevisionError::Stale);
        }
        if base
            .base_layout_hash
            .as_ref()
            .map_or(moving, |h| h != &self.layout_hash)
        {
            return Err(RevisionError::Layout);
        }
        Ok(())
    }

    pub fn of(nodes: &[Value]) -> Result<Self, RevisionError> {
        let (content, layout) = canonical_nodes(nodes)?;
        Ok(Self {
            hash: short_hash(&content).parse()?,
            layout_hash: short_hash(&layout).parse()?,
        })
    }
}

fn short_hash(value: &str) -> String {
    let bytes = Sha256::digest(value.as_bytes());
    format!(
        "{:016x}",
        u64::from_be_bytes(bytes[..8].try_into().expect("SHA-256 length"))
    )
}

fn index(key: &str) -> Option<u32> {
    if key.len() > 10 || key.starts_with('+') || (key.starts_with('0') && key.len() != 1) {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index != u32::MAX)
}

fn js_order(a: &str, b: &str) -> Ordering {
    match (index(a), index(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.encode_utf16().cmp(b.encode_utf16()),
    }
}

// Normalize decimal notation without first rounding large mantissas to f64.
fn decimal(input: &str) -> Option<(bool, String, i64)> {
    let negative = input.starts_with('-');
    let input = input.trim_start_matches('-');
    let (mantissa, exponent) = input.split_once(['E', 'e']).unwrap_or((input, "0"));
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{integer}{fraction}");
    let digits = all.trim_start_matches('0');
    if digits.is_empty() {
        return Some((false, String::new(), 0));
    }
    let significant = digits.trim_end_matches('0');
    let scale = exponent
        .parse::<i64>()
        .ok()?
        .checked_sub(fraction.len() as i64)?
        .checked_add((digits.len() - significant.len()) as i64)?;
    Some((negative, significant.to_owned(), scale))
}

fn number(n: &Number, out: &mut String) -> Result<(), RevisionError> {
    let f = n
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or(RevisionError::LossyNumber)?;
    let mut buffer = ryu_js::Buffer::new();
    let rendered = buffer.format_finite(f);
    // JavaScript parses every literal to the nearest double, so only an
    // integer beyond 2^53 that does not survive that rounding is lossy.
    let text = n.as_str();
    if !text.contains(['.', 'e', 'E']) && decimal(text) != decimal(rendered) {
        return Err(RevisionError::LossyNumber);
    }
    out.push_str(rendered);
    Ok(())
}

fn string(s: &str, out: &mut String) -> Result<(), RevisionError> {
    out.push_str(&serde_json::to_string(s).map_err(|_| RevisionError::String)?);
    Ok(())
}

fn encode(value: &Value, out: &mut String) -> Result<(), RevisionError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => number(n, out)?,
        Value::String(s) => string(s, out)?,
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                encode(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries = map.iter().collect::<Vec<_>>();
            entries.sort_unstable_by(|a, b| js_order(a.0, b.0));
            out.push('{');
            for (i, (key, item)) in entries.into_iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                string(key, out)?;
                out.push(':');
                encode(item, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

pub fn canonical(value: &Value) -> Result<String, RevisionError> {
    let mut output = String::new();
    encode(value, &mut output)?;
    Ok(output)
}

pub fn position_key(node: &Value) -> Result<String, RevisionError> {
    let pos = &node["cfg"]["pos"];
    if pos.is_null() {
        return Ok(String::new());
    }
    if !pos.is_object() {
        return Err(RevisionError::Node);
    }
    let fields = ["x", "y", "width", "height"].map(|key| pos[key].clone());
    if fields
        .iter()
        .any(|item| !(item.is_null() || item.is_number()))
    {
        return Err(RevisionError::Node);
    }
    canonical(&Value::Array(fields.into()))
}

pub fn canonical_nodes(nodes: &[Value]) -> Result<(String, String), RevisionError> {
    let mut content = String::from("[");
    let mut layout = Vec::with_capacity(nodes.len());
    let mut seen = HashSet::new();
    for node in nodes {
        let id = node["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(RevisionError::Node)?;
        if !seen.insert(id) {
            return Err(RevisionError::Node);
        }
        layout.push((id, position_key(node)?));
        let mut logical = node.clone();
        if logical["cfg"].is_null() {
            logical["cfg"] = Value::Object(Default::default());
        }
        logical["cfg"]
            .as_object_mut()
            .ok_or(RevisionError::Node)?
            .shift_remove("pos");
        if content.len() > 1 {
            content.push(',');
        }
        encode(&logical, &mut content)?;
    }
    content.push(']');
    layout.sort_unstable_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Ok((
        content,
        serde_json::to_string(&layout).map_err(|_| RevisionError::String)?,
    ))
}
