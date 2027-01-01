//! Session-free ACP discovery over newline-delimited JSON-RPC. In particular
//! never open a session merely to change models and inspect their menus.
use super::{FAILED, MAX_OUTPUT, ModelInfo, Reply, model_ok, variant_ok};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
};

fn efforts(item: &mut ModelInfo, meta: &Value) {
    if meta["supportsReasoningEffort"] != true {
        return;
    }
    let Some(menu) = meta["reasoningEfforts"].as_array() else {
        return;
    };
    let selected = meta["reasoningEffort"].as_str();
    for option in menu {
        let Some(value) = option.as_str().or_else(|| option["value"].as_str()) else {
            continue;
        };
        // The CLI takes the menu's id (e.g. deep), even when the wire value is high.
        let id = option["id"].as_str().unwrap_or(value);
        if !variant_ok(id) {
            continue;
        }
        if !item.efforts.iter().any(|v| v == id) {
            item.efforts.push(id.to_owned());
        }
        if item.default_effort.is_none()
            && (selected == Some(value)
                || selected == Some(id)
                || (selected.is_none() && option["default"] == true))
        {
            item.default_effort = Some(id.into());
        }
    }
}

fn models(items: &[Value], selected: &Value) -> Vec<ModelInfo> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for model in items.iter().take(2048) {
        let Some(id) = model["modelId"]
            .as_str()
            .or_else(|| model["value"].as_str())
        else {
            continue;
        };
        if id.is_empty() || !model_ok(id) || id.contains("://") || !seen.insert(id) {
            continue;
        }
        let mut item = ModelInfo::named(id, &[]);
        if let Some(name) = model["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        {
            item.name = name.into();
        }
        item.limits(model);
        item.limits(&model["_meta"]);
        efforts(&mut item, &model["_meta"]);
        rows.push(item);
    }
    rows.sort_by_key(|m| selected.as_str() != Some(&m.id));
    rows
}

fn from_result(result: &Value) -> Vec<ModelInfo> {
    for state in [&result["_meta"]["modelState"], &result["models"], result] {
        if let Some(list) = state["availableModels"].as_array() {
            let rows = models(list, &state["currentModelId"]);
            if !rows.is_empty() {
                return rows;
            }
        }
    }
    // Some agents include standard ACP select options up front. A session's
    // active effort menu is meaningful only for its currently selected model.
    for options in [&result["configOptions"], &result["_meta"]["configOptions"]] {
        let Some(options) = options.as_array() else {
            continue;
        };
        let choice = |item: &&Value| item["type"] == "select";
        let Some(model) = options
            .iter()
            .filter(choice)
            .find(|v| v["category"] == "model" || v["id"] == "model")
        else {
            continue;
        };
        let flatten = |item: &Value| -> Vec<Value> {
            item["options"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|o| {
                    o["options"]
                        .as_array()
                        .map_or(std::slice::from_ref(o), Vec::as_slice)
                })
                .take(2048)
                .cloned()
                .collect()
        };
        let mut rows = models(&flatten(model), &model["currentValue"]);
        if let Some(row) = rows.first_mut()
            && row.efforts.is_empty()
            && model["currentValue"] == row.id
            && let Some(menu) = options.iter().filter(choice).find(|v| {
                v["category"] == "thought_level"
                    || matches!(
                        v["id"].as_str(),
                        Some("reasoning_effort" | "effort" | "thought_level")
                    )
            })
        {
            efforts(
                row,
                &json!({"supportsReasoningEffort":true,
                "reasoningEfforts":flatten(menu), "reasoningEffort":menu["currentValue"]}),
            );
        }
        if !rows.is_empty() {
            return rows;
        }
    }
    Vec::new()
}

async fn discover(
    mut input: impl AsyncWrite + Unpin,
    output: impl AsyncBufRead + Unpin,
    grok: bool,
    cwd: Option<&std::path::Path>,
) -> Reply<Vec<ModelInfo>> {
    let mut lines = output.lines();
    let mut supports_options = false;
    let mut id = 0;
    for method in ["initialize", "session/options", "x.ai/models/list"] {
        let params = match method {
            "initialize" => json!({"protocolVersion":1,"clientCapabilities":{}}),
            "session/options" if supports_options => {
                let Some(root) = cwd.filter(|p| p.is_absolute()).and_then(|p| p.to_str()) else {
                    continue;
                };
                json!({"cwd": root})
            }
            "x.ai/models/list" if grok => json!({}),
            _ => continue,
        };
        id += 1;
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| FAILED)?;
        input.flush().await.map_err(|_| FAILED)?;
        loop {
            let line = lines.next_line().await.map_err(|_| FAILED)?.ok_or(FAILED)?;
            let reply: Value = serde_json::from_str(&line).map_err(|_| FAILED)?;
            if reply.get("id").is_none() && reply["method"].is_string() {
                continue;
            }
            if reply["id"] != id {
                return Err(FAILED);
            }
            if !reply["error"].is_null() {
                if method == "session/options" && grok {
                    break;
                }
                return Err(FAILED);
            }
            let result = &reply["result"];
            if method == "initialize" {
                supports_options =
                    result["agentCapabilities"]["sessionCapabilities"]["options"].is_object();
            }
            let rows = from_result(result);
            if !rows.is_empty() {
                return Ok(rows);
            }
            break;
        }
    }
    Err(FAILED)
}

