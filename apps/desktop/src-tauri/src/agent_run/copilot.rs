//! GitHub Copilot CLI owns the account. Use the SDK's stdio transport only
//! for discovery; a chat turn is a plain prompt-mode invocation.
use super::{FAILED, INVALID, MAX_OUTPUT, ModelInfo, Reply, command, model_ok, run};
use serde_json::{Value, json};
use std::{env, path::Path};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
};

const LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

fn cli(path: &Path, cwd: &Path) -> Command {
    let mut cmd = command(path, cwd, "copilot");
    for key in [
        "COPILOT_HOME",
        "COPILOT_GH_HOST",
        "GH_HOST",
        "GH_CONFIG_DIR",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.args(["--no-auto-update", "--log-level=none"]);
    cmd
}

// github/copilot-sdk uses Content-Length framed JSON-RPC on stdin/stdout.
// The caller bounds the whole stream (including notifications) with take().
async fn rpc(
    input: &mut (impl AsyncWrite + Unpin),
    output: &mut (impl AsyncBufRead + Unpin),
    id: u64,
    method: &str,
) -> Reply<Value> {
    let body = json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}}).to_string();
    let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    input
        .write_all(frame.as_bytes())
        .await
        .map_err(|_| FAILED)?;
    input.flush().await.map_err(|_| FAILED)?;
    loop {
        let mut len = None;
        let mut line = String::new();
        loop {
            line.clear();
            if output.read_line(&mut line).await.map_err(|_| FAILED)? == 0 {
                return Err(FAILED);
            }
            if line.trim().is_empty() {
                break;
            }
            let (header, value) = line.split_once(':').ok_or(FAILED)?;
            if header.eq_ignore_ascii_case("Content-Length") {
                if len.is_some() {
                    return Err(FAILED);
                }
                len = Some(value.trim().parse::<usize>().map_err(|_| FAILED)?);
            }
        }
        let mut response = vec![0; len.filter(|n| *n <= MAX_OUTPUT as usize).ok_or(FAILED)?];
        output.read_exact(&mut response).await.map_err(|_| FAILED)?;
        let mut row: Value = serde_json::from_slice(&response).map_err(|_| FAILED)?;
        if row["method"].is_string() && row.get("id").is_none() {
            continue;
        }
        if row["id"] != id || row.get("error").is_some() || !row["result"].is_object() {
            return Err(FAILED);
        }
        return Ok(row["result"].take());
    }
}

fn models(result: &Value) -> Reply<Vec<ModelInfo>> {
    let mut seen = std::collections::HashSet::new();
    let mut catalog = Vec::new();
    for row in result["models"].as_array().ok_or(FAILED)?.iter().take(2048) {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if id.is_empty()
            || !model_ok(id)
            || id.contains("://")
            || row["policy"]["state"]
                .as_str()
                .is_some_and(|p| p != "enabled")
            || row["utility"] == true
            || !seen.insert(id)
        {
            continue;
        }
        let mut item = ModelInfo::named(id, &[]);
        item.limits(row);
        if let Some(name) = row["name"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty() && n.len() <= 256 && !n.chars().any(char::is_control))
        {
            item.name = name.into();
        }
        if row["capabilities"]["supports"]["reasoningEffort"] != false
            && let Some(levels) = row["supportedReasoningEfforts"].as_array()
        {
            item.efforts = LEVELS
                .iter()
                .filter(|level| levels.iter().any(|v| v.as_str() == Some(**level)))
                .map(|level| (*level).into())
                .collect();
            item.default_effort = row["defaultReasoningEffort"]
                .as_str()
                .filter(|v| item.efforts.iter().any(|e| e == v))
                .map(str::to_owned);
        }
        catalog.push(item);
    }
    Ok(catalog)
}

async fn inspect(path: &Path, cwd: &Path, method: &str) -> Reply<Value> {
    let mut child = cli(path, cwd)
        .args(["--headless", "--stdio"])
        .spawn()
        .map_err(|_| FAILED)?;
    let mut input = child.stdin.take().ok_or(FAILED)?;
    let mut output = BufReader::new(child.stdout.take().ok_or(FAILED)?.take(MAX_OUTPUT));
    rpc(&mut input, &mut output, 1, "connect").await?;
    let result = rpc(&mut input, &mut output, 2, method).await?;
    drop(input);
    let _ = child.kill().await;
    Ok(result)
}
pub(super) async fn catalog(path: &Path, cwd: &Path) -> Reply<Vec<ModelInfo>> {
    models(&inspect(path, cwd, "models.list").await?)
}
pub(super) async fn quota(path: &Path, cwd: &Path) -> Reply<Value> {
    inspect(path, cwd, "account.getQuota").await
}

