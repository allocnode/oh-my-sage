//! Use each CLI's supported non-interactive mode. The CLI performs its own
//! authentication. The desktop only passes a prompt on stdin and receives a
//! completed turn, never a shell command, provider token or MCP credential.
use crate::Reply;
use serde_json::{Value, json};
use std::{env, path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

const FAILED: &str = "agent_unavailable";
const INVALID: &str = "invalid_request";
const UNSAFE: &str = "agent_permissions";
const MAX_INPUT: usize = 512 * 1024;
const MAX_OUTPUT: u64 = 2 * 1024 * 1024;
const NAME: &str = "sage-chat";

fn model_ok(name: &str) -> bool {
    name.len() <= 160
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/#-@".contains(&b))
}

// In particular, do not forward the desktop's hub settings, API keys,
// inherited server IDs, plugin paths, startup scripts or terminal session.
fn command(path: &Path, cwd: &Path, agent: &str) -> Command {
    let mut cmd = Command::new(path);
    cmd.current_dir(cwd)
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_ALL",
        "TMPDIR",
        "TMP",
        "TEMP",
        "USERPROFILE",
        "USERNAME",
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "COMSPEC",
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "HOMEDRIVE",
        "HOMEPATH",
        "PATHEXT",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "DBUS_SESSION_BUS_ADDRESS",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    match agent {
        "opencode" => {
            cmd.env("XDG_CONFIG_HOME", cwd.join(".config"))
                .env("XDG_STATE_HOME", cwd.join(".state"))
                .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
                .env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
                .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1")
                .env("OPENCODE_DISABLE_DEFAULT_PLUGINS", "1");
        }
        "codex" | "claude" => {
            let key = if agent == "codex" {
                "CODEX_HOME"
            } else {
                "CLAUDE_CONFIG_DIR"
            };
            if let Some(home) = env::var_os(key) {
                cmd.env(key, home);
            }
        }
        _ => {}
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

// Drain while sending stdin so long prompts cannot deadlock a full pipe.
// Kill-on-drop also applies to cancellation, size limits and timeouts.
async fn run(mut cmd: Command, input: &str) -> Reply<Vec<u8>> {
    let mut child = cmd.spawn().map_err(|_| FAILED)?;
    let mut stdin = child.stdin.take().ok_or(FAILED)?;
    let mut output = child.stdout.take().ok_or(FAILED)?.take(MAX_OUTPUT + 1);
    let send = async move {
        stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|_| FAILED)?;
        stdin.shutdown().await.map_err(|_| FAILED)
    };
    let receive = async move {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).await.map_err(|_| FAILED)?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err("stream_limit");
        }
        Ok(bytes)
    };
    let (_, bytes) = tokio::try_join!(send, receive)?;
    if !child.wait().await.map_err(|_| FAILED)?.success() {
        return Err(FAILED);
    }
    Ok(bytes)
}

fn open_code_config() -> Value {
    let deny = json!([{"action":"*","resource":"*","effect":"deny"}]);
    json!({"share":"disabled","snapshot":false,"permissions":deny,
        "agents":{(NAME):{
            "mode":"primary","description":"Single chat answer",
            "system":"Respond only to the user's question. Do not use tools.",
            "permissions":deny
        }}
    })
}

// OpenCode 2 uses the last matching permission. Check the actual effective
// permission list *before* sending any user content. Unknown CLI versions or
// overrides that re-enable even one tool cannot run this adapter.
fn denies_tools(bytes: &[u8]) -> bool {
    let Ok(rows) = serde_json::from_slice::<Vec<Value>>(bytes) else {
        return false;
    };
    let mut found = rows.iter().filter(|r| r["id"] == NAME);
    let Some(agent) = found.next() else {
        return false;
    };
    let Some(rules) = agent["permissions"].as_array() else {
        return false;
    };
    if agent["mode"] != "primary" || found.next().is_some() {
        return false;
    }
    for rule in rules.iter().rev() {
        if rule["effect"] != "deny" {
            return false;
        }
        if rule["action"] == "*" && rule["resource"] == "*" {
            return true;
        }
    }
    false
}

