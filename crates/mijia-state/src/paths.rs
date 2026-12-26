use std::{
    env,
    path::{Path, PathBuf},
};

use mijia_service::{Error, Result};

/// Preserve the existing state path so a cutover can see unexpired drafts.
pub fn resolve(
    override_dir: Option<PathBuf>,
    local: Option<PathBuf>,
    xdg: Option<PathBuf>,
    home: Option<&Path>,
    windows: bool,
) -> Result<PathBuf> {
    if let Some(path) = override_dir.filter(|p| !p.as_os_str().is_empty()) {
        return std::path::absolute(path)
            .map_err(|_| Error::Storage("cannot resolve state directory"));
    }
    let dir = if windows {
        local
            .filter(|p| p.is_absolute())
            .or_else(|| home.map(|h| h.join("AppData").join("Local")))
    } else {
        xdg.filter(|p| p.is_absolute())
            .or_else(|| home.map(|h| h.join(".local").join("state")))
    };
    Ok(dir
        .filter(|p| p.is_absolute())
        .ok_or(Error::Storage("missing private home directory"))?
        .join("oh-my-sage"))
}

pub fn state_directory() -> Result<PathBuf> {
    let read = |key| env::var_os(key).map(PathBuf::from);
    resolve(
        read("OH_MY_SAGE_STATE_DIR"),
        read("LOCALAPPDATA"),
        read("XDG_STATE_HOME"),
        env::home_dir().as_deref(),
        cfg!(windows),
    )
}
