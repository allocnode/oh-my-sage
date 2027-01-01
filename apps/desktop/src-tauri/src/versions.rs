//! Private pre-edit images, grouped by service and graph. Only summaries leave Rust.
use super::*;
use mijia_rules::{diff::Changes, model::Graph};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
const HISTORY: &str = "rule-history";
const PRIVATE: &str = "rule_history_storage";
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn folder(dir: &Path, create: bool) -> Reply<PathBuf> {
    let path = dir.join(HISTORY);
    if create {
        #[cfg(unix)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(e) = builder.create(&path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(PRIVATE);
        }
    }
    let meta = match path.symlink_metadata() {
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
        other => other.map_err(|_| PRIVATE)?,
    };
    if !meta.is_dir() {
        return Err(PRIVATE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(PRIVATE);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(PRIVATE);
        }
    }
    Ok(path)
}

fn persist(path: &Path, bytes: &[u8], replace: bool) -> Reply<()> {
    let mut tmp = NamedTempFile::new_in(parent(path)).map_err(|_| PRIVATE)?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| PRIVATE)?;
    if replace {
        tmp.persist(path).map_err(|_| PRIVATE)?;
    } else {
        tmp.persist_noclobber(path).map_err(|_| PRIVATE)?;
    }
    Ok(())
}

async fn root(app: &tauri::AppHandle, live: &Session, id: &str) -> Reply<PathBuf> {
    use tauri::Manager;
    let path = app.path().app_local_data_dir().map_err(|_| PRIVATE)?;
    fs::create_dir_all(&path).map_err(|_| PRIVATE)?;
    let binding = live
        .contracted_read("mijia_device_preferences", json!({"action":"list"}))
        .await
        .ok();
    let namespace = if let Some(hub) = binding
        .as_ref()
        .and_then(|v| v["hubKey"].as_str())
        .filter(|key| valid_key(key))
    {
        hub
    } else if live.local {
        "local"
    } else {
        live.endpoint.as_str()
    };
    Ok(folder(&path, true)?.join(digest(
        &serde_json::to_vec(&(namespace, id)).map_err(|_| INVALID)?,
    )))
}

fn store(dir: &Path, g: &Value) -> Reply<()> {
    fs::create_dir_all(dir).map_err(|_| PRIVATE)?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| PRIVATE)?
        .as_millis() as u64;
    let data = serde_json::to_vec(&json!({"time":time,"graph":g})).map_err(|_| PRIVATE)?;
    if data.len() > 8 * 1024 * 1024 {
        return Err(PRIVATE);
    }
    let path = dir.join(digest(&data));
    if !path.exists() {
        persist(&path, &data, false)?;
    }
    Ok(())
}
fn load(dir: &Path, key: &str, id: &str) -> Reply<Value> {
    if !valid_key(key) {
        return Err(INVALID);
    }
    let path = dir.join(key);
    let meta = path.symlink_metadata().map_err(|_| PRIVATE)?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return Err(PRIVATE);
    }
    let bytes = fs::read(path).map_err(|_| PRIVATE)?;
    if digest(&bytes) != key {
        return Err(INVALID);
    }
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    verified_graph(id, raw["graph"].clone())?;
    Ok(raw)
}

