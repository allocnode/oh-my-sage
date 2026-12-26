use serde_json::{Value, json};

use super::{Context, Parse};

/// Tokens borrow the source; arrows inside quotes or JSON are just data.
pub fn tokens(input: &str) -> Parse<Vec<&str>> {
    let mut parts = vec![];
    let mut start = None;
    let mut closing = vec![];
    let (mut quoted, mut escaped) = (false, false);
    for (i, ch) in input.char_indices() {
        if !quoted && closing.is_empty() && ch.is_whitespace() {
            if let Some(from) = start.take() {
                parts.push(&input[from..i]);
            }
            continue;
        }
        start.get_or_insert(i);
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else {
            match ch {
                '"' => quoted = true,
                '[' => closing.push(']'),
                '{' => closing.push('}'),
                ']' | '}' if closing.pop() != Some(ch) => return Err("mismatched JSON delimiters"),
                _ => (),
            }
        }
    }
    if quoted || !closing.is_empty() {
        return Err("unfinished string or JSON value");
    }
    if let Some(from) = start {
        parts.push(&input[from..]);
    }
    Ok(parts)
}

pub(super) fn literal(token: &str) -> Parse<Value> {
    serde_json::from_str(token).map_err(|_| "expected a JSON literal")
}

pub(super) fn variable<'a>(token: &'a str, ctx: &'a Context) -> Parse<(&'a str, &'a str)> {
    let token = token.strip_prefix('$').ok_or("expected a variable")?;
    let (scope, id) = token.split_once('.').unwrap_or(("global", token));
    if scope.is_empty()
        || !scope
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        || id.is_empty()
        || !id.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Err("invalid variable reference");
    }
    Ok((
        if scope == "R" {
            ctx.scope.as_str()
        } else {
            scope
        },
        id,
    ))
}

/// Mirrors the reference pattern `\{\{(\$[A-Za-z0-9_.]+)\}\}`: anything else,
/// including `{{$a-b}}` or an unterminated `{{$`, stays literal text.
pub(super) fn expression(token: &str, ctx: &Context) -> Parse<Value> {
    let raw = literal(token)?;
    let text = raw.as_str().ok_or("expected a quoted expression")?;
    let mut items = vec![];
    let (mut last, mut at) = (0, 0);
    while let Some(offset) = text[at..].find("{{$") {
        let start = at + offset;
        let body = start + 3;
        let end = body
            + text[body..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
                .count();
        if end == body || !text[end..].starts_with("}}") {
            at = start + 1;
            continue;
        }
        let (scope, id) = variable(&text[start + 2..end], ctx)?;
        if start > last {
            items.push(json!({"type":"const","value":&text[last..start]}));
        }
        items.push(json!({"type":"var","id":id,"scope":scope}));
        last = end + 2;
        at = last;
    }
    if last < text.len() || items.is_empty() {
        items.push(json!({"type":"const","value":&text[last..]}));
    }
    Ok(Value::Array(items))
}

pub(super) fn duration(text: &str) -> Parse<(u64, Option<(&'static str, Value)>)> {
    for (suffix, multiplier, unit) in [
        ("ms", 1., "ms"),
        ("s", 1000., "s"),
        ("min", 60_000., "min"),
        ("h", 3_600_000., "hour"),
    ] {
        if let Some(raw) = text.strip_suffix(suffix) {
            if raw.is_empty()
                || !raw.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                || raw.starts_with('.')
                || raw.ends_with('.')
            {
                return Err("invalid duration");
            }
            let number = raw.parse::<f64>().map_err(|_| "invalid duration")?;
            let ms = (number * multiplier).round();
            if !ms.is_finite() || ms > 9_007_199_254_740_991. {
                return Err("duration out of range");
            }
            let display = if number.fract() == 0. {
                json!(number as u64)
            } else {
                json!(number)
            };
            return Ok((ms as u64, (unit != "ms").then_some((unit, display))));
        }
    }
    Err("duration must include ms, s, min or h")
}

pub(super) fn clock(value: &str) -> Parse<Value> {
    let fields: Vec<_> = value.split(':').collect();
    let [h, m, s] = fields.as_slice() else {
        return Err("expected HH:MM:SS");
    };
    if !(1..=2).contains(&h.len())
        || m.len() != 2
        || s.len() != 2
        || !fields
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("expected HH:MM:SS");
    }
    let number = |s: &str| s.parse::<u8>().map_err(|_| "invalid time");
    let (hour, minute, second) = (number(h)?, number(m)?, number(s)?);
    if hour >= 24 || minute >= 60 || second >= 60 {
        return Err("clock time out of range");
    }
    Ok(json!({"hour":hour,"minute":minute,"second":second}))
}

pub(super) fn days(tokens: &[&str]) -> Parse<Value> {
    match tokens {
        [] => Ok(json!({})),
        ["days=workday"] => Ok(json!({"inHoliday":false})),
        ["days=holiday"] => Ok(json!({"inHoliday":true})),
        [token] => {
            let day = token
                .strip_prefix("days=")
                .ok_or("expected days=")?
                .split(',')
                .map(|d| match d.as_bytes() {
                    [n @ b'0'..=b'6'] => Ok(n - b'0'),
                    _ => Err("invalid weekday"),
                })
                .collect::<Parse<Vec<_>>>()?;
            Ok(json!({"day":day}))
        }
        _ => Err("unexpected day filter"),
    }
}
