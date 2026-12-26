use serde_json::{Value, json};

use super::{
    Context, Parse,
    lex::{clock, days, duration, expression, literal, variable},
};
use crate::nodes::lookup;

fn address(s: &str, sep: &str) -> Parse<(u64, u64)> {
    let (a, b) = s.split_once(sep).ok_or("expected service and field IDs")?;
    Ok((
        a.parse().map_err(|_| "invalid service ID")?,
        b.parse().map_err(|_| "invalid field ID")?,
    ))
}

/// Like the reference parser: any operator token and an optional second value
/// for every operator. Only variable comparisons restrict the operator.
fn compare<'a>(p: &mut Value, parts: &[&'a str], is_variable: bool) -> Parse<Vec<&'a str>> {
    let [op, first, rest @ ..] = parts else {
        return Err("missing comparison");
    };
    let v1 = literal(first)?;
    let (v2, rest) = match rest {
        [second, tail @ ..] if *second != "preload" && !second.starts_with("days=") => {
            (Some(literal(second)?), tail)
        }
        _ => (None, rest),
    };
    if is_variable {
        let numeric = |v: &Value| v.as_f64().is_some_and(f64::is_finite);
        let valid = if v1.is_string() {
            *op == "="
        } else {
            numeric(&v1) && matches!(*op, "=" | "!=" | "<" | "<=" | ">" | ">=" | "between")
        };
        if !valid {
            return Err("invalid variable comparison");
        }
        if *op == "between" && !v2.as_ref().is_some_and(numeric) {
            return Err("between requires numeric bounds");
        }
    }
    p["operator"] = json!(op);
    p["v1"] = v1;
    if let Some(v2) = v2 {
        p["v2"] = v2;
    }
    Ok(rest.to_vec())
}

fn take<'a>(rest: &[&'a str], flag: &str) -> (bool, Vec<&'a str>) {
    match rest.iter().position(|s| *s == flag) {
        Some(i) => (true, [&rest[..i], &rest[i + 1..]].concat()),
        None => (false, rest.to_vec()),
    }
}

fn device(node: &mut Value, alias: &str, args: &[&str], ctx: &Context) -> Parse<()> {
    let [name, field, rest @ ..] = args else {
        return Err("missing device or field");
    };
    let did = ctx.resolve(name)?;
    if let Some(urn) = ctx.devices.get(&did).and_then(|d| d["urn"].as_str()) {
        node["cfg"]["urn"] = json!(urn);
    }
    let p = &mut node["props"];
    p["did"] = json!(did);
    if alias == "do" {
        let (siid, aiid) = address(field, ".a")?;
        let inputs = match rest {
            [] => json!([]),
            [input] => literal(input)?,
            _ => return Err("invalid action input"),
        };
        p["siid"] = json!(siid);
        p["aiid"] = json!(aiid);
        p["ins"] = inputs;
        return Ok(());
    }
    if alias == "in" && field.contains(".e") {
        let (siid, eiid) = address(field, ".e")?;
        let mut rest = rest.to_vec();
        let args = match rest.iter().position(|s| s.starts_with("args=")) {
            Some(i) => literal(&rest.remove(i)["args=".len()..])?,
            None => json!([]),
        };
        let (preload, rest) = take(&rest, "preload");
        if !rest.is_empty() {
            return Err("invalid event arguments");
        }
        if !args.is_array() {
            return Err("event arguments must be an array");
        }
        p["siid"] = json!(siid);
        p["eiid"] = json!(eiid);
        p["preload"] = json!(preload);
        p["arguments"] = args;
        return Ok(());
    }
    let (siid, piid) = address(field, "/")?;
    p["siid"] = json!(siid);
    p["piid"] = json!(piid);
    let property = ctx.property(&did, siid, piid);
    let dtype = property.and_then(|v| v["dtype"].as_str());
    match (alias, rest) {
        ("in" | "get", parts) => {
            let (preload, rest) = take(&compare(p, parts, false)?, "preload");
            if !rest.is_empty() || (alias == "get" && preload) {
                return Err("unexpected comparison argument");
            }
            if alias == "in" {
                p["preload"] = json!(preload);
            }
            p["dtype"] = json!(match dtype {
                Some("bool") => "boolean",
                Some(t) if t.starts_with("int") || t.starts_with("uint") => "int",
                Some(t) => t,
                None if p["v1"].is_boolean() => "boolean",
                None if p["v1"].is_string() => "string",
                None if p["v1"].as_f64().is_some_and(|n| n.fract() != 0.) => "float",
                None => "int",
            });
        }
        ("set", ["=", value]) if !value.starts_with('$') => p["value"] = literal(value)?,
        ("set", ["=", reference]) | ("getvar", [reference]) => {
            let (scope, id) = variable(reference, ctx)?;
            p["scope"] = json!(scope);
            p["id"] = json!(id);
            p["dtype"] = json!(match dtype {
                Some("bool") => "boolean",
                Some("string") => "string",
                _ => "number",
            });
            if alias == "set"
                && dtype != Some("bool")
                && let Some(range) = property.and_then(|prop| prop["range"].as_object())
            {
                for key in ["min", "max", "step"] {
                    if let Some(value) = range.get(key) {
                        p[key] = value.clone();
                    }
                }
            }
        }
        _ => return Err("invalid device operation"),
    }
    Ok(())
}

