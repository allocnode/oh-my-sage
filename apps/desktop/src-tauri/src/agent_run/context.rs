//! Fall back to a catalog only when the installed client omits a window.
//! The request for the public catalog never includes a model, prompt or account.
use super::{ModelInfo, tokens};
use serde_json::Value;
use std::{collections::HashMap, env, fs, path::PathBuf, sync::Arc, time::Duration};

type Limits = HashMap<(String, String), u64>;
const MAX: usize = 16 * 1024 * 1024;
static CACHE: tokio::sync::Mutex<Option<Arc<Limits>>> = tokio::sync::Mutex::const_new(None);

fn parse(bytes: &[u8]) -> Option<Limits> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let mut limits = Limits::new();
    for (provider, entry) in data.as_object()? {
        if let Some(models) = entry["models"].as_object() {
            for (id, model) in models {
                if let Some(n) = tokens(&model["limit"]["context"]) {
                    limits.insert((provider.clone(), id.clone()), n);
                }
            }
        }
    }
    (!limits.is_empty()).then_some(limits)
}
fn local() -> Option<Limits> {
    let dir = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|p| p.join(".cache")))?
        .join("opencode");
    let mut result = Limits::new();
    for name in ["models.json", "startup-sync-models-dev.json"] {
        let path = dir.join(name);
        if path.metadata().is_ok_and(|m| m.len() <= MAX as u64)
            && let Some(data) = fs::read(path).ok().and_then(|v| parse(&v))
        {
            result.extend(data);
        }
    }
    Some(result)
}
async fn remote() -> Option<Limits> {
    let mut res = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(6))
        .user_agent("Oh-My-Sage desktop")
        .build()
        .ok()?
        .get("https://models.dev/api.json")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut bytes = vec![];
    while let Some(part) = res.chunk().await.ok()? {
        if bytes.len() + part.len() > MAX {
            return None;
        }
        bytes.extend_from_slice(&part);
    }
    tokio::task::spawn_blocking(move || parse(&bytes))
        .await
        .ok()?
}
fn reference<'a>(agent: &'a str, id: &'a str) -> Option<(&'a str, &'a str)> {
    match agent {
        "agy" => {
            let family = super::agy::variant(id)
                .map(|(family, _)| family)
                .unwrap_or(id);
            // agy labels these two routes Orchestrator (Neon) and (Carbon).
            // Use the corresponding base model as a display estimate only.
            if family == "gemini-pro-orchestrator-neon" {
                Some(("google", "gemini-4-neon"))
            } else if family == "gemini-pro-orchestrator" {
                Some(("google", "gemini-4-carbon"))
            } else if family.starts_with("claude-") {
                Some(("anthropic", family))
            } else if family.starts_with("gemini-") {
                Some(("google", family))
            } else {
                None
            }
        }
        "opencode" => id.split_once('/'),
        "claude" => Some(("anthropic", id)),
        "dsh" => Some(("deepseek", id)),
        "copilot" => Some(("github-copilot", id)),
        "qwen" => Some(("alibaba", id)),
        "doubao" => Some(("volcengine", id)),
        "grok" => Some(("xai", id)),
        "codex" => Some(("openai", id)),
        _ => None,
    }
}
fn apply(agent: &str, rows: &mut [ModelInfo], limits: &Limits) {
    for row in rows {
        if row.context_window.is_some() {
            continue;
        }
        let Some((p, id)) = reference(agent, &row.id) else {
            continue;
        };
        let n = limits
            .get(&(p.into(), id.into()))
            .copied()
            .or(match (p, id) {
                // Offline fallback verified against models.dev. Orchestrators have no published limit.
                (
                    "google",
                    "gemini-4-neon" | "gemini-4-hydrogen" | "gemini-4-carbon" | "gemini-helium",
                ) => Some(1_048_576),
                ("anthropic", "claude-opus-5-5" | "claude-sonnet-5-5") => Some(1_000_000),
                _ => None,
            });
        if let Some(n) = n {
            row.context_window = Some(row.max_context_window.map_or(n, |cap| n.min(cap)));
            row.catalog_estimate = true;
        }
    }
}
pub(super) async fn enrich(agent: &str, rows: &mut [ModelInfo], refresh: bool) {
    if !rows.iter().any(|m| m.context_window.is_none()) {
        return;
    }
    let mut cache = CACHE.lock().await;
    if cache.is_none() {
        *cache = Some(Arc::new(
            tokio::task::spawn_blocking(local)
                .await
                .ok()
                .flatten()
                .unwrap_or_default(),
        ))
    }
    if refresh && let Some(updated) = remote().await {
        *cache = Some(Arc::new(updated));
    }
    if let Some(data) = cache.as_ref() {
        apply(agent, rows, data)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respects_agent_limits_and_separates_routes() {
        let c = parse(br#"{"google":{"models":{"gemini-4-neon":{"limit":{"context":1234}}}}}"#)
            .unwrap();
        let mut m = vec![
            ModelInfo::named("gemini-4-neon-high", &[]),
            ModelInfo::named("gemini-pro-orchestrator", &[]),
            ModelInfo::named("gemini-pro-orchestrator-neon", &[]),
            ModelInfo::named("gemini-pro-orchestrator-unknown", &[]),
        ];
        apply("agy", &mut m, &c);
        assert_eq!(m[0].context_window, Some(1234));
        assert!(m[0].catalog_estimate);
        assert_eq!(m[1].context_window, Some(1_048_576));
        assert_eq!(m[2].context_window, Some(1234));
        assert!(m[1].catalog_estimate && m[2].catalog_estimate);
        assert_eq!(m[3].context_window, None);
        let mut entries = vec![
            ModelInfo::named("custom/gemini-4-neon", &[]),
            ModelInfo::named("google/gemini-4-neon", &[]),
        ];
        entries[1].context_window = Some(42);
        apply("opencode", &mut entries, &c);
        assert!(entries[0].context_window.is_none());
        assert_eq!(entries[1].context_window, Some(42));
    }
}
