use super::{
    Context, Parse, checked_id,
    lex::{duration, literal, variable},
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) fn expand(fields: &[&str], ctx: &Context) -> Parse<(Vec<String>, Option<Value>)> {
    let cut = fields
        .iter()
        .position(|s| *s == "->")
        .unwrap_or(fields.len());
    let [name, p, target, args @ ..] = &fields[..cut] else {
        return Err("macro requires a prefix and target");
    };
    checked_id(p)?;
    let after = fields.get(cut + 1..).unwrap_or_default().join(" ");
    let mut options = HashMap::new();
    for arg in args {
        let (key, value) = arg.split_once('=').ok_or("expected macro option")?;
        if options.insert(key, value).is_some() {
            return Err("duplicate macro option");
        }
    }
    let mut option = |key: &str| options.remove(key).ok_or("required macro option missing");
    match *name {
        "@pulse" => {
            variable(target, ctx)?;
            let hold = option("hold")?;
            duration(hold)?;
            if !options.is_empty() {
                return Err("unknown pulse option");
            }
            let tail = if after.is_empty() {
                String::new()
            } else {
                format!(", {after}")
            };
            Ok((
                vec![
                    format!("{p} vset {target} = \"0\" -> {p}Gap"),
                    format!("{p}Gap delay 10ms -> {p}On"),
                    format!("{p}On vset {target} = \"1\" -> {p}Hold{tail}"),
                    format!("{p}Hold delay {hold} -> {p}Off"),
                    format!("{p}Off vset {target} = \"0\""),
                ],
                None,
            ))
        }
        "@tts" => {
            let did = ctx.resolve(target)?;
            let spec = ctx.devices.get(&did).ok_or("speaker not found")?;
            let property = spec["properties"]
                .as_array()
                .and_then(|ps| {
                    ps.iter().find(|p| {
                        p["desc"]
                            .as_str()
                            .is_some_and(|s| s.to_lowercase().contains("volume"))
                    })
                })
                .ok_or("missing speaker volume")?;
            let play = spec["actions"]
                .as_array()
                .and_then(|items| {
                    items.iter().find(|a| {
                        a["type"] == "action"
                            && a["desc"].as_str().is_some_and(|s| {
                                s.to_lowercase()
                                    .replace(['-', ' '], "")
                                    .contains("playtext")
                            })
                    })
                })
                .ok_or("missing text action")?;
            let level = option("volume")?;
            let say = option("text")?;
            let restore = options.remove("restore").unwrap_or("40s");
            if !options.is_empty() {
                return Err("unknown tts option");
            }
            duration(restore)?;
            let input = if say.starts_with('$') {
                let (scope, id) = variable(say, ctx)?;
                json!([{"id":id,"scope":scope,"dtype":"string","piid":1}])
            } else {
                let value = literal(say)?;
                if !value.is_string() {
                    return Err("expected quoted speech");
                }
                json!([{"piid":1,"value":value}])
            };
            let prop = format!("{}/{}", property["siid"], property["piid"]);
            let action = format!("{}.a{}", play["siid"], play["aiid"]);
            let tail = if after.is_empty() {
                String::new()
            } else {
                format!(" -> {after}")
            };
            let did = json!(did);
            let var = json!({"scope":ctx.scope,"id":format!("{p}Vol"),"name":format!("{p} 播报前音量"),"type":"number","value":0});
            Ok((
                vec![
                    format!("{p} getvar {did} {prop} $R.{p}Vol -> {p}Set"),
                    format!("{p}Set set {did} {prop} = {level} -> {p}Wait"),
                    format!("{p}Wait delay 1.5s -> {p}Say, {p}Rest"),
                    format!("{p}Say do {did} {action} {input}{tail}"),
                    format!("{p}Rest delay {restore} -> {p}Back"),
                    format!("{p}Back set {did} {prop} = $R.{p}Vol"),
                ],
                Some(var),
            ))
        }
        _ => Err("unknown macro"),
    }
}