fn model_names(bytes: &[u8]) -> Reply<Vec<String>> {
    let mut names = std::str::from_utf8(bytes)
        .map_err(|_| FAILED)?
        .lines()
        .map(str::trim)
        .filter(|id| {
            model_ok(id)
                && !id.contains("://")
                && id.split_once('/').is_some_and(|(p, m)| {
                    !p.is_empty()
                        && p.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                        && !m.is_empty()
                        && !m.starts_with('/')
                })
        })
        .take(2048)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

pub(super) async fn list_models(path: &Path, cwd: &Path) -> Reply<Vec<String>> {
    let mut cmd = command(path, cwd, "opencode");
    cmd.args(["models", "--standalone"]);
    model_names(&run(cmd, "").await?)
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    agent: &str,
    model: &str,
    prompt: &str,
) -> Reply<String> {
    if !model_ok(model) || prompt.is_empty() || prompt.len() > MAX_INPUT || prompt.contains('\0') {
        return Err(INVALID);
    }
    let mut request = command(path, cwd, agent);
    match agent {
        "codex" => {
            request.args([
                "exec",
                "--ignore-user-config",
                "--ephemeral",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--disable",
                "shell_tool",
                "--disable",
                "unified_exec",
                "--disable",
                "apps",
                "--disable",
                "browser_use",
                "--disable",
                "plugins",
                "--disable",
                "hooks",
                "--disable",
                "image_generation",
                "--web-search",
                "disabled",
                "--no-subagents",
                "--no-read-memories",
                "-c",
                "project_doc_max_bytes=0",
                "--json",
            ]);
        }
        "opencode" => {
            std::fs::write(cwd.join("opencode.json"), open_code_config().to_string())
                .map_err(|_| FAILED)?;
            let mut guard = command(path, cwd, agent);
            guard.args(["debug", "agents", "--standalone"]);
            if !denies_tools(&run(guard, "").await?) {
                return Err(UNSAFE);
            }
            request.args([
                "run",
                "--standalone",
                "--archived",
                "--agent",
                NAME,
                "--format",
                "json",
            ]);
        }
        "claude" => {
            request.args([
                "--print",
                "--output-format",
                "json",
                "--safe-mode",
                "--tools",
                "",
                "--disallowedTools",
                "*",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--permission-mode",
                "dontAsk",
            ]);
        }
        _ => return Err(INVALID),
    }
    if !model.is_empty() {
        request.arg("--model").arg(model);
    }
    if agent == "codex" {
        request.arg("-");
    }
    parse(agent, &run(request, prompt).await?)
}

fn parse(agent: &str, bytes: &[u8]) -> Reply<String> {
    if agent == "claude" {
        let v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
        if v["type"] != "result"
            || v["subtype"] != "success"
            || v["is_error"] != false
            || v["stop_reason"]
                .as_str()
                .is_some_and(|r| !matches!(r, "end_turn" | "stop_sequence"))
        {
            return Err(FAILED);
        }
        return v["result"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or(FAILED);
    }
    let mut message = String::new();
    let mut finished = false;
    for line in std::str::from_utf8(bytes)
        .map_err(|_| FAILED)?
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        if finished {
            return Err(FAILED);
        }
        let row: Value = serde_json::from_str(line).map_err(|_| FAILED)?;
        let kind = row["type"].as_str().ok_or(FAILED)?;
        match (agent, kind) {
            ("codex", "thread.started" | "turn.started")
            | ("opencode", "step_start" | "reasoning") => {}
            ("codex", "item.started" | "item.updated" | "item.completed") => {
                let item = &row["item"];
                match item["type"].as_str() {
                    Some("reasoning") => {}
                    Some("agent_message") => {
                        if kind == "item.completed" && item["phase"] != "commentary" {
                            message = item["text"].as_str().ok_or(FAILED)?.to_owned()
                        }
                    }
                    _ => return Err(UNSAFE),
                }
            }
            ("codex", "turn.completed") => finished = true,
            ("opencode", "text") => message.push_str(row["part"]["text"].as_str().ok_or(FAILED)?),
            ("opencode", "step_finish") if row["part"]["reason"] == "stop" => finished = true,
            ("opencode", "tool_use") => return Err(UNSAFE),
            _ => return Err(FAILED),
        }
    }
    if !finished || message.trim().is_empty() {
        return Err(FAILED);
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_final_responses_and_discards_reasoning_and_extra_actions() {
        let text = json!({"type":"item.completed","item":{"type":"agent_message","text":"done"}});
        let end = json!({"type":"turn.completed"});
        let thought = json!({"type":"item.completed","item":{"type":"reasoning","text":"hidden"}});
        assert_eq!(
            parse("codex", format!("{thought}\n{text}\n{end}\n").as_bytes()).unwrap(),
            "done"
        );
        assert!(parse("codex", text.to_string().as_bytes()).is_err());
        let other = json!({"type":"item.started","item":{"type":"command_execution"}});
        assert_eq!(
            parse("codex", format!("{other}\n{text}\n{end}").as_bytes()).unwrap_err(),
            UNSAFE
        );
        let text = json!({"type":"text","part":{"text":"完成"}});
        let end = json!({"type":"step_finish","part":{"reason":"stop"}});
        assert_eq!(
            parse("opencode", format!("{text}\n{end}").as_bytes()).unwrap(),
            "完成"
        );
        assert!(parse("opencode", format!("{text}\n{end}\n{text}").as_bytes()).is_err());
        let answer = json!({"type":"result","subtype":"success","is_error":false,"result":"reply"});
        assert_eq!(
            parse("claude", answer.to_string().as_bytes()).unwrap(),
            "reply"
        );
        assert_eq!(
            parse(
                "claude",
                br#"{"type":"result","is_error":true,"result":"private"}"#
            )
            .unwrap_err(),
            FAILED
        );
    }

    #[test]
    fn require_effective_deny_all_after_opencode_defaults() {
        let mut rules = json!([{"id":NAME,"mode":"primary","permissions":[
            {"action":"*","resource":"*","effect":"allow"},
            {"action":"*","resource":"*","effect":"deny"},
            {"action":"browser","resource":"*","effect":"deny"}
        ]}]);
        assert!(denies_tools(rules.to_string().as_bytes()));
        rules[0]["permissions"][2]["effect"] = json!("allow");
        assert!(!denies_tools(rules.to_string().as_bytes()));
        assert!(!denies_tools(b"[]"));
        assert!(!denies_tools(b"agent"));
    }

    #[test]
    fn list_returns_only_distinct_provider_model_identifiers() {
        let names=model_names(b"note: unavailable\n--agent\nprovider/model\nhttps://localhost\nvendor/other\nprovider/model\n").unwrap();
        assert_eq!(names, ["provider/model", "vendor/other"]);
    }

    #[test]
    fn model_overrides_are_not_command_options() {
        for m in ["--agent", "abc\ndef", "x=y", " model", "m;rm", "-"] {
            assert!(!model_ok(m));
        }
        for m in ["", "provider/model#fast", "name:model-v2.1"] {
            assert!(model_ok(m));
        }
    }
}
