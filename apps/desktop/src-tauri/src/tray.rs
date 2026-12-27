use crate::service::Services;
use mijia_service::language::{Language, current};
use tauri::{
    Manager, Window, WindowEvent,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};
pub fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let zh = current() == Language::Chinese;
    let open = MenuItem::with_id(
        app,
        "open",
        if zh {
            "打开 Oh My Sage"
        } else {
            "Show Oh My Sage"
        },
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        if zh {
            "退出并停止本机服务"
        } else {
            "Quit and stop local service"
        },
        true,
        None::<&str>,
    )?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    if let Some(icon) = app.default_window_icon() {
        // Desktops without a notification area keep the normal close behaviour.
        let _ = TrayIconBuilder::with_id("sage")
            .icon(icon.clone())
            .tooltip("Oh My Sage")
            .menu(&menu)
            .on_menu_event(|app, e| match e.id().as_ref() {
                "open" => {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ = w.set_focus();
                    }
                }
                "quit" => app.exit(0),
                _ => (),
            })
            .build(app);
    }
    Ok(())
}
pub fn window_event(w: &Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event
        && w.label() == "main"
        && w.app_handle().tray_by_id("sage").is_some()
        && w.state::<Services>().background()
        && w.hide().is_ok()
    {
        api.prevent_close()
    }
}
