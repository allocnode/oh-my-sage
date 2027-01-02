use mijia_mcp::client::{Client, Tools};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf, time::Duration};
use tauri::State;
use tokio::sync::RwLock;
use url::{Host, Url};

use crate::{Reply, UNAVAILABLE, sidecar};
#[path = "editor.rs"]
pub(crate) mod editor;
#[path = "home.rs"]
pub(crate) mod home;
#[path = "supervisor.rs"]
pub(crate) mod supervisor;
use supervisor::{Phase, Supervisor};

const INVALID: &str = "invalid_response";
const OFFLINE: &str = "offline";

struct Session {
    id: uuid::Uuid,
    transport: u64,
    local: bool,
    endpoint: String,
    token: Option<zeroize::Zeroizing<String>>,
    managed: bool,
    binding_restart: bool,
    client: Client,
    capabilities: tokio::sync::OnceCell<(Vec<String>, bool)>,
    editor_mode: tokio::sync::OnceCell<editor::Mode>,
    confirmation: tokio::sync::Mutex<Option<home::Pending>>,
}

#[derive(Default)]
pub struct Services {
    // Concurrent reads share one profile. A profile change is exclusive.
    active: RwLock<Option<Session>>,
    worker: sidecar::Local,
    supervisor: Supervisor,
}

pub(crate) fn local_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        None => false,
    }
}

pub(crate) fn trusted_url(raw: &str) -> Reply<Url> {
    let invalid = "invalid_endpoint";
    if raw.len() > 2048
        || raw.contains(['@', '\\', '?', '#'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid);
    }
    let url = Url::parse(raw).map_err(|_| invalid)?;
    if url.host().is_none()
        || !raw.split_once("://").is_some_and(|(scheme, rest)| {
            scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
        })
        || !(url.scheme() == "https" || url.scheme() == "http" && local_host(&url))
        || url.port() == Some(0)
    {
        return Err(invalid);
    }
    Ok(url)
}

pub(crate) fn endpoint(raw: &str) -> Reply<String> {
    let mut url = trusted_url(raw)?;
    if !matches!(url.path(), "/" | "/mcp" | "/mcp/") {
        return Err("invalid_endpoint");
    }
    url.set_path("/mcp");
    Ok(url.to_string())
}

pub(crate) fn validate_token(token: Option<String>) -> Reply<Option<String>> {
    let token = token.filter(|s| !s.is_empty());
    if token
        .as_ref()
        .is_some_and(|s| s.len() > 4096 || !s.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err("invalid_token");
    }
    Ok(token)
}

// Normalize only known legacy extensions before the normal output contract.
// Unknown fields, malformed replies and truncated reads are never sent to a model.
fn detail(name: &str, mut page: Value) -> Reply<Value> {
    let object = page.as_object_mut().ok_or(INVALID)?;
    match name {
        "mijia_get_graph" => {
            object.remove("hubKey");
        }
        "mijia_get_device" => {
            object.remove("readings");
            for item in object
                .get_mut("devices")
                .and_then(Value::as_array_mut)
                .ok_or(INVALID)?
            {
                let row = item.as_object_mut().ok_or(INVALID)?;
                for k in [
                    "category",
                    "categorySource",
                    "categoryName",
                    "categoryGroup",
                    "aliases",
                    "favorite",
                    "capabilities",
                ] {
                    row.remove(k);
                }
            }
        }
        _ => return Err(INVALID),
    }
    mijia_mcp::client::valid_output(name, &page)
        .then_some(page)
        .ok_or(INVALID)
}

impl Session {
    // One shared, successful tools/list per MCP session. Failed loads can retry.
    async fn capabilities(&self) -> Reply<&(Vec<String>, bool)> {
        self.capabilities
            .get_or_try_init(|| async { self.client.capabilities().await.map_err(|_| UNAVAILABLE) })
            .await
    }

