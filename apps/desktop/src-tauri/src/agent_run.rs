//! Use each CLI's supported non-interactive mode. The CLI performs its own
//! authentication. The desktop only passes a prompt on stdin and receives a
//! completed turn, never a shell command, provider token or MCP credential.
#[path = "quota.rs"]
pub(crate) mod quota;
use crate::Reply;
use serde_json::{Value, json};
use std::{env, path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

#[path = "agent_run/acp.rs"]
mod acp;
#[path = "agent_run/agy.rs"]
mod agy;
#[path = "agent_run/codex.rs"]
mod codex;
#[path = "agent_run/context.rs"]
mod context;
#[path = "agent_run/copilot.rs"]
mod copilot;
#[path = "agent_run/doubao.rs"]
mod doubao;
#[path = "agent_run/dsh.rs"]
mod dsh;
#[path = "agent_run/qwen.rs"]
mod qwen;

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelInfo {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_window: Option<u64>,
    catalog_estimate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_context_window: Option<u64>,
    efforts: Vec<String>,
    default_effort: Option<String>,
    verbosity: bool,
    summary: bool,
    fast: bool,
}

// Compare only limits advertised by this provider. The same model may
// have a different window when routed through another subscription.
fn tokens(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
}

impl ModelInfo {
    fn limits(&mut self, row: &Value) {
        self.context_window = [
            &row["limit"]["context"],
            &row["context_window"],
            &row["contextWindow"],
            &row["totalContextTokens"],
            &row["capabilities"]["limits"]["max_context_window_tokens"],
        ]
        .into_iter()
        .find_map(tokens)
        .or(self.context_window);
        self.max_context_window = row["contextWindows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(tokens)
            .chain(tokens(&row["max_context_window"]))
            .chain(tokens(&row["maxContextWindow"]))
            .chain(self.max_context_window)
            .chain(self.context_window)
            .max();
    }

    fn named(id: &str, levels: &[&str]) -> Self {
        Self {
            id: id.into(),
            name: id.into(),
            efforts: levels.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentOptions {
    effort: Option<String>,
    verbosity: Option<String>,
    summary: Option<String>,
    fast: Option<bool>,
}

fn effort_ok(level: &str) -> bool {
    matches!(
        level,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | "persistent"
    )
}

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
    #[cfg(windows)]
    let mut cmd = if path.extension().is_some_and(|e| e == "js") {
        let mut node = Command::new(super::node(&super::search_paths()).unwrap_or_default());
        node.arg(path);
        node
    } else {
        Command::new(path)
    };
    #[cfg(not(windows))]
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
        "opencode-catalog" => {
            for key in ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "OPENCODE_CONFIG_DIR"] {
                if let Some(value) = env::var_os(key) {
                    cmd.env(key, value);
                }
            }
        }
        "grok" => {
            cmd.env("GROK_DISABLE_AUTOUPDATER", "1");
            for key in [
                "GROK_CURSOR_MCPS_ENABLED",
                "GROK_CURSOR_HOOKS_ENABLED",
                "GROK_CLAUDE_MCPS_ENABLED",
                "GROK_CLAUDE_HOOKS_ENABLED",
            ] {
                cmd.env(key, "0");
            }
            if let Some(home) = super::env_dir("GROK_HOME") {
                cmd.env("GROK_HOME", home);
            }
        }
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

fn variant_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && !id.starts_with('-')
        && id.trim() == id
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_. ".contains(&b))
}

fn opencode_models(bytes: &[u8]) -> Reply<Vec<ModelInfo>> {
    let raw: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    let mut models = std::collections::BTreeMap::new();
    for row in raw["data"].as_array().ok_or(FAILED)?.iter().take(2048) {
        let (Some(provider), Some(model)) = (row["providerID"].as_str(), row["id"].as_str()) else {
            continue;
        };
        if row["enabled"] == false
            || provider.is_empty()
            || model.is_empty()
            || provider.contains('/')
        {
            continue;
        }
        let id = format!("{provider}/{model}");
        if !model_ok(&id) || id.contains('#') || id.contains("://") {
            continue;
        }
        let mut item = ModelInfo::named(&id, &[]);
        item.limits(row);
        for level in row["variants"].as_array().into_iter().flatten() {
            if let Some(v) = level["id"].as_str()
                && variant_ok(v)
                && level["disabled"] != true
                && !item.efforts.iter().any(|s| s == v)
            {
                item.efforts.push(v.into());
            }
        }
        models.insert(id, item);
    }
    Ok(models.into_values().collect())
}

async fn open_catalog(path: &Path, cwd: &Path) -> Reply<Vec<ModelInfo>> {
    // The plain list omits the variant IDs used by OpenCode 2's --model.
    if let Some(home) = env::home_dir() {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(
                "location[directory]",
                &home.to_string_lossy().replace('\\', "/"),
            )
            .finish();
        let mut api = command(path, cwd, "opencode-catalog");

        api.args(["api", "get", &format!("/api/model?{query}")]);
        if let Ok(Ok(bytes)) =
            tokio::time::timeout(std::time::Duration::from_secs(12), run(api, "")).await
            && let Ok(models) = opencode_models(&bytes)
            && !models.is_empty()
        {
            return Ok(models);
        }
    }
    let mut cmd = command(path, cwd, "opencode");
    cmd.args(["models", "--standalone"]);
    Ok(model_names(&run(cmd, "").await?)?
        .into_iter()
        .map(|id| ModelInfo::named(&id, &[]))
        .collect())
}

fn grok_names(bytes: &[u8]) -> Reply<Vec<ModelInfo>> {
    let mut seen = std::collections::HashSet::new();
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| FAILED)?
        .lines()
        .filter_map(|row| {
            let line = row.trim();
            let id = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))?
                .split_ascii_whitespace()
                .next()?;
            if !model_ok(id) || id.contains("://") || !seen.insert(id) {
                return None;
            }
            Some(ModelInfo::named(id, &[]))
        })
        .take(2048)
        .collect())
}

