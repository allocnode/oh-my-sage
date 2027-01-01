//! Read each CLI's own quota. Neither login details nor raw provider replies
//! cross the webview boundary. Only OpenCode uses its sidebar connection.
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

fn unavailable(source: &str, reason: &str) -> Value {
    json!({"source":source,"reason":reason,"remaining":null,"windows":[]})
}

fn window(name: &str, percent: f64, reset: &Value) -> Option<Value> {
    if !(0.0..=100.0).contains(&percent) {
        return None;
    }
    let reset_at = reset
        .as_i64()
        .or_else(|| {
            time::OffsetDateTime::parse(
                reset.as_str()?,
                &time::format_description::well_known::Rfc3339,
            )
            .ok()
            .map(|d| d.unix_timestamp())
        })
        .filter(|v| (1..253402300800).contains(v));
    Some(json!({"name":name,"remaining":percent,"resetAt":reset_at}))
}

fn summary(source: &str, windows: Vec<Value>) -> Option<Value> {
    let lowest = windows.iter().min_by(|a, b| {
        a["remaining"]
            .as_f64()
            .unwrap()
            .total_cmp(&b["remaining"].as_f64().unwrap())
    })?;
    Some(
        json!({"source":source,"remaining":lowest["remaining"],"resetAt":lowest["resetAt"],"windows":windows}),
    )
}

fn card_key(model: &str) -> Option<&str> {
    let (provider, name) = model.split_once('/')?;
    if name.is_empty() {
        return None;
    }
    match provider {
        "github-copilot" => Some("copilot"),
        "" => None,
        _ => Some(provider),
    }
}
fn sidebar(reply: &Value, key: &str) -> Option<Value> {
    let view = &reply["output"];
    if view["status"] != "ready" {
        return None;
    }
    let card = view["providers"]
        .as_array()?
        .iter()
        .find(|c| c["key"] == key)?;
    if card["status"] != "ready"
        || card["loading"] == true
        || !(card["stale"].is_null() || card["stale"] == "" || card["stale"] == false)
    {
        return None;
    }
    let mut windows = vec![];
    for m in card["meters"].as_array()? {
        let mut w = window(
            m["label"].as_str().unwrap_or(key),
            m["percent"].as_f64()?,
            &Value::Null,
        )?;
        if let Some(text) = m["reset"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 160)
        {
            w["resetText"] = json!(text);
        }
        windows.push(w);
    }
    summary("OpenCode", windows)
}

// The model's own provider determines the ring. Other local sidebar readings
// remain separate so selecting a default model cannot mix multiple balances.
fn opencode(reply: &Value, model: &str) -> Option<Value> {
    let view = &reply["output"];
    if view["status"] != "ready" {
        return None;
    }
    let selected = card_key(model);
    let mut result = unavailable(
        "OpenCode",
        if selected.is_none() {
            "select_model"
        } else {
            "unsupported"
        },
    );
    let mut other = Vec::new();
    for card in view["providers"].as_array()?.iter().take(64) {
        let Some(key) = card["key"].as_str() else {
            continue;
        };
        if Some(key) == selected {
            result = sidebar(reply, key).unwrap_or_else(|| unavailable("OpenCode", "unavailable"));
        } else if let Some(mut item) = sidebar(reply, key) {
            let title = match key {
                "cursor" => "Grok Build",
                "openai" => "OpenAI",
                "openai-api" => "OpenAI API",
                "copilot" => "GitHub Copilot",
                _ => key,
            };
            item["source"] = json!(title);
            other.push(item);
        }
    }
    result["others"] = json!(other);
    Some(result)
}

fn agy(reply: &Value, model: &str) -> Option<Value> {
    if reply["status"] != "SUCCESS" || reply["command"]["name"] != "usage" {
        return None;
    }
    let pool = match model.split('-').next()? {
        "gemini" => Some("gemini"),
        "claude" | "gpt" => Some("3p"),
        _ => None,
    };
    let mut windows = vec![];
    for group in reply["command"]["data"]["groups"].as_array()? {
        for bucket in group["buckets"].as_array()? {
            let (id, _) = bucket["id"].as_str()?.split_once('-')?;
            if pool.is_some_and(|k| k != id) {
                continue;
            }
            let label = match id {
                "gemini" => "Gemini",
                "3p" => "Claude / GPT",
                _ => continue,
            };
            let period = bucket["window"].as_str()?;
            windows.push(window(
                &format!("{label} · {period}"),
                bucket["remaining_fraction"].as_f64()? * 100.,
                &bucket["reset_time"],
            )?);
        }
    }
    if pool.is_none() {
        let mut result = unavailable("Antigravity", "select_model");
        result["windows"] = json!(windows);
        return Some(result);
    }
    summary("Antigravity", windows)
}