    async fn open(endpoint: String, token: Option<String>, local: bool) -> Reply<(Self, Value)> {
        let client = Client::connect(&endpoint, token.clone())
            .await
            .map_err(|_| UNAVAILABLE)?;
        let session = Self {
            id: uuid::Uuid::new_v4(),
            transport: 0,
            managed: false,
            binding_restart: false,
            token: token.map(zeroize::Zeroizing::new),
            endpoint,
            local,
            client,
            confirmation: Default::default(),
            capabilities: Default::default(),
            editor_mode: Default::default(),
        };
        match session.status().await {
            Ok(status) => Ok((session, status)),
            Err(error) => {
                session.client.close().await;
                Err(error)
            }
        }
    }

    // The legacy service has a broader response schema. Its dedicated reader
    // rejects all writes, authentication and identity changes. Project only the
    // fields we expose; never pass through a transport error or raw credentials.
    async fn read(&self, name: &str, args: Value) -> Reply<Value> {
        let row = self
            .client
            .shared_reader()
            .call(name, args)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !row.is_object() || row["truncated"] == true {
            return Err(INVALID);
        }
        Ok(row)
    }

    async fn contracted_read(&self, name: &str, mut args: Value) -> Reply<Value> {
        if name == "mijia_get_device" && args["evidence"] == true {
            if !self.capabilities().await?.1 {
                return Err("evidence_unsupported");
            }
        } else if matches!(name, "mijia_get_graph" | "mijia_get_device") {
            if args.get("evidence") == Some(&Value::Bool(false)) && name == "mijia_get_device" {
                args.as_object_mut().ok_or(INVALID)?.remove("evidence");
            }
            return detail(name, self.read(name, args).await?);
        }
        self.client.call(name, args).await.map_err(|_| UNAVAILABLE)
    }

    async fn status(&self) -> Reply<Value> {
        if self.binding_restart {
            return Err("service_starting");
        }
        let value = tokio::time::timeout(
            Duration::from_secs(10),
            self.read("mijia_status", json!({"verify":true})),
        )
        .await
        .map_err(|_| UNAVAILABLE)??;
        let mut result = json!({
            "mode":if self.local {"local"} else {"shared"},
            "endpoint":self.endpoint,
            "managed":self.managed,
            "editorSession":self.id.to_string(),
            "connected":value["connected"].as_bool().ok_or(INVALID)?,
            "responsive":value["responsive"].as_bool().ok_or(INVALID)?,
        });
        if let Some(info) = crate::login_log::diagnostic(&value) {
            result["loginDiagnostic"] = json!(info);
        }
        if let Some(ms) = value["latencyMs"].as_u64() {
            result["latencyMs"] = json!(ms);
        }
        if let Some(state @ ("pending" | "active" | "paused" | "stopped")) =
            value["autoLogin"].as_str()
        {
            result["autoLogin"] = json!(state);
            if state == "pending"
                && let Some(seconds) = value["retryAfterSeconds"].as_u64()
            {
                result["retryAfterSeconds"] = json!(seconds);
            }
        }
        Ok(result)
    }
}

fn offline() -> Value {
    json!({"mode":"offline","connected":false,"responsive":false})
}

pub(crate) fn managed_path(app: &tauri::AppHandle) -> Reply<PathBuf> {
    use tauri::Manager;
    Ok(app
        .path()
        .app_local_data_dir()
        .map_err(|_| "account_storage")?
        .join("local"))
}

#[tauri::command]
pub fn login_diagnostics(services: State<'_, Services>) -> String {
    services.worker.login.export()
}

#[tauri::command]
pub async fn service_status(services: State<'_, Services>, passive: Option<bool>) -> Reply<Value> {
    let start = std::time::Instant::now();
    let result = check_service(&services, passive).await;
    if passive != Some(true) {
        services.worker.login.record("verify", start, &result);
    }
    result
}

