#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod draft;
mod model;
mod service;
mod sidecar;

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
    mijia_mcp::locale::initialize();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(service::Services::default())
        .manage(model::Streams::default())
        .invoke_handler(tauri::generate_handler![
            service::service_status,
            service::start_local,
            service::connect_shared,
            service::disconnect_service,
            service::list_graphs,
            service::get_graph,
            service::list_devices,
            service::get_device,
            agents::detect_agents,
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
