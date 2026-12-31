use crate::service::{
    Services,
    supervisor::{self, Phase},
};
use mijia_service::language::{Language, current};
use tauri::{
    Manager, Window, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
pub fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    supervisor::start(app.handle().clone());
    // A missing notification area must not strand a hidden window.
    let _ = install(app);
    crate::startup::present(app.handle(), std::env::args_os().skip(1));
    Ok(())
}

fn install(app: &tauri::App) -> tauri::Result<()> {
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
        TrayIconBuilder::with_id("sage")
            .icon(icon.clone())
            .tooltip("Oh My Sage")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    show_main(tray.app_handle());
                }
            })
            .on_menu_event(|app, e| match e.id().as_ref() {
                "open" => show_main(app),
                "quit" => app.exit(0),
                _ => (),
            })
            .build(app)?;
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

pub(crate) fn status(app: &tauri::AppHandle, phase: Phase) {
    let Some(tray) = app.tray_by_id("sage") else {
        return;
    };
    let zh = current() == Language::Chinese;
    let title = match phase {
        Phase::Stopped => "Oh My Sage",
        Phase::Running if zh => "Oh My Sage · 本机服务运行中",
        Phase::Running => "Oh My Sage · Local service running",
        Phase::Recovering if zh => "Oh My Sage · 正在恢复本机服务",
        Phase::Recovering => "Oh My Sage · Restarting local service",
        Phase::Failed if zh => "Oh My Sage · 本机服务已停止，打开应用重试",
        Phase::Failed => "Oh My Sage · Local service stopped. Open to retry.",
    };
    let _ = tray.set_tooltip(Some(title));
}