async fn check_service(services: &Services, passive: Option<bool>) -> Reply<Value> {
    let failed = {
        let active = services.active.read().await;
        let Some(session) = active.as_ref() else {
            return Ok(offline());
        };
        // The supervisor owns local child recovery. A NAS can restart
        // independently, invalidating an otherwise healthy MCP transport.
        if passive == Some(true) && session.local {
            return session.status().await;
        }
        if !session.local || services.worker.running() {
            match session.status().await {
                Err(UNAVAILABLE) => (),
                other => return other,
            }
        }
        (session.id, session.transport)
    };
    // Only one status check replaces a failed transport. A newer selection wins.
    let mut active = services.active.write().await;
    let Some(current) = active.as_ref() else {
        return Ok(offline());
    };
    if failed != (current.id, current.transport) {
        return current.status().await;
    }
    if current.local && !services.worker.running() {
        if current.managed {
            // The supervisor owns automatic recovery and its retry budget.
            return Err(UNAVAILABLE);
        }
        return launch(services, &mut active, None).await;
    }
    reconnect(&mut active).await
}

#[tauri::command]
pub async fn connect_shared(
    services: State<'_, Services>,
    endpoint: String,
    token: Option<String>,
) -> Reply<Value> {
    let url = self::endpoint(&endpoint)?;
    let token = validate_token(token)?;
    let mut active = services.active.write().await;
    let pair = Session::open(url, token, false).await?;
    services.stop();
    Ok(replace(&mut active, pair, false).await)
}

#[tauri::command]
pub async fn start_local(services: State<'_, Services>) -> Reply<Value> {
    start_worker(&services, None).await
}

#[tauri::command]
pub async fn start_managed(app: tauri::AppHandle, services: State<'_, Services>) -> Reply<Value> {
    start_worker(&services, Some(managed_path(&app)?)).await
}

#[tauri::command]
pub async fn reopen_service(app: tauri::AppHandle, services: State<'_, Services>) -> Reply<Value> {
    let start = std::time::Instant::now();
    let result = reopen(&app, &services).await;
    services.worker.login.record("reopen", start, &result);
    result
}

async fn reopen(app: &tauri::AppHandle, services: &Services) -> Reply<Value> {
    let mut active = services.active.write().await;
    match active.as_ref().ok_or(OFFLINE)? {
        current if !current.local => reconnect(&mut active).await,
        // Provisioning exits the helper after binding. It may already have
        // been restored by the supervisor while the UI was reconnecting.
        current if current.managed && services.worker.running() => reconnect(&mut active).await,
        current if current.managed => restart(services, &mut active, managed_path(app)?).await,
        _ => Err(OFFLINE),
    }
}

#[tauri::command]
pub async fn restart_worker(app: tauri::AppHandle, services: State<'_, Services>) -> Reply<Value> {
    let mut active = services.active.write().await;
    if !active.as_ref().is_some_and(|s| s.local && s.managed) {
        return Err(OFFLINE);
    }
    restart(&services, &mut active, managed_path(&app)?).await
}

async fn restart(services: &Services, active: &mut Option<Session>, dir: PathBuf) -> Reply<Value> {
    let result = launch(services, active, Some(dir)).await;
    services.supervisor.reset(if result.is_ok() {
        Phase::Running
    } else {
        Phase::Failed
    });
    result
}

pub(crate) type Access = (String, Option<zeroize::Zeroizing<String>>, bool, bool);

fn hub_ready(status: &Value) -> Reply<bool> {
    match (
        status["connected"].as_bool(),
        status["responsive"].as_bool(),
    ) {
        (Some(true), Some(true)) => Ok(true),
        (Some(false), Some(false))
            if !matches!(status["autoLogin"].as_str(), Some("pending" | "active")) =>
        {
            Ok(false)
        }
        _ => Err("hub_busy"),
    }
}
impl Services {
    pub(crate) fn login_log(&self) -> &crate::login_log::LoginLog {
        &self.worker.login
    }

    // A successful local bind schedules this exact helper to exit. It can
    // still answer MCP requests for a moment, using the previous binding.
    pub(crate) async fn mark_bound(&self, id: uuid::Uuid) -> Reply<()> {
        let mut active = self.active.write().await;
        let current = active
            .as_mut()
            .filter(|s| s.id == id && s.local && s.managed)
            .ok_or(OFFLINE)?;
        current.binding_restart = true;
        Ok(())
    }

