use super::{FAILED, INVALID, ModelInfo, Reply, UNSAFE, command, model_ok, run};
use serde_json::{Value, json};
use std::path::Path;

const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

pub(super) fn variant(id: &str) -> Option<(&str, &str)> {
    let (family, level) = id.rsplit_once('-')?;
    (!family.is_empty() && EFFORTS.contains(&level)).then_some((family, level))
}

// agy models prints a tab-separated row per variant, e.g.
// "gemini-4-neon-high    Gemini Neon (High)". Keep the first real ID for
// the default selection, and only group matching ID and label suffixes.
fn parse_models(bytes: &[u8]) -> Reply<Vec<ModelInfo>> {
    let mut models: Vec<ModelInfo> = Vec::new();
    for row in std::str::from_utf8(bytes)
        .map_err(|_| FAILED)?
        .lines()
        .take(2048)
    {
        let Some((id, label)) = row.split_once('\t') else {
            continue;
        };
        let (id, label) = (id.trim(), label.trim());
        if id.is_empty()
            || !model_ok(id)
            || id.contains("://")
            || label.is_empty()
            || label.len() > 256
            || label.chars().any(char::is_control)
        {
            continue;
        }
        let option = variant(id).and_then(|(family, effort)| {
            let (name, suffix) = label.strip_suffix(')')?.rsplit_once(" (")?;
            (!name.is_empty() && suffix.eq_ignore_ascii_case(effort))
                .then_some((family, name, effort))
        });
        if let Some((family, name, effort)) = option {
            if let Some(item) = models.iter_mut().find(|m| {
                m.name == name && variant(&m.id).is_some_and(|(prefix, _)| prefix == family)
            }) {
                if !item.efforts.iter().any(|v| v == effort) {
                    item.efforts.push(effort.to_owned());
                }
                continue;
            }
        } else if models.iter().any(|m| m.id == id) {
            continue;
        }
        let level = option.map(|(_, _, effort)| effort.to_owned());
        models.push(ModelInfo {
            id: id.to_owned(),
            name: option.map_or(label, |(_, name, _)| name).to_owned(),
            efforts: level.iter().cloned().collect(),
            default_effort: level,
            ..Default::default()
        });
    }
    for model in &mut models {
        model
            .efforts
            .sort_by_key(|s| EFFORTS.iter().position(|v| v == s));
    }
    Ok(models)
}

pub(super) async fn catalog(path: &Path, cwd: &Path) -> Reply<Vec<ModelInfo>> {
    let mut cmd = command(path, cwd, "agy");
    cmd.arg("models");
    parse_models(&run(cmd, "").await?)
}

fn message(prompt: &str) -> String {
    json!({"event":"user", "message":{"content":prompt}}).to_string() + "\n"
}

fn request(
    path: &Path,
    cwd: &Path,
    model: &str,
    effort: Option<&str>,
) -> Reply<tokio::process::Command> {
    let mut cmd = command(path, cwd, "agy");
    // Match the other local adapters' tool-free mode for this invocation.
    let settings = json!({"permissions":{"deny":[
        "read_file(*)", "write_file(*)", "command(*)", "unsandboxed(*)",
        "read_url(*)", "execute_url(*)", "mcp(*)"
    ]}});
    cmd.args([
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--mode",
        "plan",
        "--disable-slash-commands",
        "--no-server",
        "--settings",
    ])
    .arg(settings.to_string());
    if let Some(level) = effort {
        if !EFFORTS.contains(&level) {
            return Err(INVALID);
        }
        cmd.args(["--effort", level]);
    }
    if !model.is_empty() {
        let id = match (variant(model), effort) {
            (Some((family, _)), Some(level)) => format!("{family}-{level}"),
            _ => model.to_owned(),
        };
        if !model_ok(&id) {
            return Err(INVALID);
        }
        cmd.arg("--model").arg(id);
    }
    Ok(cmd)
}

fn parse(bytes: &[u8]) -> Reply<String> {
    let mut answer = None;
    for line in bytes
        .split(|c| *c == b'\n')
        .filter(|line| !line.trim_ascii().is_empty())
    {
        let event: Value = serde_json::from_slice(line).map_err(|_| FAILED)?;
        match event["event"].as_str() {
            Some("init") => {}
            Some("step_update") => {
                let step = &event["step_update"];
                if step["step_type"] == "tool"
                    || step["tool_info"].is_object()
                    || step["subagent_info"].is_object()
                {
                    return Err(UNSAFE);
                }
            }
            Some("result") if answer.is_none() && event["result"]["status"] == "SUCCESS" => {
                answer = event["result"]["response"].as_str().map(str::to_owned);
            }
            _ => return Err(FAILED),
        }
    }
    answer.filter(|s| !s.trim().is_empty()).ok_or(FAILED)
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    model: &str,
    effort: Option<&str>,
    prompt: &str,
    report: impl FnOnce(u64) + Send,
) -> Reply<String> {
    let bytes = run(request(path, cwd, model, effort)?, &message(prompt)).await?;
    let text = parse(&bytes)?;
    if let Some(count) = super::reported_usage(&bytes) {
        report(count)
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_keep_the_first_variant_and_only_advertise_observed_levels() {
        let data = b"no entries here\r\nmodel-one-high\tModel One (High)\r\n\
            model-two\tOther (Neon)\nmodel-one-low\tModel One (Low)\n\
            model-one-high\tModel One (High)\nmodel-one-xhigh\tModel One (XHigh)\n\
            --option\tNot an ID\nhttps://example.invalid\tInvalid\n";
        let rows = parse_models(data).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "model-one-high");
        assert_eq!(rows[0].name, "Model One");
        assert_eq!(rows[0].efforts, ["low", "high", "xhigh"]);
        assert_eq!(rows[0].default_effort.as_deref(), Some("high"));
        assert_eq!(rows[1].name, "Other (Neon)");
        assert!(rows[1].efforts.is_empty());
    }

    #[test]
    fn model_and_effort_agree_and_chat_is_one_stdin_event() {
        let path = Path::new("agy");
        let dir = Path::new(".");
        let command = request(path, dir, "model-high", Some("medium")).unwrap();
        let argv: Vec<_> = command.as_std().get_args().collect();
        assert!(argv.windows(2).any(|a| a == ["--effort", "medium"]));
        assert!(argv.windows(2).any(|a| a == ["--model", "model-medium"]));
        assert!(request(path, dir, "model-high", Some("--other")).is_err());
        let prompt = "中文\n{\"event\":\"user\"}\n/next";
        let line = message(prompt);
        assert_eq!(line.lines().count(), 1);
        let event: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(event["message"]["content"], prompt);
        assert_eq!(event["event"], "user");
    }

    #[test]
    fn only_final_success_is_used_and_tool_calls_are_rejected() {
        let success = br#"{"event":"init"}
{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"partial"}}
{"event":"result","result":{"status":"SUCCESS","response":"complete"}}"#;
        assert_eq!(parse(success).unwrap(), "complete");
        assert_eq!(
            parse(br#"{"event":"result","result":{"status":"ERROR","error":"opaque"}}"#),
            Err(FAILED)
        );
        assert_eq!(
            parse(br#"{"event":"step_update","step_update":{"step_type":"tool"}}"#),
            Err(UNSAFE)
        );
        assert_eq!(parse(b""), Err(FAILED));
    }
}