fn codex(reply: &Value) -> Option<Value> {
    let limits = &reply["rateLimits"];
    let mut windows = vec![];
    for k in ["primary", "secondary"] {
        let w = &limits[k];
        if w.is_null() {
            continue;
        }
        let label = match w["windowDurationMins"].as_u64() {
            Some(n) if n > 0 && n % 1440 == 0 => format!("{}d", n / 1440),
            Some(n) if n > 0 && n % 60 == 0 => format!("{}h", n / 60),
            Some(n) if n > 0 => format!("{n}min"),
            _ => "Codex".into(),
        };
        windows.push(window(
            &label,
            100. - w["usedPercent"].as_f64()?,
            &w["resetsAt"],
        )?);
    }
    summary("Codex", windows)
}

// Initialize the app-server protocol and finish without creating a thread.
async fn codex_account(mut cmd: tokio::process::Command) -> Option<Value> {
    let mut child = cmd
        .args(["app-server", "--listen", "stdio://"])
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?.take(super::MAX_OUTPUT)).lines();
    let client =
        json!({"name":"oh_my_sage","title":"Oh My Sage","version":env!("CARGO_PKG_VERSION")});
    let commands = [
        json!({"id":1,"method":"initialize","params":{"clientInfo":client}}),
        json!({"method":"initialized","params":{}}),
        json!({"id":2,"method":"account/rateLimits/read","params":null}),
    ];
    for (index, message) in commands.iter().enumerate() {
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .ok()?;
        input.flush().await.ok()?;
        if index == 1 {
            continue;
        }
        loop {
            let row: Value = serde_json::from_str(&lines.next_line().await.ok()??).ok()?;
            if row.get("id").is_none() {
                continue;
            }
            if row["id"] != message["id"] || !row["error"].is_null() {
                return None;
            }
            if index == 2 {
                drop(input);
                let report = codex(&row["result"]);
                if tokio::time::timeout(Duration::from_millis(600), child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.kill().await;
                }
                return report;
            }
            break;
        }
    }
    None
}

fn copilot(reply: &Value) -> Option<Value> {
    // Account.getQuota uses percentage remaining, unlike Codex.
    let mut windows = Vec::new();
    for meter in reply["meters"].as_array().into_iter().flatten() {
        if meter["unlimited"] == true || meter["percentRemaining"].is_null() {
            continue;
        }
        let name = meter["windowDisplayName"]
            .as_str()
            .or_else(|| meter["id"].as_str())?;
        windows.push(window(
            name,
            meter["percentRemaining"].as_f64()?,
            &meter["resetsAt"],
        )?);
    }
    if !windows.is_empty() {
        return summary("GitHub Copilot", windows);
    }
    let snapshots = reply["details"]["snapshots"]
        .as_object()
        .or_else(|| reply["quotaSnapshots"].as_object())?;
    for (name, b) in snapshots {
        if b.is_null() || b["isUnlimitedEntitlement"] == true || name == "completions" {
            continue;
        }
        let reset = b["resetDateEpochMs"]
            .as_u64()
            .map(|ms| json!(ms / 1000))
            .unwrap_or_else(|| b["resetDate"].clone());
        windows.push(window(name, b["remainingPercentage"].as_f64()?, &reset)?);
    }
    summary("GitHub Copilot", windows)
}

async fn read(provider: &str, model: &str) -> Option<Value> {
    let (agent, args): (&str, &[&str]) = match provider {
        "codex" | "copilot" => (provider, &[]),
        "grok" => ("grok", &["usage", "--json"]),
        "agy" => ("agy", &["usage", "--json"]),
        "opencode" => (
            "opencode-catalog",
            &[
                "api",
                "post",
                "/api/rpc/quota/view",
                "--data",
                r#"{"input":{}}"#,
            ],
        ),
        _ => return Some(unavailable(provider, "unsupported")),
    };
    let path = super::super::locate(&super::super::search_paths(), provider)?;
    let dir = tempfile::tempdir().ok()?;
    if provider == "copilot" {
        return copilot(&super::copilot::quota(&path, dir.path()).await.ok()?);
    }
    let mut cmd = super::command(&path, dir.path(), agent);
    if provider == "codex" {
        return codex_account(cmd).await;
    }
    cmd.args(args);
    let bytes = super::run(cmd, "").await.ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    match provider {
        "opencode" => opencode(&root, model),
        "agy" => agy(&root, model),
        "grok" if root["status"] == "managedByTeam" => Some(unavailable("Grok Build", "managed")),
        "grok" => summary(
            "Grok Build",
            vec![window(
                "Grok Build",
                root["remainingPercentage"].as_f64()?,
                &root["resetsAt"],
            )?],
        ),
        _ => None,
    }
}