    async fn disconnect(&self) {
        let mut active = self.active.write().await;
        if let Some(session) = active.take() {
            // End this client's MCP transport, never the shared gateway session.
            session.client.close().await;
        }
        self.stop();
    }

    fn stop(&self) {
        self.worker.stop();
        self.supervisor.reset(Phase::Stopped)
    }

    pub(crate) fn shutdown(&self) {
        self.worker.shutdown();
        self.supervisor.shutdown()
    }

    pub(crate) fn background(&self) -> bool {
        // A write lock during login/reconnection is not a request to quit.
        self.worker.managed()
            || matches!(self.supervisor.phase(), Phase::Running | Phase::Recovering)
    }

    pub(crate) async fn access(&self) -> Reply<Access> {
        self.session_access().await.map(|(_, access)| access)
    }

    pub(crate) async fn supports_hub_login(&self, id: uuid::Uuid) -> Reply<()> {
        let active = self.active.read().await;
        let session = active.as_ref().filter(|s| s.id == id).ok_or(OFFLINE)?;
        if session
            .token
            .as_deref()
            .and_then(|value| value.strip_prefix("mg1.")?.split_once('.'))
            .is_some_and(|(_, key)| key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err("setup_unsupported");
        }
        if session
            .capabilities()
            .await?
            .0
            .iter()
            .any(|name| name == "mijia_auth")
        {
            Ok(())
        } else {
            Err("setup_unsupported")
        }
    }

    pub(crate) async fn sign_in_hub(
        &self,
        id: uuid::Uuid,
        did: &str,
        ip: std::net::Ipv4Addr,
        grant: &[u8],
    ) -> Reply<()> {
        let active = self.active.read().await;
        let session = active.as_ref().filter(|s| s.id == id).ok_or(OFFLINE)?;
        if hub_ready(&session.status().await?)? {
            return Ok(());
        }
        let code = mijia_gateway::cloud::gateway_code(grant, did, ip)
            .await
            .map_err(|e| match e {
                mijia_service::Error::Disconnected | mijia_service::Error::Protocol(_) => {
                    "xiaomi_network"
                }
                _ => "xiaomi_login",
            })?;
        if hub_ready(&session.status().await?)? {
            return Ok(());
        }
        // Recheck the real session even if the acknowledgement was lost.
        let _ = session.client.login_once(ip, code).await;
        match session.status().await {
            Ok(status) if status["connected"] == true && status["responsive"] == true => Ok(()),
            _ => Err("legacy_signin_failed"),
        }
    }

    pub(crate) async fn session_access(&self) -> Reply<(uuid::Uuid, Access)> {
        let active = self.active.read().await;
        let s = active.as_ref().ok_or(OFFLINE)?;
        if s.local && !self.worker.running() {
            return Err(OFFLINE);
        }
        Ok((
            s.id,
            (s.endpoint.clone(), s.token.clone(), s.local, s.managed),
        ))
    }
}

async fn replace(
    active: &mut Option<Session>,
    (mut session, mut status): (Session, Value),
    managed: bool,
) -> Value {
    session.managed = managed;
    status["managed"] = json!(managed);
    if let Some(old) = active.replace(session) {
        old.client.close().await;
    }
    status
}

async fn reconnect(active: &mut Option<Session>) -> Reply<Value> {
    let current = active.as_ref().ok_or(OFFLINE)?;
    if current.binding_restart {
        return Err("service_starting");
    }
    let managed = current.managed;
    let (mut next, mut status) = Session::open(
        current.endpoint.clone(),
        current.token.as_deref().cloned(),
        current.local,
    )
    .await?;
    // This is the same profile. Keep its in-progress drawing, while
    // dropping stale capabilities and any uncommitted confirmation.
    next.id = current.id;
    next.transport = current.transport.wrapping_add(1);
    status["editorSession"] = json!(next.id.to_string());
    Ok(replace(active, (next, status), managed).await)
}

