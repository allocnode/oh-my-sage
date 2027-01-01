//! Doubao CLI 2.43.1. Both JSON formats come from the bundled CLI's
//! entry-cli-chat. `--list` alone would return past conversations.
use super::{FAILED, INVALID, ModelInfo, Reply, UNSAFE, command, model_ok, run};
use serde_json::Value;
use std::{collections::HashSet, path::Path};

const EFFORTS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

fn result(bytes: &[u8], kind: &str) -> Reply<Value> {
    let mut v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    if v["type"] != "result"
        || v["subtype"] != "success"
        || v["is_error"] != false
        || v["result"]["type"] != kind
    {
        return Err(FAILED);
    }
    // In JSON mode the CLI reports the full tool trace on every chat turn.
    if kind == "text"
        && (v["tool_calls_truncated"] != false
            || !v["tool_calls"].as_array().is_some_and(Vec::is_empty)
            || v.get("permission_denials")
                .is_some_and(|x| !x.as_array().is_some_and(Vec::is_empty)))
    {
        return Err(UNSAFE);
    }
    Ok(v["result"].take())
}

fn models(bytes: &[u8]) -> Reply<Vec<ModelInfo>> {
    let data = result(bytes, "model_list")?;
    let mut seen = HashSet::new();
    Ok(data["models"]
        .as_array()
        .ok_or(FAILED)?
        .iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?;
            if id.is_empty() || !model_ok(id) || id.contains("://") || !seen.insert(id) {
                return None;
            }
            let name = row["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .unwrap_or(id);
            let efforts: Vec<String> = EFFORTS
                .iter()
                .filter(|&&level| {
                    row["efforts"]
                        .as_array()
                        .is_some_and(|arr| arr.iter().any(|v| v == level))
                })
                .map(|&x| x.to_owned())
                .collect();
            let default_effort = row["default_effort"]
                .as_str()
                .filter(|s| efforts.iter().any(|v| v == s))
                .map(str::to_owned);
            let mut item = ModelInfo {
                id: id.to_owned(),
                name: name.to_owned(),
                efforts,
                default_effort,
                ..Default::default()
            };
            item.limits(row);
            Some(item)
        })
        .take(2048)
        .collect())
}

pub(super) async fn catalog(path: &Path, cwd: &Path) -> Reply<Vec<ModelInfo>> {
    let mut cmd = command(path, cwd, "doubao");
    cmd.args(["model", "list", "--json"]);
    models(&run(cmd, "").await?)
}

fn arguments<'a>(model: &'a str, effort: Option<&'a str>) -> Reply<Vec<&'a str>> {
    if !model_ok(model) || model.contains("://") || effort.is_some_and(|e| !EFFORTS.contains(&e)) {
        return Err(INVALID);
    }
    // Oneshot mode automatically rejects approval requests. Ask for the
    // sandboxed mode explicitly instead of inheriting the account preference.
    let mut args = vec!["-p", "-", "--permission-mode", "ask_always", "--json"];
    if !model.is_empty() {
        args.extend(["--model", model]);
    }
    if let Some(level) = effort {
        args.extend(["--effort", level]);
    }
    Ok(args)
}

fn parse(bytes: &[u8]) -> Reply<String> {
    result(bytes, "text")?["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or(FAILED)
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    model: &str,
    effort: Option<&str>,
    prompt: &str,
    report: impl FnOnce(u64) + Send,
) -> Reply<String> {
    if prompt.chars().count() > 262_144 {
        return Err("stream_limit");
    }
    let mut cmd = command(path, cwd, "doubao");
    cmd.args(arguments(model, effort)?);
    let bytes = run(cmd, prompt).await?;
    let text = parse(&bytes)?;
    if let Some(count) = super::reported_usage(&bytes) {
        report(count)
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_catalog_uses_account_levels_only() {
        let data = json!({"type":"result","subtype":"success","is_error":false,
        "result":{"type":"model_list","models":[
            {"id":"abc","name":"豆包","efforts":["high","low","low","ultra"],"default_effort":"high"},
            {"id":"abc"},{"id":"--resume"},{"id":"https://example.org"},
            {"id":"other","name":"bad\nlabel","efforts":[],"default_effort":"low"}
        ]}});
        let rows = models(data.to_string().as_bytes()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "豆包");
        assert_eq!(rows[0].efforts, ["low", "high"]);
        assert_eq!(rows[0].default_effort.as_deref(), Some("high"));
        assert_eq!(rows[1].name, "other");
        assert!(rows[1].default_effort.is_none());
    }

    #[test]
    fn prompt_goes_through_stdin_in_sandbox_mode() {
        let base = ["-p", "-", "--permission-mode", "ask_always", "--json"];
        assert_eq!(arguments("", None).unwrap(), base);
        let args = arguments("abc", Some("high")).unwrap();
        assert_eq!(&args[..5], &base);
        assert_eq!(&args[5..], &["--model", "abc", "--effort", "high"]);
        assert!(arguments("--resume", None).is_err());
        assert!(arguments("abc", Some("always_allow")).is_err());
    }

    #[test]
    fn accept_only_complete_text_without_tool_calls() {
        let data = json!({"type":"result","subtype":"success","is_error":false,
            "tool_calls":[],"tool_calls_truncated":false,"result":{"type":"text","content":"一行\n二行"}});
        let read = |v: &Value| parse(v.to_string().as_bytes());
        assert_eq!(read(&data).unwrap(), "一行\n二行");
        for (key, value) in [
            ("tool_calls", json!([{"name":"shell"}])),
            ("tool_calls_truncated", json!(true)),
            ("permission_denials", json!([{"tool_name":"file"}])),
            ("tool_calls", Value::Null),
        ] {
            let mut bad = data.clone();
            bad[key] = value;
            assert_eq!(read(&bad), Err(UNSAFE));
        }
        let mut bad = data.clone();
        bad["is_error"] = json!(true);
        assert_eq!(read(&bad), Err(FAILED));
        assert!(models(data.to_string().as_bytes()).is_err());
        assert_eq!(parse(b"not JSON"), Err(FAILED));
    }
}
