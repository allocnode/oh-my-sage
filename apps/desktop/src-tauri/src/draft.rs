use std::{io::Write, path::Path};

use tauri_plugin_dialog::DialogExt;

use crate::Reply;

const FAILED: &str = "export_failed";
const LIMIT: usize = 8 * 1024 * 1024;

fn save(path: &Path, content: &str) -> Reply<()> {
    if path
        .extension()
        .is_none_or(|s| !s.eq_ignore_ascii_case("json"))
        || path.symlink_metadata().is_ok_and(|m| !m.is_file())
    {
        return Err(FAILED);
    }
    let folder = path.parent().ok_or(FAILED)?;
    let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|_| FAILED)?;
    file.write_all(content.as_bytes()).map_err(|_| FAILED)?;
    file.as_file().sync_all().map_err(|_| FAILED)?;
    file.persist(path).map_err(|_| FAILED)?;
    Ok(())
}

#[tauri::command]
pub async fn export_draft(app: tauri::AppHandle, content: String) -> Reply<bool> {
    if content.len() > LIMIT || serde_json::from_str::<serde_json::Value>(&content).is_err() {
        return Err(FAILED);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("JSON", &["json"])
        .set_file_name("oh-my-sage-draft.json")
        .save_file(move |file| {
            let _ = tx.send(file);
        });
    let Some(file) = rx.await.map_err(|_| FAILED)? else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|_| FAILED)?;
    tokio::task::spawn_blocking(move || save(&path, &content))
        .await
        .map_err(|_| FAILED)??;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_is_utf8_json_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.json");
        let content = r#"{"name":"客厅"}"#;
        save(&path, content).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), content.as_bytes());
        assert_eq!(save(&path.with_extension("txt"), content), Err(FAILED));
    }
}