pub(super) fn head(id: &str, alias: &str, args: &[&str], ctx: &Context) -> Parse<Value> {
    let kind = match alias {
        "in" => "deviceInput",
        "get" => "deviceGet",
        "set" | "do" => "deviceOutput",
        "getvar" => "deviceGetSetVar",
        "vget" => "varGet",
        "vchange" => "varChange",
        "vset" => "varSetNumber",
        "sset" => "varSetString",
        "last" => "statusLast",
        "ntimes" => "onlyNTimes",
        "range" => "timeRange",
        "at" | "sunrise" | "sunset" => "alarmClock",
        _ => alias,
    };
    // Plain notes and unknown cards decode from the reference's generic
    // baseline, so its exported `+{...}` differences reproduce the card.
    let mut node = match lookup(kind) {
        Some(card) if kind != "nop" => card.template(id),
        _ if alias.starts_with(|c: char| c.is_ascii_alphabetic())
            && alias.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            json!({"id":id,"type":kind,"cfg":{"name":kind,"version":1},"props":{},"inputs":{},"outputs":{"output":[]}})
        }
        _ => return Err("unknown node kind; preserve unsupported nodes as raw JSON"),
    };
    match (alias, args) {
        ("in" | "get" | "set" | "do" | "getvar", _) => device(&mut node, alias, args, ctx)?,
        ("vset" | "sset", [reference, "=", expr]) => {
            let (scope, id) = variable(reference, ctx)?;
            node["props"] = json!({"id":id,"scope":scope,"elements":expression(expr,ctx)?});
        }
        ("vget" | "vchange", [reference, parts @ ..]) => {
            let (scope, id) = variable(reference, ctx)?;
            let p = &mut node["props"];
            p["id"] = json!(id);
            p["scope"] = json!(scope);
            let (preload, rest) = take(&compare(p, parts, true)?, "preload");
            if alias == "vget" && preload {
                return Err("vget has no preload");
            }
            if !rest.is_empty() {
                return Err("unexpected comparison argument");
            }
            if alias == "vchange" {
                p["preload"] = json!(preload);
            }
            p["varType"] = json!(if p["v1"].is_string() {
                "string"
            } else {
                "number"
            });
        }
        ("delay" | "last" | "loop", [arg]) => {
            let (ms, display) = duration(arg)?;
            node["props"][if alias == "loop" {
                "interval"
            } else {
                "timeout"
            }] = json!(ms);
            if let Some((unit, value)) = display {
                node["cfg"]["unit"] = json!(unit);
                node["cfg"]["value"] = value;
            }
        }
        ("ntimes" | "counter", [arg]) => {
            let n = arg
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("expected positive count")?;
            node["props"]["n"] = json!(n);
        }
        ("range", [span, rest @ ..]) => {
            let (start, end) = span.split_once('-').ok_or("expected time range")?;
            node["props"] = json!({"start":clock(start)?,"end":clock(end)?,"filter":days(rest)?});
        }
        ("at", [time, rest @ ..]) => {
            let mut p = clock(time)?;
            p["type"] = json!("periodicAlarm");
            p["filter"] = days(rest)?;
            node["props"] = p;
            node["cfg"]["happenType"] = json!("now");
            node["cfg"]["tempOffset"] = json!(0);
        }
        ("sunrise" | "sunset", [minutes, coords, rest @ ..]) => {
            let offset = minutes
                .parse::<i32>()
                .map_err(|_| "solar offset must be whole minutes")?;
            let (lat, lon) = coords
                .strip_prefix('@')
                .and_then(|c| c.split_once(','))
                .ok_or("invalid coordinates")?;
            let coordinate = |text: &str, limit: f64| {
                text.parse::<f64>()
                    .ok()
                    .filter(|n| n.abs() <= limit)
                    .ok_or("coordinate out of range")
            };
            node["props"] = json!({"type":"sunset","isSunset":alias=="sunset","latitude":coordinate(lat,90.)?,"longitude":coordinate(lon,180.)?,"offset":offset,"filter":days(rest)?});
            node["cfg"]["happenType"] = json!(if offset < 0 {
                "before"
            } else if offset > 0 {
                "after"
            } else {
                "now"
            });
            node["cfg"]["tempOffset"] = json!(offset.unsigned_abs());
        }
        (_, []) if alias == kind && !matches!(kind, "delay" | "loop" | "counter") => (),
        _ => return Err("unexpected node arguments"),
    }
    Ok(node)
}