pub(super) async fn catalog(mut cmd: Command) -> Reply<Vec<ModelInfo>> {
    let cwd = cmd
        .as_std()
        .get_current_dir()
        .map(std::path::Path::to_path_buf);
    let grok = std::path::Path::new(cmd.as_std().get_program())
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("grok"));
    let mut child = cmd.kill_on_drop(true).spawn().map_err(|_| FAILED)?;
    let input = child.stdin.take().ok_or(FAILED)?;
    let output = BufReader::new(child.stdout.take().ok_or(FAILED)?.take(MAX_OUTPUT));
    let result = discover(input, output, grok, cwd.as_deref()).await;
    // EOF normally closes the ACP process without a shutdown request.
    if tokio::time::timeout(Duration::from_millis(500), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initialize_alone_discovers_per_model_choices() {
        let state = json!({"currentModelId":"demo","availableModels":[
            {"modelId":"auto","name":"Default"},
            {"modelId":"demo","name":"Example","_meta":{
                "totalContextTokens":300000,"contextWindows":[300000,1000000,-1,0,null],
                "supportsReasoningEffort":true,"reasoningEffort":"high",
                "reasoningEfforts":["low",{"id":"deep","value":"high"},"low","--bad"]}},
            {"modelId":"demo"},{"modelId":"--flag"}
        ]});
        let stream = format!(
            "{}\n{}\n",
            json!({"method":"progress"}),
            json!({"id":1,"result":{"_meta":{"modelState":state}}})
        );
        let mut sent = Vec::new();
        let rows = discover(&mut sent, stream.as_bytes(), true, None)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "demo");
        assert_eq!(rows[0].context_window, Some(300_000));
        assert_eq!(rows[0].max_context_window, Some(1_000_000));
        assert!(rows[1].context_window.is_none());
        assert_eq!(rows[0].efforts, ["low", "deep"]);
        assert_eq!(rows[0].default_effort.as_deref(), Some("deep"));
        assert!(rows[1].efforts.is_empty());
        let only: Value = serde_json::from_slice(&sent).unwrap();
        assert_eq!(only["method"], "initialize");
    }

    #[tokio::test]
    async fn older_agents_can_list_without_creating_a_session() {
        let stream = br#"{"id":1,"result":{"protocolVersion":1}}
{"id":2,"result":{"availableModels":[{"modelId":"demo","_meta":{"supportsReasoningEffort":true,"reasoningEfforts":[{"value":"low","default":true}]}}]}}"#;
        let mut sent = Vec::new();
        let rows = discover(&mut sent, stream.as_slice(), true, None)
            .await
            .unwrap();
        assert_eq!(rows[0].default_effort.as_deref(), Some("low"));
        let calls: Vec<_> = std::str::from_utf8(&sent)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap()["method"].clone())
            .collect();
        assert_eq!(calls, ["initialize", "x.ai/models/list"]);
        assert!(
            discover(
                Vec::new(),
                br#"{"id":1,"error":{"code":-1}}"#.as_slice(),
                true,
                None
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn standard_selects_only_project_the_active_effort_menu() {
        let rows = from_result(&json!({"configOptions":[
            {"type":"select","category":"model","currentValue":"b","options":[{"group":"g","options":[{"value":"a"},{"value":"b"}]}]},
            {"type":"select","category":"thought_level","currentValue":"low","options":[{"value":"low"}]}
        ]}));
        assert_eq!(rows[0].id, "b");
        assert_eq!(rows[0].default_effort.as_deref(), Some("low"));
        assert!(rows[1].efforts.is_empty());
        let mut sent = Vec::new();
        assert!(
            discover(
                &mut sent,
                br#"{"id":1,"result":{}}"#.as_slice(),
                false,
                Some(&std::env::temp_dir())
            )
            .await
            .is_err()
        );
        assert_eq!(std::str::from_utf8(&sent).unwrap().lines().count(), 1);
    }

    #[tokio::test]
    async fn asks_only_for_advertised_session_options_in_the_working_directory() {
        let stream = br#"{"id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"options":{}}}}}
{"id":2,"result":{"configOptions":[{"type":"select","category":"model","options":[{"value":"demo"}]}]}}"#;
        let cwd = std::env::temp_dir();
        let mut sent = Vec::new();
        let rows = discover(&mut sent, stream.as_slice(), false, Some(&cwd))
            .await
            .unwrap();
        assert_eq!(rows[0].id, "demo");
        let calls: Vec<Value> = std::str::from_utf8(&sent)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1]["method"], "session/options");
        assert_eq!(calls[1]["params"], json!({"cwd":cwd}));
    }
}
