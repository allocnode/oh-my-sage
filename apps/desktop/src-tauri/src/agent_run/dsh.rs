//! DeepSeek Harness headless profile. The per-invocation overlay is read last
//! and leaves the user's Web and CLI profiles untouched.
use super::{FAILED, INVALID, ModelInfo, Reply, UNSAFE, command, model_ok, run};
use serde_json::{Value, json};
use std::{env, path::Path};

const EFFORTS: &[&str] = &["off", "low", "high", "max"];
const DEFAULT_MODEL: &str = "deepseek-flash";

// The account route's bundled fallback. The CLI owns the account's live
// /models check and can admit additional IDs entered by the user.
pub(super) fn catalog() -> Vec<ModelInfo> {
    [DEFAULT_MODEL, "deepseek-v4-pro"]
        .map(|id| ModelInfo {
            default_effort: Some("high".into()),
            ..ModelInfo::named(id, EFFORTS)
        })
        .into()
}

fn overlay(model: &str, effort: Option<&str>) -> Reply<Value> {
    if !model_ok(model) || model.contains("://") {
        return Err(INVALID);
    }
    let mut route = json!({
        "provider": "deepseek-account",
        "model": if model.is_empty() { DEFAULT_MODEL } else { model },
    });
    if let Some(level) = effort {
        if !EFFORTS.contains(&level) {
            return Err(INVALID);
        }
        route["reasoningEffort"] = level.into();
    }
    // Headless normally ignores the Web sign-in. DSH must resolve the
    // credential itself; the desktop never reads a token or copies a profile.
    Ok(json!([
        {"id":"credentials", "disabled":false},
        {"id":"authorization", "disabled":false},
        {"id":"deepseek-account", "disabled":false},
        {"id":"agent-default-model", "config":route},
        {"id":"tool-registry-ptc", "disabled":true},
        {"id":"tool-registry-native", "disabled":false, "config":{"allow":[]}}
    ]))
}

fn supports_tool_filter(bytes: &[u8]) -> bool {
    // Earlier native registries silently ignore allow: [] and expose all tools.
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return false;
    };
    let version = raw.trim();
    semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).is_ok_and(|v| {
        v >= semver::Version::parse("0.3.0-rc.3").expect("DSH native registry version")
    })
}

pub(super) async fn answer(
    path: &Path,
    cwd: &Path,
    model: &str,
    effort: Option<&str>,
    prompt: &str,
    report: impl FnOnce(u64) + Send,
) -> Reply<String> {
    let config = overlay(model, effort)?;
    let mut check = command(path, cwd, "dsh");
    check.arg("--version");
    if !supports_tool_filter(&run(check, "").await?) {
        return Err(UNSAFE);
    }
    // JSON is valid YAML. Encoding the whole document also keeps user-supplied
    // model names out of YAML syntax and the process command line.
    let patch = cwd.join("sage.patch.yml");
    std::fs::write(&patch, config.to_string()).map_err(|_| FAILED)?;
    let mut cmd = command(path, cwd, "dsh");
    if let Some(home) = env::var_os("DSH_HOME") {
        cmd.env("DSH_HOME", home);
    }
    cmd.args(["--profile", "headless", "--patch"])
        .arg(&patch)
        .args([
            "--permission-mode",
            "read-only",
            "--approval-policy",
            "never",
            "--json",
            "-",
        ]);
    let bytes = run(cmd, prompt).await?;
    let text = parse(&bytes)?;
    if let Some(count) = super::reported_usage(&bytes) {
        report(count)
    }
    Ok(text)
}

fn parse(bytes: &[u8]) -> Reply<String> {
    let mut answer = None;
    for line in std::str::from_utf8(bytes)
        .map_err(|_| FAILED)?
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let row: Value = serde_json::from_str(line).map_err(|_| FAILED)?;
        match row["type"].as_str() {
            Some("tool_call" | "tool_result") => return Err(UNSAFE),
            _ if answer.is_some() => return Err(FAILED),
            Some("session" | "status" | "thinking" | "text") => {}
            // Only the final event carries the complete, untruncated answer.
            Some("final") if row["reason"]["kind"] == "completed" => {
                answer = row["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned);
                if answer.is_none() {
                    return Err(FAILED);
                }
            }
            _ => return Err(FAILED),
        }
    }
    answer.ok_or(FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_native_filter_support_before_sending_input() {
        assert!(!supports_tool_filter(b"0.3.0-rc.2"));
        assert!(!supports_tool_filter(b"unknown"));
        assert!(supports_tool_filter(b"0.3.0-rc.3\n"));
        assert!(supports_tool_filter(b"v0.4.0-rc.2\r\n"));
    }

    #[test]
    fn restores_account_route_and_removes_both_tool_interfaces() {
        let patch = overlay("", None).unwrap();
        let row = |id: &str| {
            patch
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .unwrap()
        };
        for id in [
            "credentials",
            "authorization",
            "deepseek-account",
            "tool-registry-native",
        ] {
            assert_eq!(row(id)["disabled"], false);
        }
        assert_eq!(row("tool-registry-ptc")["disabled"], true);
        assert_eq!(row("tool-registry-native")["config"]["allow"], json!([]));
        assert_eq!(
            row("agent-default-model")["config"],
            json!({"provider":"deepseek-account","model":"deepseek-flash"})
        );
    }

    #[test]
    fn supports_the_account_efforts_and_manual_models() {
        for level in EFFORTS {
            let patch = overlay("custom-model", Some(level)).unwrap();
            assert!(
                patch
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["config"]["reasoningEffort"] == *level
                        && v["config"]["model"] == "custom-model")
            );
        }
        assert_eq!(overlay("x", Some("medium")), Err(INVALID));
        assert_eq!(overlay("x\n- id: bad", None), Err(INVALID));
        assert_eq!(overlay("https://example.invalid", None), Err(INVALID));
        assert_eq!(catalog()[0].default_effort.as_deref(), Some("high"));
    }

    #[test]
    fn returns_only_a_successful_final_turn() {
        let final_turn = r#"{"type":"final","reason":{"kind":"completed"},"text":"answer"}"#;
        let stream = format!(
            "{}\n{final_turn}\n",
            r#"{"type":"session"}
{"type":"thinking","text":"internal"}
{"type":"text","text":"truncated"}"#
        );
        assert_eq!(parse(stream.as_bytes()).as_deref(), Ok("answer"));
        for kind in ["tool_call", "tool_result"] {
            let bad = format!("{}\n{final_turn}", json!({"type":kind}));
            assert_eq!(parse(bad.as_bytes()), Err(UNSAFE));
        }
        for bad in [
            "",
            r#"{"type":"text","text":"partial"}"#,
            r#"{"type":"final","reason":{"kind":"error"},"text":"partial"}"#,
            r#"{"type":"final","reason":{"kind":"completed"},"text":" "}"#,
            r#"{"type":"unknown"}"#,
            "not json",
        ] {
            assert_eq!(parse(bad.as_bytes()), Err(FAILED));
        }
        assert_eq!(
            parse(format!("{final_turn}\n{final_turn}").as_bytes()),
            Err(FAILED)
        );
    }
}