fn check(current: &Value, base: &Value) -> Reply<()> {
    if current["revision"] != *base {
        return Err("editor_conflict");
    }
    Ok(())
}
pub(super) async fn save(
    app: &tauri::AppHandle,
    live: &Session,
    method: &str,
    params: Value,
) -> Reply<Value> {
    if matches!(method, "setGraph" | "deleteGraph" | "changeGraphConfig")
        && !params["base"].is_null()
    {
        let id = required(&params, "id")?;
        let before = dispatch(live, "getGraph", json!({"id":id})).await?;
        check(&before, &params["base"])?;
        store(&root(app, live, id).await?, &before)?;
    }
    dispatch(live, method, params).await
}
fn summary(key: &str, before: &Value, old: &Value) -> Reply<Value> {
    let target = &old["graph"];
    let nodes = |g: &Value| Graph::try_from(g.clone()).map_err(|_| INVALID);
    let diff =
        Changes::between(nodes(before)?.nodes(), nodes(target)?.nodes()).map_err(|_| INVALID)?;
    Ok(
        json!({"key":key,"time":old["time"],"name":target["cfg"]["userData"]["name"],"enabled":target["cfg"]["enable"],
 "added":diff.added.len(),"removed":diff.removed.len(),"changed":diff.changed.len(),"layout":!diff.moved.is_empty()||diff.reordered,"identical":before["revision"]==target["revision"]}),
    )
}
fn versions(dir: &Path, id: &str, current: &Value) -> Reply<Vec<Value>> {
    let mut rows = Vec::new();
    if !dir.try_exists().map_err(|_| PRIVATE)? {
        return Ok(rows);
    }
    for file in fs::read_dir(dir).map_err(|_| PRIVATE)? {
        let key = file
            .map_err(|_| PRIVATE)?
            .file_name()
            .to_string_lossy()
            .into_owned();
        if valid_key(&key) {
            let old = load(dir, &key, id)?;
            rows.push(summary(&key, current, &old)?);
        }
    }
    rows.sort_by_key(|v| std::cmp::Reverse(v["time"].as_u64()));
    Ok(rows)
}
#[tauri::command]
pub async fn rule_versions(
    app: tauri::AppHandle,
    services: State<'_, Services>,
    id: String,
) -> Reply<Value> {
    let active = services.active.read().await;
    let live = active.as_ref().ok_or(OFFLINE)?;
    let current = dispatch(live, "getGraph", json!({"id":id})).await?;
    let mut base = current["revision"].clone();
    base["session"] = json!(live.id.to_string());
    let dir = root(&app, live, &id).await?;
    let rows = tokio::task::spawn_blocking(move || versions(&dir, &id, &current))
        .await
        .map_err(|_| PRIVATE)??;
    Ok(json!({"base":base,"versions":rows}))
}
#[tauri::command]
pub async fn restore_rule(
    app: tauri::AppHandle,
    services: State<'_, Services>,
    id: String,
    key: String,
    mut base: Value,
) -> Reply<()> {
    let active = services.active.read().await;
    let live = active.as_ref().ok_or(OFFLINE)?;
    if base.as_object_mut().and_then(|v| v.remove("session")) != Some(json!(live.id.to_string())) {
        return Err("editor_expired");
    }
    let old = load(&root(&app, live, &id).await?, &key, &id)?;
    let g = &old["graph"];
    let request = json!({"id":id,"base":base,"cfg":g["cfg"],"nodes":g["nodes"]});
    save(&app, live, "setGraph", request).await?;
    let after = dispatch(live, "getGraph", json!({"id":id}))
        .await
        .map_err(|_| UNKNOWN)?;
    if after["cfg"] != g["cfg"] || after["nodes"] != g["nodes"] {
        return Err(UNKNOWN);
    }
    Ok(())
}

#[tauri::command]
pub async fn rule_conflicts(services: State<'_, Services>) -> Reply<Value> {
    let (session, rows) = {
        let active = services.active.read().await;
        let live = active.as_ref().ok_or(OFFLINE)?;
        let data = live
            .read("mijia_get_graphs", json!({"response_format":"json"}))
            .await?;
        (
            live.id,
            super::super::list(data, "graphs", |g: &super::super::Graph| &g.id)?,
        )
    };
    let mut graphs = vec![];
    let mut incomplete = false;
    for row in rows["graphs"].as_array().ok_or(INVALID)? {
        if row["enable"] != true {
            continue;
        }
        let active = services.active.read().await;
        let live = active.as_ref().filter(|s| s.id == session).ok_or(OFFLINE)?;
        match live.graph_page(required(row, "id")?).await {
            Ok(mut page) => graphs.push(page["graph"].take()),
            Err(_) => incomplete = true,
        }
    }
    let mut result = tokio::task::spawn_blocking(move || mijia_rules::conflict::analyze(&graphs))
        .await
        .map_err(|_| INVALID)?;
    if incomplete {
        result["incomplete"] = json!(true)
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        json!({"id":"R1","cfg":{"id":"R1","enable":true,"userData":{"name":"Desk"}},"revision":{"baseHash":"a","baseLayoutHash":"b"},"nodes":[{"id":"light","type":"deviceOutput","props":{"value":true}}]})
    }
    #[test]
    fn private_roundtrip_and_restore_direction() {
        let root = tempfile::tempdir().unwrap();
        let dir = folder(root.path(), true).unwrap();
        let g = fixture();
        store(&dir, &g).unwrap();
        let same = versions(&dir, "R1", &g).unwrap();
        assert_eq!(same[0]["identical"], true);
        let mut now = g.clone();
        now["nodes"] = json!([]);
        now["revision"]["baseHash"] = json!("c");
        let prior = versions(&dir, "R1", &now).unwrap();
        assert_eq!(prior[0]["added"], 1);
        assert_eq!(prior[0]["identical"], false);
        assert_eq!(check(&now, &g["revision"]), Err("editor_conflict"));
        let key = prior[0]["key"].as_str().unwrap();
        assert_eq!(load(&dir, key, "R1").unwrap()["graph"], g);
        assert!(load(&dir, key, "R2").is_err());
        fs::write(dir.join(key), b"{}").unwrap();
        assert!(load(&dir, key, "R1").is_err());
        assert!(load(&dir, "../identity.json", "R1").is_err());
    }
    #[test]
    fn external_layout_change_cancels_restore() {
        let g = fixture();
        let mut base = g["revision"].clone();
        assert!(check(&g, &base).is_ok());
        base["baseLayoutHash"] = json!("changed");
        assert!(check(&g, &base).is_err());
    }
}