#[tauri::command]
pub async fn assistant_quota(provider: String, model: String) -> Value {
    tokio::time::timeout(Duration::from_secs(15), read(&provider, &model))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| unavailable(&provider, "unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_sidebar_card_only_and_no_stale_or_false_reading() {
        assert_eq!(card_key("cursor/opus"), Some("cursor"));
        assert_eq!(card_key("github-copilot/gpt"), Some("copilot"));
        assert_eq!(card_key("openai-api/gpt"), Some("openai-api"));
        assert_eq!(card_key(""), None);
        assert_eq!(card_key("custom/opus"), Some("custom"));
        let mut view = json!({"output":{"status":"ready","providers":[
            {"key":"cursor","status":"ready","meters":[{"percent":98.5}]},
            {"key":"openai","status":"ready","stale":"","meters":[{"percent":55.1},{"percent":38.5}]}
        ]}});
        assert_eq!(sidebar(&view, "openai").unwrap()["remaining"], 38.5);
        assert!(sidebar(&view, "copilot").is_none());
        view["output"]["providers"][1]["meters"][1]["percent"] = json!(0);
        assert_eq!(sidebar(&view, "openai").unwrap()["remaining"], 0.0);
        for bad in [json!(null), json!(-1), json!(101), json!("40%")] {
            view["output"]["providers"][1]["meters"][1]["percent"] = bad;
            assert!(sidebar(&view, "openai").is_none());
        }
        for (k, value) in [
            ("loading", json!(true)),
            ("stale", json!("old")),
            ("status", json!("error")),
        ] {
            let mut copy = view.clone();
            copy["output"]["providers"][0][k] = value;
            assert!(sidebar(&copy, "cursor").is_none());
        }
    }

    #[test]
    fn opencode_uses_dynamic_keys_and_keeps_default_unassigned() {
        let view = json!({"output":{"status":"ready","providers":[
            {"key":"future","status":"ready","meters":[{"percent":81}]},
            {"key":"cursor","status":"ready","meters":[{"percent":23}]},
            {"key":"expired","status":"ready","stale":true,"meters":[{"percent":42}]}
        ]}});
        let selected = opencode(&view, "future/model").unwrap();
        assert_eq!(selected["remaining"], 81.);
        assert_eq!(selected["others"].as_array().unwrap().len(), 1);
        let auto = opencode(&view, "").unwrap();
        assert!(auto["remaining"].is_null());
        assert_eq!(auto["others"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn codex_inverts_used_only_once_and_retains_separate_reset_times() {
        let row = json!({"accountId":"omit","rateLimits":{"primary":{"usedPercent":0,"windowDurationMins":300,"resetsAt":22},"secondary":{"usedPercent":4,"windowDurationMins":10080,"resetsAt":99}}});
        let card = codex(&row).unwrap();
        assert_eq!(card["remaining"], 96.);
        assert_eq!(card["windows"][0]["name"], "5h");
        assert_eq!(card["windows"][1]["name"], "7d");
        assert_eq!(card["resetAt"], 99);
        assert!(!card.to_string().contains("omit"));
        assert!(codex(&json!({"rateLimits":{"primary":{"usedPercent":101}}})).is_none());
    }

    #[test]
    fn agy_reports_only_the_relevant_pool_and_does_not_guess_the_default() {
        let row = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.75,"reset_time":"2027-01-01T00:00:00Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.9}]},
            {"buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":0.05}]}
        ]}}});
        let a = agy(&row, "gemini-4-neon-high").unwrap();
        assert_eq!(a["remaining"], 75.);
        assert_eq!(a["resetAt"], 1798761600_i64);
        assert_eq!(a["windows"].as_array().unwrap().len(), 2);
        assert_eq!(agy(&row, "claude-opus").unwrap()["remaining"], 5.);
        let unknown = agy(&row, "").unwrap();
        assert_eq!(unknown["reason"], "select_model");
        assert!(unknown["remaining"].is_null());
        assert_eq!(unknown["windows"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn copilot_keeps_remaining_percentage() {
        let meters = json!({"meters":[{"id":"weekly","percentRemaining":34.52}, {"id":"chat","unlimited":true,"percentRemaining":null}]});
        assert_eq!(copilot(&meters).unwrap()["remaining"], 34.52);
        let snapshots = json!({"details":{"snapshots":{"chat":{"remainingPercentage":5,"resetDateEpochMs":1798761600000_i64}}}});
        assert_eq!(copilot(&snapshots).unwrap()["resetAt"], 1798761600_i64);
        let reply = json!({"quotaSnapshots":{"premium_interactions":{"remainingPercentage":62.27},"chat":{"isUnlimitedEntitlement":true,"remainingPercentage":0}}});
        assert_eq!(copilot(&reply).unwrap()["remaining"], 62.27);
        assert!(
            copilot(&json!({"quotaSnapshots":{"chat":{"isUnlimitedEntitlement":true}}})).is_none()
        );
    }

    #[tokio::test]
    #[ignore = "queries signed-in desktop CLI accounts"]
    async fn native_quota_smoke() {
        for (agent, model) in [
            ("codex", ""),
            ("agy", "gemini-4-neon-high"),
            ("agy", "claude-opus"),
            ("opencode", "cursor/opus"),
            ("grok", ""),
        ] {
            let snapshot = assistant_quota(agent.into(), model.into()).await;
            eprintln!(
                "{} {} remaining={} reason={}",
                agent, model, snapshot["remaining"], snapshot["reason"]
            );
            assert!(snapshot["remaining"].is_number() || snapshot["reason"] == "managed");
        }
    }
}
