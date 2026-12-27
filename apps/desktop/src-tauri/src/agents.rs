//! Discovery reads only entry points and skill manifests. Running an agent
//! requires a separate explicit request and never accepts executable paths.
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};
#[path = "agent_run.rs"]
mod run;
use crate::{Reply, model::Streams};
use tauri::State;

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

fn present(paths: &[PathBuf], name: &str) -> bool {
    #[cfg(windows)]
    let suffixes = [".exe", ".cmd", ".bat", ".ps1"];
    #[cfg(not(windows))]
    let suffixes = [""];
    paths.iter().filter(|dir| dir.is_absolute()).any(|dir| {
        suffixes
            .iter()
            .any(|ext| executable(&dir.join(format!("{name}{ext}"))))
    })
}

// Windows npm shims would require a shell. Resolve the vendor binary instead.
#[cfg(windows)]
fn npm_binary(dir: &Path, name: &str) -> Option<PathBuf> {
    if name == "opencode" {
        let file = dir.join("node_modules/@opencode/cli/bin/opencode.exe");
        return executable(&file).then_some(file);
    }
    if name != "codex" || !dir.join("codex.cmd").is_file() {
        return None;
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let vendor = format!("vendor/{}-pc-windows-msvc", env::consts::ARCH);
    let module = dir.join("node_modules/@openai/codex");
    let package = format!("node_modules/@openai/codex-win32-{arch}");
    for folder in [module.join(&package), dir.join(&package), module] {
        for file in ["bin/codex.exe", "codex/codex.exe"] {
            let candidate = folder.join(&vendor).join(file);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn locate(paths: &[PathBuf], name: &str) -> Option<PathBuf> {
    if !matches!(name, "codex" | "opencode" | "claude") {
        return None;
    }
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    for dir in paths.iter().filter(|p| p.is_absolute()) {
        let primary = dir.join(&filename);
        if executable(&primary) {
            return Some(primary);
        }
        #[cfg(windows)]
        if let Some(native) = npm_binary(dir, name) {
            return Some(native);
        }
    }
    None
}

fn has_skill(root: &Path) -> bool {
    ["skills", "skill"].iter().any(|folder| {
        root.join(folder)
            .join("mijia-automation")
            .join("SKILL.md")
            .is_file()
    })
}

fn inspect<const N: usize>(
    paths: &[PathBuf],
    shared: Option<&Path>,
    agents: [(&str, Option<PathBuf>); N],
) -> Value {
    let shared_skill = shared.is_some_and(has_skill);
    let agents = agents.map(|(id, root)| {
        let callable = locate(paths, id).is_some();
        json!({
            "id":id,
            "installed":callable || present(paths, id),
            "callable":callable,
            "skill":shared_skill || root.as_deref().is_some_and(has_skill)
        })
    });
    json!({"cli":present(paths, "oh-my-sage-mcp") || present(paths, "mijia-geek-mcp"), "agents":agents.as_slice()})
}

// A Start-menu app does not inherit the extra PATH that a Codex terminal
// receives. Look up the signed Store package, without starting PowerShell.
#[cfg(windows)]
fn store_codex() -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let root = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(PACKAGES)
        .ok()?;
    for name in root.enum_keys().flatten() {
        if !name.starts_with("OpenAI.Codex_") || !name.ends_with("__2p2nqsd0c76g0") {
            continue;
        }
        let Ok(key) = root.open_subkey(&name) else {
            continue;
        };
        let Ok(folder) = key.get_value::<String, _>("PackageRootFolder") else {
            continue;
        };
        let path = PathBuf::from(folder);
        if path.is_absolute() && path.file_name() == Some(name.as_ref()) {
            let dir = path.join("app/resources");
            if executable(&dir.join("codex.exe")) {
                return Some(dir);
            }
        }
    }
    None
}

fn search_paths() -> Vec<PathBuf> {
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
    #[cfg(windows)]
    if let Some(dir) = store_codex() {
        paths.push(dir)
    }
    #[cfg(target_os = "macos")]
    paths.extend([
        PathBuf::from("/Applications/Codex.app/Contents/Resources"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    paths
}

#[tauri::command]
pub async fn detect_agents() -> Value {
    tokio::task::spawn_blocking(|| {
        let home = env::home_dir();
        let paths = search_paths();
        let relative = |key: &str, folder: &str| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| home.as_ref().map(|p| p.join(folder)))
        };
        let codex = relative("CODEX_HOME", ".codex");
        let claude = relative("CLAUDE_CONFIG_DIR", ".claude");
        let opencode = env::var_os("OPENCODE_CONFIG_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| relative("XDG_CONFIG_HOME", ".config").map(|p| p.join("opencode")));
        inspect(
            &paths,
            home.map(|p| p.join(".agents")).as_deref(),
            [("codex", codex), ("opencode", opencode), ("claude", claude)],
        )
    })
    .await
    .unwrap_or_else(|_| {
        inspect(
            &[],
            None,
            [("codex", None), ("opencode", None), ("claude", None)],
        )
    })
}

#[tauri::command]
pub async fn agent_models(agent: String) -> Reply<Vec<String>> {
    if agent != "opencode" {
        return Ok(Vec::new());
    }
    let binary = locate(&search_paths(), &agent).ok_or("agent_missing")?;
    let dir = tempfile::tempdir().map_err(|_| "agent_unavailable")?;
    let request = run::list_models(&binary, dir.path());
    tokio::time::timeout(std::time::Duration::from_secs(25), request)
        .await
        .map_err(|_| "agent_timeout")?
}

#[tauri::command]
pub async fn agent_stream(
    streams: State<'_, Streams>,
    id: String,
    agent: String,
    model: String,
    prompt: String,
) -> Reply<String> {
    let (_lease, mut cancel) = streams.register(id)?;
    let binary = locate(&search_paths(), &agent).ok_or("agent_missing")?;
    let dir = tempfile::tempdir().map_err(|_| "agent_unavailable")?;
    let work = run::answer(&binary, dir.path(), &agent, &model, &prompt);
    tokio::select! {
        biased;
        _ = cancel.changed() => Err("stream_cancelled"),
        result = tokio::time::timeout(std::time::Duration::from_secs(180),work) => result.map_err(|_|"agent_timeout")?,
    }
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

    #[test]
    #[cfg(windows)]
    fn vendor_executable_is_preferred_over_a_windows_shell_shim() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        std::fs::write(dir.join("codex.cmd"), "this script cannot run").unwrap();
        assert!(npm_binary(dir, "codex").is_none());
        let file = dir.join(format!(
            "node_modules/@openai/codex/vendor/{}-pc-windows-msvc/bin/codex.exe",
            env::consts::ARCH
        ));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "binary").unwrap();
        assert_eq!(npm_binary(dir, "codex"), Some(file));
    }

    #[test]
    fn the_renderer_cannot_select_a_program_or_relative_search_directory() {
        let home = tempfile::tempdir().unwrap();
        let binary = home
            .path()
            .join(format!("codex{}", env::consts::EXE_SUFFIX));
        std::fs::write(&binary, "dummy").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = [home.path().to_path_buf()];
        assert_eq!(locate(&paths, "codex"), Some(binary.clone()));
        assert!(locate(&paths, binary.to_str().unwrap()).is_none());
        assert!(locate(&paths, "../codex").is_none());
        assert!(locate(&[PathBuf::from(".")], "codex").is_none());
    }
}
