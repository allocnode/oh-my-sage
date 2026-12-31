use crate::{Reply, tray};
use std::{ffi::OsStr, fs, io, path::Path};
use tauri::Manager;
use tauri_plugin_autostart::ManagerExt;

pub const LOGIN_ARG: &str = "--autostart";
const FAILED: &str = "startup_failed";

#[tauri::command]
pub fn manage_startup(app: tauri::AppHandle, enabled: Option<bool>) -> Reply<bool> {
    let item = app.autolaunch();
    if let Some(enabled) = enabled {
        if enabled {
            item.enable()
        } else {
            item.disable()
        }
        .map_err(|_| FAILED)?;
    }
    item.is_enabled().map_err(|_| FAILED)
}

// The native launch decision runs before the webview has access to localStorage.
fn preference(dir: &Path, enabled: Option<bool>) -> io::Result<bool> {
    let marker = dir.join("silent-start");
    match enabled {
        Some(true) => {
            fs::create_dir_all(dir)?;
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&marker)?;
        }
        Some(false) => match fs::remove_file(&marker) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        },
        None => {}
    }
    Ok(marker.is_file())
}

#[tauri::command]
pub fn manage_silent_start(app: tauri::AppHandle, enabled: Option<bool>) -> Reply<bool> {
    let dir = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    if enabled == Some(true) && manage_startup(app.clone(), None)? {
        // An older installation may have registered the executable without the login argument.
        manage_startup(app, Some(true))?;
    }
    preference(&dir, enabled).map_err(|_| FAILED)
}

fn hide_on_login(
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    tray_ready: bool,
    silent: impl FnOnce() -> Reply<bool>,
) -> bool {
    tray_ready && args.into_iter().any(|a| a.as_ref() == LOGIN_ARG) && silent().unwrap_or(false)
}

pub fn present(app: &tauri::AppHandle, args: impl IntoIterator<Item = impl AsRef<OsStr>>) {
    if !hide_on_login(args, app.tray_by_id("sage").is_some(), || {
        manage_silent_start(app.clone(), None)
    }) {
        tray::show_main(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_preference_is_local_persistent_and_off_by_default() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("profile");
        assert!(!preference(&dir, None).unwrap());
        assert!(!dir.exists());
        assert!(preference(&dir, Some(true)).unwrap());
        assert!(preference(&dir, None).unwrap());
        assert!(!preference(&root.path().join("other"), None).unwrap());
        assert!(!preference(&dir, Some(false)).unwrap());
        assert!(!preference(&dir, Some(false)).unwrap());
        assert!(!preference(&dir, None).unwrap());
    }

    #[test]
    fn only_registered_launch_with_working_tray_and_silent_preference_hides() {
        assert!(hide_on_login([LOGIN_ARG], true, || Ok(true)));
        assert!(!hide_on_login(["sage.exe"], true, || panic!()));
        assert!(!hide_on_login([LOGIN_ARG], false, || panic!()));
        assert!(!hide_on_login([LOGIN_ARG], true, || Ok(false)));
        assert!(!hide_on_login([LOGIN_ARG], true, || Err(FAILED)));
        assert!(!hide_on_login(["--autostart-disabled"], true, || Ok(true)));
    }
}