async fn start_worker(services: &Services, dir: Option<PathBuf>) -> Reply<Value> {
    let mut active = services.active.write().await;
    if let Some(current) = active
        .as_ref()
        .filter(|s| s.local && s.managed == dir.is_some())
        && services.worker.running()
    {
        return match current.status().await {
            Err(UNAVAILABLE) => reconnect(&mut active).await,
            other => other,
        };
    }
    let managed = dir.is_some();
    let result = launch(services, &mut active, dir).await;
    if result.is_ok() {
        services.supervisor.reset(if managed {
            Phase::Running
        } else {
            Phase::Stopped
        });
    }
    result
}

async fn launch(
    services: &Services,
    active: &mut Option<Session>,
    dir: Option<PathBuf>,
) -> Reply<Value> {
    // Keep the profile even after a failed restart so the next check can
    // recover it. The previous helper must release its account lock first.
    services.worker.stop();
    let token = uuid::Uuid::new_v4().to_string();
    let receiver = services.worker.spawn(&token, dir.as_deref())?;
    let attempt = async {
        let url = sidecar::endpoint(receiver).await?;
        Session::open(url, Some(token), true).await
    }
    .await;
    let pair = attempt.inspect_err(|_| services.worker.stop())?;
    Ok(replace(active, pair, dir.is_some()).await)
}

#[tauri::command]
pub async fn disconnect_service(services: State<'_, Services>) -> Reply<Value> {
    services.disconnect().await;
    Ok(offline())
}

#[derive(Serialize, Deserialize)]
struct Graph {
    id: String,
    name: String,
    enable: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    did: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    online: Option<bool>,
}

fn list<T: serde::de::DeserializeOwned + Serialize>(
    mut value: Value,
    key: &str,
    id: impl Fn(&T) -> &str,
) -> Reply<Value> {
    let rows: Vec<T> = serde_json::from_value(value[key].take()).map_err(|_| INVALID)?;
    let mut seen = HashSet::new();
    if value["count"].as_u64() != Some(rows.len() as u64)
        || rows.iter().map(id).any(|k| k.is_empty() || !seen.insert(k))
    {
        return Err(INVALID);
    }
    Ok(json!({"count":rows.len(), (key):rows}))
}

#[tauri::command]
pub async fn list_graphs(services: State<'_, Services>) -> Reply<Value> {
    agent_read(
        services,
        "mijia_get_graphs".into(),
        json!({"response_format":"json"}),
    )
    .await
}

#[tauri::command]
pub async fn list_devices(services: State<'_, Services>) -> Reply<Value> {
    let active = services.active.read().await;
    let session = active.as_ref().ok_or(OFFLINE)?;
    match editor::directory(session).await {
        Ok(raw) => library_rows(raw),
        // Some older installations grant read access only to the compact list.
        Err(_) => list(
            session
                .read("mijia_get_devices", json!({"response_format":"json"}))
                .await?,
            "devices",
            |d: &Device| &d.did,
        ),
    }
}

fn library_rows(value: Value) -> Reply<Value> {
    let devices = value["devList"].as_object().ok_or(INVALID)?;
    let mut items = Vec::with_capacity(devices.len());
    for (did, device) in devices {
        if did.is_empty() || !device.is_object() {
            return Err(INVALID);
        }
        let mut row = mijia_service::query::pick(
            device,
            &["name", "modelName", "model", "roomName", "urn", "icon"],
        );
        row.retain(|_, field| field.is_string());
        row.insert("did".into(), json!(did));
        if let Some(online) = device["online"].as_bool() {
            row.insert("online".into(), json!(online));
        }
        items.push(Value::Object(row));
    }
    let mut directory = json!({"count":items.len(),"devices":items});
    if value["automation"].is_object() {
        directory["automation"] = value["automation"].clone();
    }
    Ok(directory)
}

