//! Discovery reads only entry points and skill manifests. Running an agent
//! requires a separate explicit request and never accepts executable paths.
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
};
#[path = "agent_run.rs"]
pub(crate) mod run;
use crate::{Reply, model::Streams};
use tauri::State;

// Detection, model settings and the chooser share one shipped catalog.
static CATALOG: std::sync::LazyLock<serde_json::Map<String, Value>> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../src/lib/assistants.json"))
            .expect("assistant catalog")
    });

fn env_dir(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn config_root(name: &str, info: &Value, home: Option<&Path>) -> Option<PathBuf> {
    info["configEnv"]
        .as_str()
        .and_then(env_dir)
        .or_else(|| {
            if name == "opencode" {
                env_dir("XDG_CONFIG_HOME").map(|dir| dir.join("opencode"))
            } else {
                None
            }
        })
        .or_else(|| Some(home?.join(info["config"].as_str()?)))
}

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
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    if name == "copilot" {
        let suffix = format!("node_modules/@github/copilot-win32-{arch}/copilot.exe");
        return [
            dir.join("node_modules/@github/copilot").join(&suffix),
            dir.join(&suffix),
        ]
        .into_iter()
        .find(|p| executable(p));
    }
    if name == "claude" {
        let bin = dir.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
        if executable(&bin) {
            return Some(bin);
        }
    }
    if let Some(entry) = CATALOG.get(name)?["npm"].as_str() {
        return node_entry(dir, entry);
    }
    if name == "opencode" {
        let file = dir.join("node_modules/@opencode/cli/bin/opencode.exe");
        return executable(&file).then_some(file);
    }
    if name != "codex" || !dir.join("codex.cmd").is_file() {
        return None;
    }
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

#[cfg(windows)]
fn node(paths: &[PathBuf]) -> Option<PathBuf> {
    paths
        .iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("node.exe"))
        .find(|p| executable(p))
}

// Only look up companion commands from the shipped manifest. They can
// supply a catalog independently from the CLI that handles actual messages.
fn companion(spec: &Value) -> Option<PathBuf> {
    let name = spec["companion"].as_str()?;
    let paths = search_paths();
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    for dir in paths.iter().filter(|p| p.is_absolute()) {
        let path = dir.join(&filename);
        if executable(&path) {
            return Some(path);
        }
        #[cfg(windows)]
        if let Some(entry) = spec["npm"].as_str()
            && let Some(path) = node_entry(dir, entry)
            && node(&paths).is_some()
        {
            return Some(path);
        }
    }
    None
}

#[cfg(windows)]
fn node_entry(dir: &Path, entry: &str) -> Option<PathBuf> {
    let file = if dir.ends_with("node_modules/.bin") {
        dir.parent()?.join(entry)
    } else {
        dir.join("node_modules").join(entry)
    };
    file.is_file().then_some(file)
}