fn request(path: &Path, cwd: &Path, model: &str, effort: Option<&str>) -> Reply<Command> {
    if !model_ok(model) || model.contains("://") || effort.is_some_and(|v| !LEVELS.contains(&v)) {
        return Err(INVALID);
    }
    let mut cmd = cli(path, cwd);
    // GitHub documents that -p ignores stdin. A pipe alone selects prompt
    // mode. Exclusions take precedence over the available-tools list.
    cmd.args([
        "--silent",
        "--output-format=text",
        "--stream=off",
        "--no-color",
        "--sync-session=off",
        "--no-custom-instructions",
        "--disable-builtin-mcps",
        "--no-ask-user",
        "--available-tools=view",
        "--excluded-tools=view",
    ]);
    if !model.is_empty() {
        cmd.arg(format!("--model={model}"));
    }
    if let Some(level) = effort {
        cmd.arg(format!("--reasoning-effort={level}"));
    }
    Ok(cmd)
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    model: &str,
    effort: Option<&str>,
    prompt: &str,
) -> Reply<String> {
    let output = run(request(path, cwd, model, effort)?, prompt).await?;
    let text = std::str::from_utf8(&output).map_err(|_| FAILED)?.trim();
    if text.is_empty() {
        Err(FAILED)
    } else {
        Ok(text.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_is_piped_and_tool_sets_cancel_out() {
        let (path, cwd) = (Path::new("copilot"), Path::new("."));
        let cmd = request(path, cwd, "test", Some("xhigh")).unwrap();
        let args: Vec<_> = cmd.as_std().get_args().filter_map(|v| v.to_str()).collect();
        for flag in [
            "--model=test",
            "--reasoning-effort=xhigh",
            "--available-tools=view",
            "--excluded-tools=view",
            "--silent",
        ] {
            assert!(args.contains(&flag));
        }
        assert!(!args.iter().any(|v| *v == "-p" || v.starts_with("--prompt")));
        assert!(request(path, cwd, "--allow-all", None).is_err());
        assert!(request(path, cwd, "test", Some("ultra")).is_err());
    }

    #[test]
    fn catalog_respects_account_and_model_capabilities() {
        let rows = models(&json!({"models":[
            {"id":"no","policy":{"state":"disabled"}},
            {"id":"not-enabled","policy":{"state":"unconfigured"}},
            {"id":"other","utility":true},
            {"id":"--flag"},
            {"id":"a","name":"Example","supportedReasoningEfforts":["max","low","low","future"],"defaultReasoningEffort":"max"},
            {"id":"a"},
            {"id":"b","capabilities":{"supports":{"reasoningEffort":false}},"supportedReasoningEfforts":["high"]}
        ]})).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Example");
        assert_eq!(rows[0].efforts, ["low", "max"]);
        assert_eq!(rows[0].default_effort.as_deref(), Some("max"));
        assert!(rows[1].efforts.is_empty());
    }

    #[tokio::test]
    async fn discovery_handles_notifications_and_rejects_invalid_frames() {
        let frame = |text: &str| format!("Content-Length: {}\r\n\r\n{text}", text.len());
        let data = frame(r#"{"method":"status"}"#)
            + &frame(r#"{"id":2,"result":{"models":[{"name":"示例"}]}}"#);
        let mut sent = Vec::new();
        let result = rpc(&mut sent, &mut data.as_bytes(), 2, "models.list")
            .await
            .unwrap();
        assert_eq!(result["models"][0]["name"], "示例");
        assert!(String::from_utf8(sent).unwrap().contains("models.list"));
        for data in [
            frame(r#"{"id":3,"result":{}}"#),
            frame(r#"{"id":2,"error":{}}"#),
            "Content-Length: 999999999\r\n\r\n".into(),
            "Content-Length: 5\r\n\r\n{}".into(),
        ] {
            assert!(
                rpc(&mut Vec::new(), &mut data.as_bytes(), 2, "models.list")
                    .await
                    .is_err()
            );
        }
    }
}
