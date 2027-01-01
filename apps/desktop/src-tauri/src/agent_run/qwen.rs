//! Qwen Code headless mode. Keep account sign-in and model routing in the CLI.
use super::{FAILED, INVALID, ModelInfo, Reply, UNSAFE, command, model_ok, run};
use serde_json::Value;
use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};

fn qwen_home() -> Option<PathBuf> {
    env::var_os("QWEN_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".qwen")))
}

// Qwen has no headless "models" subcommand. Show selections saved in settings,
// never the subscription credentials or routes belonging to another provider.
fn models(settings: &Value) -> Vec<ModelInfo> {
    let provider = settings
        .pointer("/security/auth/selectedType")
        .and_then(Value::as_str);
    let choices = provider
        .and_then(|key| settings["modelProviders"].get(key))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row["realtimeOnly"] != true)
        .filter_map(|row| Some((row["id"].as_str()?, row)));
    let current = settings["model"]["name"].as_str().map(|id| {
        choices
            .clone()
            .find(|(key, _)| *key == id)
            .unwrap_or((id, &settings["model"]))
    });
    let mut seen = HashSet::new();
    current
        .into_iter()
        .chain(choices)
        .filter(|(id, _)| !id.is_empty() && model_ok(id) && !id.contains("://") && seen.insert(*id))
        .take(2048)
        .map(|(id, row)| {
            let mut item = ModelInfo::named(id, &[]);
            item.limits(row);
            item.limits(&row["generationConfig"]);
            item
        })
        .collect()
}

pub(super) async fn catalog(_path: &Path, _cwd: &Path) -> Reply<Vec<ModelInfo>> {
    tokio::task::spawn_blocking(|| {
        let Some(home) = qwen_home() else {
            return Ok(Vec::new());
        };
        let file = home.join("settings.json");
        if !file.exists() {
            return Ok(Vec::new());
        }
        crate::onboard::read_jsonc(&file)
            .as_ref()
            .map(models)
            .ok_or(FAILED)
    })
    .await
    .map_err(|_| FAILED)?
}

// --safe-mode leaves account settings intact and skips hooks, extensions and
// MCP. The zero run budget applies to built-in tools as well.
fn arguments(model: &str) -> Reply<Vec<&str>> {
    if !model_ok(model) || model.contains("://") {
        return Err(INVALID);
    }
    let mut args = vec![
        "--safe-mode",
        "--exclude-tools",
        "*",
        "--max-tool-calls",
        "0",
        "--output-format",
        "json",
    ];
    if !model.is_empty() {
        args.extend(["--model", model]);
    }
    Ok(args)
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    model: &str,
    prompt: &str,
    report: impl FnOnce(u64) + Send,
) -> Reply<String> {
    let mut request = command(path, cwd, "qwen");
    if let Some(home) = qwen_home() {
        request.env("QWEN_HOME", home);
    }
    request.args(arguments(model)?);
    let bytes = run(request, prompt).await?;
    let text = parse(&bytes)?;
    if let Some(count) = super::reported_usage(&bytes) {
        report(count)
    }
    Ok(text)
}

fn parse(bytes: &[u8]) -> Reply<String> {
    let rows = serde_json::from_slice::<Vec<Value>>(bytes).map_err(|_| FAILED)?;
    let (result, events) = rows.split_last().ok_or(FAILED)?;
    for event in events {
        if event["type"] == "result" {
            return Err(FAILED);
        }
        if event["message"]["content"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|part| matches!(part["type"].as_str(), Some("tool_use" | "tool_result")))
        }) {
            return Err(UNSAFE);
        }
    }
    if result["type"] != "result"
        || result["subtype"] != "success"
        || result["is_error"] != false
        || result["terminal_reason"]
            .as_str()
            .is_some_and(|s| !matches!(s, "completed" | "model_refusal"))
    {
        return Err(FAILED);
    }
    result["result"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or(FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_only_current_provider_chat_models() {
        let settings = json!({
            "security":{"auth":{"selectedType":"qwen-subscription"}},
            "model":{"name":"qwen-chat"},
            "modelProviders":{
                "qwen-subscription":[
                    {"id":"qwen-chat"}, {"id":"extra","envKey":"KEY"},
                    {"id":"audio","realtimeOnly":true}, {"id":"--bad"}, {"id":"https://host"}
                ],
                "openai":[{"id":"different"}]
            }
        });
        let rows = models(&settings);
        assert_eq!(
            rows.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["qwen-chat", "extra"]
        );
        assert!(rows.iter().all(|m| m.efforts.is_empty()));
        assert!(models(&json!({})).is_empty());
    }

    #[test]
    fn uses_stdin_and_disables_tools_without_changing_account() {
        let args = arguments("").unwrap();
        assert!(args.contains(&"--safe-mode"));
        assert!(args.windows(2).any(|p| p == ["--max-tool-calls", "0"]));
        assert!(!args.contains(&"--model"));
        assert!(
            arguments("qwen-chat")
                .unwrap()
                .ends_with(&["--model", "qwen-chat"])
        );
        assert!(arguments("--yolo").is_err());
    }

    #[test]
    fn returns_only_the_complete_headless_result() {
        let end = json!({"type":"result","subtype":"success","terminal_reason":"completed","is_error":false,"result":"answer"});
        let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use"}]}});
        let text =
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"partial"}]}});
        assert_eq!(
            parse(format!("[{text},{end}]").as_bytes()).unwrap(),
            "answer"
        );
        assert_eq!(
            parse(format!("[{call},{end}]").as_bytes()).unwrap_err(),
            UNSAFE
        );
        assert!(parse(format!("[{end},{text}]").as_bytes()).is_err());
        assert!(parse(format!("[{end},{end}]").as_bytes()).is_err());
        assert!(
            parse(br#"[{"type":"result","subtype":"success","is_error":true,"result":"hidden"}]"#)
                .is_err()
        );
    }
}
