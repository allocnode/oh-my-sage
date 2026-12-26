//! The native note representation is a sequence of Quill insert operations.
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, &'static str>;

fn push(ops: &mut Vec<Value>, text: &str, attributes: Value) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = ops.last_mut()
        && last["attributes"] == attributes
    {
        let mut s = last["insert"].take();
        if let Value::String(existing) = &mut s {
            existing.push_str(text);
        }
        last["insert"] = s;
        return;
    }
    let mut item = json!({"insert":text});
    if !attributes.is_null() {
        item["attributes"] = attributes;
    }
    ops.push(item);
}

fn ordered(line: &str) -> Option<&str> {
    let (n, body) = line.split_once(". ")?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(body)
}

pub fn from_markdown(text: &str) -> Result<Value> {
    let mut ops = vec![];
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    for raw in text.trim_end_matches('\n').split_terminator('\n') {
        if raw.trim() == ">>>" {
            return Err("reserved note terminator");
        }
        let (body, style) = if let Some(s) = raw.strip_prefix("- ") {
            (s, json!({"list":"bullet"}))
        } else if let Some(s) = ordered(raw) {
            (s, json!({"list":"ordered"}))
        } else {
            (raw, Value::Null)
        };
        let mut bold = false;
        for part in body.split("**") {
            push(
                &mut ops,
                part,
                if bold {
                    json!({"bold":true})
                } else {
                    Value::Null
                },
            );
            bold = !bold;
        }
        if !bold {
            return Err("unpaired bold marker");
        }
        push(&mut ops, "\n", style);
    }
    Ok(Value::Array(ops))
}

pub fn markdown(contents: &Value) -> Option<String> {
    let mut lines = vec![];
    let mut line = String::new();
    for op in contents.as_array()? {
        let attributes = &op["attributes"];
        let text = op["insert"].as_str()?;
        if text.contains("**") || text.contains('\r') {
            return None;
        }
        let bold = attributes["bold"] == true;
        let marker = match attributes["list"].as_str() {
            Some("bullet") => "- ",
            Some("ordered") => "1. ",
            None => "",
            _ => return None,
        };
        for (idx, part) in text.split('\n').enumerate() {
            if idx > 0 {
                if line.trim() == ">>>"
                    || (marker.is_empty() && (line.starts_with("- ") || ordered(&line).is_some()))
                {
                    return None;
                }
                lines.push(format!("{marker}{line}"));
                line.clear();
            }
            if bold && !part.is_empty() {
                if part != part.trim() {
                    return None;
                }
                line.push_str("**");
                line.push_str(part);
                line.push_str("**");
            } else {
                line.push_str(part);
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    let text = lines.join("\n");
    (from_markdown(&text).ok()?.eq(contents)).then_some(text)
}

pub fn plain(contents: &Value) -> String {
    if let Some(text) = contents.as_str() {
        return text.to_owned();
    }
    contents
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|op| op["insert"].as_str())
        .collect()
}

pub fn height(text: &str) -> usize {
    (text.trim_end_matches('\n').lines().count() * 28 + 48).max(160)
}

fn heading(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("**")?
        .strip_suffix("**")
        .filter(|s| !s.is_empty())
}

pub fn apply(original: &str, operations: &[Value]) -> Result<String> {
    let mut text = original.to_owned();
    for op in operations {
        if let Some(value) = op["set"].as_str() {
            text = value.to_owned();
            continue;
        }
        if let Some(pattern) = op["replace"].as_str() {
            if pattern.is_empty() || text.matches(pattern).count() != 1 {
                return Err("note replacement must match once");
            }
            text = text.replacen(
                pattern,
                op["with"].as_str().ok_or("missing replacement")?,
                1,
            );
            continue;
        }
        let changelog = op["changelog"].as_str();
        let item = format!(
            "- {}",
            changelog
                .or_else(|| op["append"].as_str())
                .ok_or("invalid note edit")?
        );
        let section = if changelog.is_some() {
            Some("变更")
        } else {
            op["section"].as_str().filter(|s| !s.is_empty())
        };
        let mut lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
        if let Some(title) = section {
            if let Some(i) = lines.iter().position(|s| heading(s) == Some(title)) {
                let mut at = i + 1;
                if changelog.is_none() {
                    while at < lines.len() && heading(&lines[at]).is_none() {
                        at += 1;
                    }
                    while at > i + 1 && lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                }
                lines.insert(at, item);
            } else {
                if !lines.is_empty() {
                    lines.push(String::new());
                }
                lines.push(format!("**{title}**"));
                lines.push(item);
            }
        } else {
            lines.push(item);
        }
        text = lines.join("\n");
    }
    from_markdown(&text)?;
    Ok(text)
}
