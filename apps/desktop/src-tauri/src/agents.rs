//! Read-only discovery of command entry points and skill manifests.
//! Never run programs on PATH, inspect profile contents or infer authorization.
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};

fn present(paths: &[PathBuf], name: &str) -> bool {
    paths.iter().filter(|dir| dir.is_absolute()).any(|dir| {
        #[cfg(windows)]
        let candidates = [".exe", ".cmd", ".bat", ".ps1"];
        #[cfg(not(windows))]
        let candidates = [""];
        candidates.iter().any(|suffix| {
            let path = dir.join(format!("{name}{suffix}"));
            let Ok(metadata) = path.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return false;
                }
            }
            metadata.is_file()
        })
    })
}

fn has_skill(root: &Path) -> bool {
    ["skills", "skill"].iter().any(|folder| {
        root.join(folder)
            .join("mijia-automation")
            .join("SKILL.md")
            .is_file()
    })
}

fn inspect(
    paths: &[PathBuf],
    shared: Option<&Path>,
    agents: [(&str, Option<PathBuf>); 2],
) -> Value {
    let shared_skill = shared.is_some_and(has_skill);
    let agents = agents.map(|(id, root)| {
        json!({
            "id":id,
            "installed":present(paths, id),
            "skill":shared_skill || root.as_deref().is_some_and(has_skill)
        })
    });
    json!({"cli":present(paths, "oh-my-sage-mcp") || present(paths, "mijia-geek-mcp"), "agents":agents})
}

#[tauri::command]
pub async fn detect_agents() -> Value {
    tokio::task::spawn_blocking(|| {
        let home = env::home_dir();
        let mut paths = env::var_os("PATH")
            .map(|p| env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default();
        if let Some(home) = &home {
            paths.push(home.join(".local/bin"));
            paths.push(home.join(".opencode/bin"));
        }
        #[cfg(windows)]
        if let Some(roaming) = env::var_os("APPDATA") {
            paths.push(PathBuf::from(roaming).join("npm"));
        }
        #[cfg(target_os = "macos")]
        paths.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
        let relative = |key: &str, folder: &str| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| home.as_ref().map(|p| p.join(folder)))
        };
        let codex = relative("CODEX_HOME", ".codex");
        let opencode = env::var_os("OPENCODE_CONFIG_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| relative("XDG_CONFIG_HOME", ".config").map(|p| p.join("opencode")));
        inspect(
            &paths,
            home.map(|p| p.join(".agents")).as_deref(),
            [("codex", codex), ("opencode", opencode)],
        )
    })
    .await
    .unwrap_or_else(|_| inspect(&[], None, [("codex", None), ("opencode", None)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_manifests_without_running_software_or_reading_configuration() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("skills/mijia-automation");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("SKILL.md"), "example").unwrap();
        let state = inspect(
            &[],
            None,
            [("codex", Some(home.path().to_owned())), ("opencode", None)],
        );
        assert_eq!(state["agents"][0]["skill"], true);
        assert_eq!(state["agents"][0]["installed"], false);
        assert_eq!(state["agents"][1]["skill"], false);
        assert_eq!(state["cli"], false);
        assert!(!state.to_string().contains("example"));
    }
}
