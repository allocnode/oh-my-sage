//! Read Codex's own catalog without passing prompts, account data or model
//! instructions to the webview.
use super::{FAILED, ModelInfo, Reply, command, effort_ok, model_ok, run};
use serde_json::Value;
use std::{collections::HashSet, env, fs::File, io::Read, path::Path};

fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn model(row: &Value) -> Option<ModelInfo> {
    // supported_in_api describes API-key usage, not access through Codex.
    let id = row["slug"].as_str()?;
    if row["visibility"] != "list"
        || row["available"] == false
        || id.is_empty()
        || !model_ok(id)
        || id.contains("://")
    {
        return None;
    }
    let name = row["display_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .unwrap_or(id);
    let mut efforts = Vec::new();
    for level in entries(&row["supported_reasoning_levels"]) {
        if let Some(value) = level["effort"].as_str()
            && effort_ok(value)
            && !efforts.iter().any(|e| e == value)
        {
            efforts.push(value.to_owned());
        }
    }
    let default_effort = row["default_reasoning_level"]
        .as_str()
        .filter(|value| efforts.iter().any(|e| e == value))
        .map(str::to_owned);
    let fast = if row["service_tiers"].is_array() {
        entries(&row["service_tiers"])
            .any(|tier| matches!(tier["id"].as_str(), Some("priority" | "fast")))
    } else {
        entries(&row["additional_speed_tiers"]).any(|tier| tier == "fast")
    };
    let mut item = ModelInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        summary: !efforts.is_empty() && row["supports_reasoning_summary_parameter"] != false,
        verbosity: row["support_verbosity"] == true,
        fast,
        default_effort,
        efforts,
        ..Default::default()
    };
    item.limits(row);
    Some(item)
}

fn parse(bytes: &[u8]) -> Reply<Vec<ModelInfo>> {
    let catalog: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    let mut rows = catalog["models"]
        .as_array()
        .ok_or(FAILED)?
        .iter()
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row["priority"].as_u64().unwrap_or(u64::MAX));
    let mut seen = HashSet::new();
    Ok(rows
        .into_iter()
        .filter_map(model)
        .filter(|m| seen.insert(m.id.clone()))
        .collect())
}

fn cache(home: &Path) -> Option<Vec<ModelInfo>> {
    let file = File::open(home.join("models_cache.json")).ok()?;
    let mut bytes = Vec::new();
    file.take(super::MAX_OUTPUT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > super::MAX_OUTPUT {
        return None;
    }
    parse(&bytes).ok()
}

async fn cached_models() -> Option<Vec<ModelInfo>> {
    tokio::task::spawn_blocking(|| {
        let home = env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::home_dir().map(|p| p.join(".codex")))?;
        cache(&home)
    })
    .await
    .ok()?
}

pub(super) async fn catalog(path: &Path, cwd: &Path, refresh: bool) -> Reply<Vec<ModelInfo>> {
    if !refresh && let Some(models) = cached_models().await {
        return Ok(models);
    }
    let mut cmd = command(path, cwd, "codex");
    cmd.args(["debug", "models"]);
    let mut models = parse(&run(cmd, "").await?)?;
    // The CLI can fall back to its bundled catalog offline. Only list IDs
    // present in the account catalog, including after an explicit refresh.
    let Some(account) = cached_models().await else {
        return Ok(Vec::new());
    };
    let visible: HashSet<_> = account.into_iter().map(|m| m.id).collect();
    models.retain(|m| visible.contains(&m.id));
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_catalog_keeps_subscription_models_and_scopes_capabilities() {
        let data = json!({"models":[
            {"slug":"hidden","visibility":"hide"},
            {"slug":"unavailable","visibility":"list","available":false},
            {"slug":"--flag","visibility":"list"},
            {"slug":"https://example.test","visibility":"list"},
            {"slug":"other","visibility":"list","priority":3,
             "supported_reasoning_levels":[{"effort":"medium"}],
             "supports_reasoning_summary_parameter":false,
             "default_reasoning_level":"high","additional_speed_tiers":["fast"]},
            {"slug":"demo","display_name":"Example","visibility":"list","priority":1,
             "context_window":272000,"max_context_window":872000,
             "default_reasoning_level":"low","supported_in_api":false,
             "supported_reasoning_levels":[{"effort":"low"},{"effort":"ultra"},{"effort":"low"},{"effort":"--bad"}],
             "support_verbosity":true,"service_tiers":[{"id":"priority"}]},
            {"slug":"demo","visibility":"list","priority":2}
        ]});
        let models = parse(&serde_json::to_vec(&data).unwrap()).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "demo");
        assert_eq!(models[0].name, "Example");
        assert_eq!(models[0].context_window, Some(272_000));
        assert_eq!(models[0].max_context_window, Some(872_000));
        assert_eq!(models[0].efforts, ["low", "ultra"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("low"));
        assert!(models[0].verbosity && models[0].fast && models[0].summary);
        assert_eq!(models[1].name, "other");
        assert!(models[1].default_effort.is_none());
        assert!(!models[1].verbosity && !models[1].summary && models[1].fast);
    }

    #[test]
    fn an_empty_catalog_is_distinct_from_a_missing_or_corrupt_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models_cache.json");
        assert!(cache(dir.path()).is_none());
        std::fs::write(&path, b"{").unwrap();
        assert!(cache(dir.path()).is_none());
        std::fs::write(&path, br#"{"models":[]}"#).unwrap();
        assert!(cache(dir.path()).unwrap().is_empty());
    }
}