#[tauri::command]
pub async fn get_graph(services: State<'_, Services>, id: String) -> Reply<Value> {
    let active = services.active.read().await;
    active.as_ref().ok_or(OFFLINE)?.graph_page(&id).await
}

impl Session {
    async fn graph_page(&self, id: &str) -> Reply<Value> {
        let mut page = self
            .read(
                "mijia_get_graph",
                json!({"id":id,"detail":"full","response_format":"json"}),
            )
            .await?;
        if page["graph"]["id"] != id || !page["graph"]["nodes"].is_array() {
            return Err(INVALID);
        }
        let mut result = json!({"graph":page["graph"].take()});
        for key in ["hash", "layoutHash"] {
            if let Some(hash) = page[key].as_str() {
                result[key] = json!(hash);
            }
        }
        Ok(result)
    }
}

#[tauri::command]
pub async fn get_device(services: State<'_, Services>, did: String) -> Reply<Value> {
    let active = services.active.read().await;
    let page = active
        .as_ref()
        .ok_or(OFFLINE)?
        .contracted_read(
            "mijia_get_device",
            json!({
                "dids":[did],"detail":"full","evidence":true,"response_format":"json"
            }),
        )
        .await?;
    if page["count"] != 1
        || page["devices"].as_array().map(Vec::len) != Some(1)
        || page["devices"][0]["did"] != did
        || page["truncated"] == true
        || !page["devices"][0]["evidence"]["items"].is_array()
    {
        return Err(INVALID);
    }
    Ok(page)
}

// Keep the desktop agent's authority independent of the model's tool list.
// No generic API, authentication, edits (even in dry-run mode) or local reads.
const AGENT_READS: [&str; 12] = [
    "mijia_get_devices",
    "mijia_get_device",
    "mijia_get_graphs",
    "mijia_get_graph",
    "mijia_query_rules",
    "mijia_get_log",
    "mijia_check_layout",
    "mijia_get_variables",
    "mijia_get_variable_value",
    "mijia_get_variable_config",
    "mijia_validate_graph",
    "mijia_validate_graph_capabilities",
];

fn check_request(name: &str, args: &Value) -> Reply<()> {
    if !(AGENT_READS.contains(&name) || home::OBSERVATIONS.contains(&name))
        || !args.is_object()
        || args.get("local").is_some()
        || args.get("allowHa").is_some_and(|v| v != false)
        || args.get("execute").is_some()
        || args.to_string().len() > 1024 * 1024
    {
        return Err("invalid_request");
    }
    Ok(())
}

