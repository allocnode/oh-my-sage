#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod draft;
mod model;
mod nas;
mod onboard;
mod password;
mod service;
mod sidecar;
mod tray;

use serde_json::Value;
use tauri::{Manager, RunEvent};

type Reply<T> = Result<T, &'static str>;
const UNAVAILABLE: &str = "unavailable";

// Run the existing pure domain code outside the event loop. An open profile
// cannot affect a rehearsal; the function never obtains a service handle.
async fn rehearse(run: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Reply<Value> {
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = SLOT.try_acquire().map_err(|_| "simulation_failed")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        run()
    })
    .await
    .map_err(|_| "simulation_failed")?
    .map_err(|_| "simulation_failed")
}

#[tauri::command]
async fn simulate_rule(graph: Value, scenario: Value) -> Reply<Value> {
    rehearse(move || mijia_service::simulation::simulate(&graph, &scenario)).await
}

#[tauri::command]
async fn compare_rules(before: Value, after: Value, scenario: Value) -> Reply<Value> {
    rehearse(move || mijia_service::simulation::compare(&before, &after, &scenario)).await
}

fn main() {
    if nas::askpass() {
        return;
    }
    mijia_mcp::locale::initialize();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .manage(service::Services::default())
        .manage(model::Streams::default())
        .setup(tray::setup)
        .on_window_event(tray::window_event)
        .invoke_handler(tauri::generate_handler![
            service::service_status,
            service::start_local,
            password::connect_with_password,
            onboard::connect_configured,
            service::disconnect_service,
            service::list_graphs,
            service::get_graph,
            service::list_devices,
            service::get_device,
            service::home::home_tools,
            service::home::home_read,
            service::home::home_preview,
            service::home::home_confirm,
            agents::detect_agents,
            agents::agent_stream,
            agents::agent_models,
            nas::nas_fingerprint,
            nas::nas_probe,
            nas::nas_install,
            nas::nas_manual,
            onboard::discover_services,
            onboard::pair_service,
            onboard::remember_service,
            onboard::restore_service,
            onboard::forget_service,
            onboard::account_step,
            onboard::open_xiaomi,
            onboard::manage_startup,
            service::start_managed,
            service::reopen_service,
            draft::export_compose,
            draft::export_draft,
            model::model_stream,
            model::cancel_stream,
            service::agent_read,
            simulate_rule,
            compare_rules,
        ])
        .build(tauri::generate_context!())
        .expect("cannot initialize Oh My Sage")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<service::Services>().worker.stop();
            }
        });
}