pub(super) async fn list_models(
    path: &Path,
    cwd: &Path,
    agent: &str,
    refresh: bool,
) -> Reply<Vec<ModelInfo>> {
    let mut rows = discover_models(path, cwd, agent, refresh).await?;
    context::enrich(agent, &mut rows, refresh).await;
    Ok(rows)
}

async fn discover_models(
    path: &Path,
    cwd: &Path,
    agent: &str,
    refresh: bool,
) -> Reply<Vec<ModelInfo>> {
    // Use installed protocol companions where present. Native providers
    // retain their own login, execution and unsupported-option behavior.
    if agent == "codex"
        && let Ok(rows) = codex::catalog(path, cwd, refresh).await
        && !rows.is_empty()
    {
        return Ok(rows);
    }
    if let Some(spec) = super::CATALOG.get(agent).and_then(|info| info.get("acp")) {
        let exe = if spec["companion"].is_string() {
            super::companion(spec)
        } else {
            Some(path.to_owned())
        };
        if let Some(exe) = exe {
            let mut cmd = command(&exe, cwd, agent);
            cmd.args(
                spec["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
            if let Ok(Ok(mut rows)) =
                tokio::time::timeout(std::time::Duration::from_secs(13), acp::catalog(cmd)).await
                && !rows.is_empty()
            {
                for model in &mut rows {
                    model.efforts.retain(|e| valid_effort(agent, e));
                    if model
                        .default_effort
                        .as_ref()
                        .is_some_and(|e| !model.efforts.contains(e))
                    {
                        model.default_effort = None;
                    }
                }
                return Ok(rows);
            }
        }
    }
    match agent {
        "grok" => {
            let mut fallback = command(path, cwd, agent);
            fallback.arg("models");
            grok_names(&run(fallback, "").await?)
        }
        "codex" => Ok(vec![]),
        "opencode" => open_catalog(path, cwd).await,
        "doubao" => doubao::catalog(path, cwd).await,
        "copilot" => copilot::catalog(path, cwd).await,
        "agy" => agy::catalog(path, cwd).await,
        "qwen" => qwen::catalog(path, cwd).await,
        "claude" => Ok(vec![
            ModelInfo::named("sonnet", &["low", "medium", "high"]),
            ModelInfo::named("opus", &["low", "medium", "high", "xhigh", "max"]),
            ModelInfo::named("haiku", &[]),
        ]),
        "dsh" => Ok(dsh::catalog()),
        _ => Err(INVALID),
    }
}

fn valid_effort(agent: &str, level: &str) -> bool {
    match agent {
        "codex" => effort_ok(level),
        "claude" => matches!(
            level,
            "low" | "medium" | "high" | "xhigh" | "max" | "ultracode"
        ),
        "grok" | "opencode" => variant_ok(level),
        _ => false,
    }
}

fn configure(request: &mut Command, agent: &str, model: &str, opts: &AgentOptions) -> Reply<()> {
    let mut selected = model.to_owned();
    if let Some(level) = opts.effort.as_deref() {
        if !valid_effort(agent, level) {
            return Err(INVALID);
        }
        match agent {
            "opencode" if !model.is_empty() && !model.contains('#') => {
                selected = format!("{model}#{level}")
            }
            "grok" => {
                request.args(["--reasoning-effort", level]);
            }
            "codex" | "claude" => {
                request.args(["--effort", level]);
            }
            _ => return Err(INVALID),
        }
    }
    if let Some(level) = opts.verbosity.as_deref() {
        if agent != "codex" || !matches!(level, "low" | "medium" | "high") {
            return Err(INVALID);
        }
        request.args(["--verbosity", level]);
    }
    if let Some(level) = opts.summary.as_deref() {
        if agent != "codex" || !matches!(level, "auto" | "concise" | "detailed" | "none") {
            return Err(INVALID);
        }
        request.args(["--reasoning-summary", level]);
    }
    if opts.fast == Some(true) {
        if agent != "codex" {
            return Err(INVALID);
        }
        request.args(["--service-tier", "fast"]);
    }
    if !selected.is_empty() {
        request.arg("--model").arg(selected);
    }
    Ok(())
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    agent: &str,
    model: &str,
    prompt: &str,
    options: AgentOptions,
    report: impl FnOnce(u64) + Send,
) -> Reply<String> {
    if prompt.len() > MAX_INPUT {
        return Err("stream_limit");
    }
    if !model_ok(model) || prompt.is_empty() || prompt.contains('\0') {
        return Err(INVALID);
    }
    if (agent != "codex"
        && (options.summary.is_some() || options.verbosity.is_some() || options.fast == Some(true)))
        || (agent == "qwen" && options.effort.is_some())
    {
        return Err(INVALID);
    }
    let mut request = command(path, cwd, agent);
    match agent {
        "grok" => {
            request.args([
                "--verbatim",
                "--tools",
                "",
                "--deny",
                "MCPTool",
                "--no-subagents",
                "--disable-web-search",
                "--no-memory",
                "--max-turns",
                "1",
                "--permission-mode",
                "dontAsk",
                "--output-format",
                "json",
            ]);
        }
        "dsh" => {
            return dsh::answer(path, cwd, model, options.effort.as_deref(), prompt, report).await;
        }
        "doubao" => {
            return doubao::answer(path, cwd, model, options.effort.as_deref(), prompt, report)
                .await;
        }
        "copilot" => {
            return copilot::answer(path, cwd, model, options.effort.as_deref(), prompt).await;
        }
        "agy" => {
            return agy::answer(path, cwd, model, options.effort.as_deref(), prompt, report).await;
        }
        "qwen" => return qwen::answer(path, cwd, model, prompt, report).await,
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
    configure(&mut request, agent, model, &options)?;
    if agent == "codex" {
        request.arg("-");
    } else if agent == "grok" {
        request.arg("-p");
    }
    let mut usage = None;
    let answer = parse_response(agent, &run(request, prompt).await?, &mut usage)?;
    if let Some(count) = usage {
        report(count);
    }
    Ok(answer)
}

#[cfg(test)]
fn parse(agent: &str, bytes: &[u8]) -> Reply<String> {
    parse_response(agent, bytes, &mut None)
}

fn reported_usage(bytes: &[u8]) -> Option<u64> {
    fn extract(v: &Value) -> Option<u64> {
        let row = v.as_array().and_then(|a| a.last()).unwrap_or(v);
        read_usage(row).or_else(|| read_usage(&row["result"]))
    }
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        return extract(&v);
    }
    bytes
        .split(|b| *b == b'\n')
        .rev()
        .filter(|line| !line.trim_ascii().is_empty())
        .next()
        .and_then(|line| serde_json::from_slice::<Value>(line).ok())
        .and_then(|v| extract(&v))
}
fn read_usage(row: &Value) -> Option<u64> {
    let usage = &row["usage"];
    token_count(usage, "input_tokens", "output_tokens", &[])
        .or_else(|| token_count(usage, "prompt_tokens", "completion_tokens", &[]))
        .or_else(|| tokens(&row["usageMetadata"]["totalTokenCount"]))
}
fn token_count(usage: &Value, input: &str, output: &str, extra: &[&str]) -> Option<u64> {
    if let Some(total) = tokens(&usage["total_tokens"]).or_else(|| tokens(&usage["total"])) {
        return Some(total);
    }
    let base = usage[input]
        .as_u64()?
        .checked_add(usage[output].as_u64()?)?;
    let count = extra.iter().try_fold(base, |n, pointer| {
        n.checked_add(usage.pointer(pointer).and_then(Value::as_u64).unwrap_or(0))
    })?;
    (count > 0 && count <= 9_007_199_254_740_991).then_some(count)
}

fn parse_response(agent: &str, bytes: &[u8], usage: &mut Option<u64>) -> Reply<String> {
    if agent == "grok" {
        let v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
        if v["is_error"] == true || !v["error"].is_null() {
            return Err(FAILED);
        }
        *usage = token_count(&v["usage"], "input_tokens", "output_tokens", &[]);
        return v["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or(FAILED);
    }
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
        *usage = token_count(
            &v["usage"],
            "input_tokens",
            "output_tokens",
            &["/cache_creation_input_tokens", "/cache_read_input_tokens"],
        );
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
            ("codex", "turn.completed") => {
                // Codex includes cached input and reasoning in its input/output totals.
                *usage = token_count(&row["usage"], "input_tokens", "output_tokens", &[]);
                finished = true;
            }
            ("opencode", "text") => message.push_str(row["part"]["text"].as_str().ok_or(FAILED)?),
            ("opencode", "step_finish") if row["part"]["reason"] == "stop" => {
                *usage = token_count(
                    &row["part"]["tokens"],
                    "input",
                    "output",
                    &["/reasoning", "/cache/read", "/cache/write"],
                );
                finished = true;
            }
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
    fn grok_model_and_effort_are_direct_cli_options() {
        let list =
            grok_names(b"Default model: auto\n * demo (default)\n - other\n - demo\n - --bad\n")
                .unwrap();
        assert_eq!(
            list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["demo", "other"]
        );
        let mut cmd = Command::new("grok");
        configure(
            &mut cmd,
            "grok",
            "demo",
            &AgentOptions {
                effort: Some("deep".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            ["--reasoning-effort", "deep", "--model", "demo"]
        );
        assert_eq!(parse("grok", br#"{"text":"answer"}"#).unwrap(), "answer");
        assert!(parse("grok", br#"{"error":"login","text":"wrong"}"#).is_err());
    }

    #[test]
    fn catalog_and_variant_round_trip() {
        let rows=opencode_models(br#"{"data":[{"id":"chat","providerID":"demo","limit":{"context":1050000},"variants":[{"id":"high"},{"id":"high"},{"id":"--invalid"}]},{"id":"legacy","providerID":"demo","enabled":false}]}"#).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].efforts, ["high"]);
        let serialized = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(serialized["contextWindow"], 1_050_000);
        assert_eq!(serialized["maxContextWindow"], 1_050_000);
        let mut cmd = Command::new("opencode");
        let opts = AgentOptions {
            effort: Some("high".into()),
            ..Default::default()
        };
        configure(&mut cmd, "opencode", &rows[0].id, &opts).unwrap();
        assert_eq!(cmd.as_std().get_args().last().unwrap(), "demo/chat#high");
        assert!(configure(&mut cmd, "opencode", "", &opts).is_err());
        let mut cmd = Command::new("codex");
        let opts = AgentOptions {
            verbosity: Some("low".into()),
            summary: Some("auto".into()),
            fast: Some(true),
            ..opts
        };
        configure(&mut cmd, "codex", "model", &opts).unwrap();
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            [
                "--effort",
                "high",
                "--verbosity",
                "low",
                "--reasoning-summary",
                "auto",
                "--service-tier",
                "fast",
                "--model",
                "model"
            ]
        );
        assert!(configure(&mut cmd, "claude", "opus", &opts).is_err());
    }

    #[test]
    fn context_counts_do_not_double_count_cached_tokens() {
        assert_eq!(
            reported_usage(
                b"{ }\n{\"event\":\"result\",\"result\":{\"usage\":{\"total_tokens\":938}}}\n"
            ),
            Some(938)
        );
        let mut usage = None;
        let text = json!({"type":"item.completed","item":{"type":"agent_message","text":"ok"}});
        let end = json!({"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":90,"output_tokens":20,"reasoning_output_tokens":5}});
        parse_response("codex", format!("{text}\n{end}").as_bytes(), &mut usage).unwrap();
        assert_eq!(usage, Some(120));
        let text = json!({"type":"text","part":{"text":"ok"}});
        let end = json!({"type":"step_finish","part":{"reason":"stop","tokens":{"input":10,"output":5,"reasoning":3,"cache":{"read":4,"write":1}}}});
        parse_response("opencode", format!("{text}\n{end}").as_bytes(), &mut usage).unwrap();
        assert_eq!(usage, Some(23));
    }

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