#[tauri::command]
pub async fn agent_read(services: State<'_, Services>, name: String, args: Value) -> Reply<Value> {
    check_request(&name, &args)?;
    let active = services.active.read().await;
    let session = active.as_ref().ok_or(OFFLINE)?;
    // Project list views and enforce the output schema for detailed reads.
    match name.as_str() {
        "mijia_get_devices" => list(session.read(&name, args).await?, "devices", |d: &Device| {
            &d.did
        }),
        "mijia_get_graphs" => list(session.read(&name, args).await?, "graphs", |g: &Graph| {
            &g.id
        }),
        _ => session.contracted_read(&name, args).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_only_requests_a_new_code_after_confirmed_disconnection() {
        let mut status = json!({"connected":false,"responsive":false,"autoLogin":"stopped"});
        assert_eq!(hub_ready(&status), Ok(false));
        status["autoLogin"] = json!("pending");
        assert_eq!(hub_ready(&status), Err("hub_busy"));
        status["connected"] = json!(true);
        assert_eq!(hub_ready(&status), Err("hub_busy"));
        status["responsive"] = json!(true);
        assert_eq!(hub_ready(&status), Ok(true));
        assert_eq!(hub_ready(&Value::Null), Err("hub_busy"));
    }
    #[test]
    fn library_keeps_physical_identity_without_editor_or_account_fields() {
        let value = library_rows(json!({"devList":{"a":{
            "did":"other","model":"demo.remote.a","urn":"urn:miot-spec-v2:device:switch:id",
            "name":"Desk light","icon":"./catalog/demo.remote.a","online":false,
            "specV2Access":true,"owner":"irrelevant"
        }}}))
        .unwrap();
        assert_eq!(value["count"], 1);
        let device = &value["devices"][0];
        assert_eq!(device["did"], "a");
        assert_eq!(device["model"], "demo.remote.a");
        assert_eq!(device["online"], false);
        assert_eq!(device["icon"], "./catalog/demo.remote.a");
        assert!(device.get("specV2Access").is_none() && device.get("owner").is_none());
    }

    #[test]
    fn agent_cannot_write_or_call_arbitrary_gateway_methods() {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/mcp/catalog.json"))
                .unwrap();
        for name in AGENT_READS {
            assert!(catalog["tools"].as_array().unwrap().iter().any(|tool| {
                tool["name"] == name && tool["annotations"]["readOnlyHint"] == true
            }));
        }
        assert!(check_request("mijia_get_graphs", &json!({})).is_ok());
        assert!(check_request("mijia_get_device", &json!({"local":true})).is_err());
        for name in [
            "mijia_auth",
            "mijia_disconnect",
            "mijia_call_api",
            "mijia_update_graph",
            "mijia_set_variable",
            "mijia_climate",
            "mijia_camera_ptz",
            "mijia_device_preferences",
            "mijia_control",
        ] {
            assert!(check_request(name, &json!({"dryRun":true})).is_err());
        }
    }
    #[test]
    fn only_explicit_mcp_endpoints_and_no_url_credentials() {
        for raw in [
            "http://localhost:3790",
            "https://server.example.org/mcp/",
            "http://[::1]:3790/mcp",
            "http://10.0.0.3:3790/mcp",
        ] {
            assert!(endpoint(raw).unwrap().ends_with("/mcp"));
        }
        for raw in [
            "file:///sample",
            "http://host.invalid/mcp",
            "http://10.0.0.1/private",
            "https://server.example.org/mcp?token=sample",
            "http://user@localhost",
            "http://localhost:0",
        ] {
            assert_eq!(endpoint(raw).unwrap_err(), "invalid_endpoint");
        }
        assert_eq!(
            validate_token(Some("a\nb".into())).unwrap_err(),
            "invalid_token"
        );
    }

    #[test]
    fn project_legacy_details_without_loosening_the_model_contract() {
        let graph = "mijia_get_graph";
        let devices = "mijia_get_device";
        assert_eq!(
            detail(graph, json!({"hash":"abc","hubKey":"hidden"})),
            Ok(json!({"hash":"abc"}))
        );
        let page = json!({"count":1,"notFound":[],"devices":[{"did":"1","found":true,
            "category":"light","favorite":false,"aliases":["secret"],"capabilities":{}}],"readings":[]});
        assert_eq!(
            detail(devices, page),
            Ok(json!({"count":1,"notFound":[],
            "devices":[{"did":"1","found":true}]}))
        );
        assert_eq!(
            detail(graph, json!({"hash":"abc","unrecognized":"hidden"})),
            Err(INVALID)
        );
        assert_eq!(
            detail(
                devices,
                json!({"count":1,"notFound":[],"devices":[{"did":"1"}]})
            ),
            Err(INVALID)
        );
    }

    #[test]
    fn project_legacy_pages_and_reject_incomplete_or_ambiguous_lists() {
        let devices = |v| list(v, "devices", |d: &Device| &d.did);
        let valid = json!({"count":1,"devices":[{"did":"example","online":false,"unrelated":"data"}],"hubKey":"not returned"});
        assert_eq!(
            devices(valid).unwrap(),
            json!({"count":1,"devices":[{"did":"example","online":false}]})
        );
        assert!(devices(json!({"count":3,"devices":[]})).is_err());
        assert!(
            devices(json!({"count":2,"devices":[{"did":"example"},{"did":"example"}]})).is_err()
        );
    }
}