fn locate(paths: &[PathBuf], name: &str) -> Option<PathBuf> {
    if !CATALOG.contains_key(name) {
        return None;
    }
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    for dir in paths.iter().filter(|p| p.is_absolute()) {
        let primary = dir.join(&filename);
        if executable(&primary) {
            return Some(primary);
        }
        #[cfg(windows)]
        if let Some(native) = npm_binary(dir, name)
            && (native.extension().is_none_or(|x| x != "js") || node(paths).is_some())
        {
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

fn inspect<'a>(
    paths: &[PathBuf],
    home: Option<&Path>,
    agents: impl IntoIterator<Item = (&'a str, Option<PathBuf>)>,
) -> Value {
    let agents: Vec<_> = agents
        .into_iter()
        .map(|(id, root)| {
            let callable = locate(paths, id).is_some();
            let global = CATALOG.get(id).and_then(|info| {
                let relative = Path::new(info["skillsDir"].as_str()?);
                if let (Some(folder), Some(_)) = (info["config"].as_str(), root.as_ref())
                    && relative.starts_with(folder)
                {
                    // Respect configuration overrides instead of also looking in the old home.
                    return None;
                }
                Some(home?.join(relative).join("mijia-automation/SKILL.md"))
            });
            let skill =
                global.is_some_and(|path| path.is_file()) || root.as_deref().is_some_and(has_skill);
            json!({
                "id":id,
                "installed":callable || present(paths, id),
                "callable":callable,
                "skill":skill
            })
        })
        .collect();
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

fn append_paths(paths: &mut Vec<PathBuf>, root: &Path, key: &str) {
    paths.extend(
        CATALOG
            .values()
            .filter_map(|info| info[key].as_str())
            .map(|dir| root.join(dir)),
    )
}

fn search_paths() -> Vec<PathBuf> {
    let home = env::home_dir();
    let mut paths = env::var_os("PATH")
        .map(|p| env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some(home) = &home {
        paths.push(home.join(".local/bin"));
        append_paths(&mut paths, home, "bin");
        #[cfg(target_os = "macos")]
        append_paths(&mut paths, home, "macBin");
        #[cfg(target_os = "linux")]
        append_paths(
            &mut paths,
            &env_dir("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            "linuxBin",
        );
    }
    #[cfg(windows)]
    if let Some(local) = env_dir("LOCALAPPDATA") {
        append_paths(&mut paths, &local, "windowsBin");
    }
    #[cfg(windows)]
    if let Some(programs) = env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(programs).join("nodejs"));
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
        inspect(
            &paths,
            home.as_deref(),
            CATALOG
                .iter()
                .map(|(id, info)| (id.as_str(), config_root(id, info, home.as_deref()))),
        )
    })
    .await
    .unwrap_or_else(|_| inspect(&[], None, CATALOG.keys().map(|id| (id.as_str(), None))))
}

#[tauri::command]
pub async fn agent_models(agent: String, refresh: Option<bool>) -> Reply<Vec<run::ModelInfo>> {
    let binary = locate(&search_paths(), &agent).ok_or("agent_missing")?;
    let dir = tempfile::tempdir().map_err(|_| "agent_unavailable")?;
    let request = run::list_models(&binary, dir.path(), &agent, refresh.unwrap_or_default());
    tokio::time::timeout(std::time::Duration::from_secs(25), request)
        .await
        .map_err(|_| "agent_timeout")?
}

#[tauri::command]
pub async fn agent_stream(
    usage: tauri::ipc::Channel<u64>,
    streams: State<'_, Streams>,
    id: String,
    agent: String,
    model: String,
    prompt: String,
    options: Option<run::AgentOptions>,
) -> Reply<String> {
    let (_lease, mut cancel) = streams.register(id)?;
    let binary = locate(&search_paths(), &agent).ok_or("agent_missing")?;
    let dir = tempfile::tempdir().map_err(|_| "agent_unavailable")?;
    let work = run::answer(
        &binary,
        dir.path(),
        &agent,
        &model,
        &prompt,
        options.unwrap_or_default(),
        move |tokens| {
            let _ = usage.send(tokens);
        },
    );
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
    fn shared_skill_is_only_reported_for_agents_that_read_its_directory() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".agents/skills/mijia-automation");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("SKILL.md"), "fixture").unwrap();
        let state = inspect(
            &[],
            Some(home.path()),
            [
                ("grok", None),
                ("claude", None),
                ("dsh", None),
                ("doubao", None),
                ("agy", None),
            ],
        );
        for (row, expected) in state["agents"]
            .as_array()
            .unwrap()
            .iter()
            .zip([true, false, false, false, true])
        {
            assert_eq!(row["skill"], expected);
            assert_eq!(row["callable"], false);
        }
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
    fn grok_cli_is_available_without_terminal_path_or_editor_shims() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join(".grok/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let file = bin.join(format!("grok{}", env::consts::EXE_SUFFIX));
        std::fs::write(&file, "fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut paths = vec![];
        append_paths(&mut paths, root.path(), "bin");
        assert_eq!(locate(&paths, "grok"), Some(file));
        assert!(locate(&paths, "grok-build").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn installed_agents_resolve_the_package_instead_of_a_shell_shim() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [temp.path().to_path_buf()];
        std::fs::write(temp.path().join("node.exe"), "fixture").unwrap();
        for (name, relative) in [
            ("qwen", "node_modules/@qwen-code/qwen-code/cli-entry.js"),
            ("dsh", "node_modules/@deepseek-ai/dsh/lib/bin.js"),
            (
                "claude",
                "node_modules/@anthropic-ai/claude-code/bin/claude.exe",
            ),
            ("agy", "agy.exe"),
            ("doubao", "doubao.exe"),
        ] {
            let file = temp.path().join(relative);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "fixture").unwrap();
            assert_eq!(locate(&paths, name), Some(file));
        }
    }

    #[tokio::test]
    #[ignore = "manual check with installed assistant CLIs"]
    async fn installed_model_catalogs() {
        let mut found = 0;
        for name in ["codex", "opencode", "agy", "grok"] {
            if locate(&search_paths(), name).is_none() {
                continue;
            }
            let rows = agent_models(name.to_string(), Some(false)).await.unwrap();
            let info = serde_json::to_value(&rows).unwrap();
            let adjustable = info
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["efforts"].as_array().is_some_and(|v| !v.is_empty()))
                .count();
            let windows = info
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["contextWindow"].as_u64().is_some())
                .count();
            println!(
                "{name}: {} models, {adjustable} with levels, {windows} with limits",
                rows.len()
            );
            assert!(!rows.is_empty());
            found += 1;
        }
        assert!(found > 0);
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
