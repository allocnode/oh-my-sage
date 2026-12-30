use mijia_mcp::client::{Client, Tools};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use tauri::State;
use tokio::sync::RwLock;
use url::{Host, Url};

use crate::{Reply, UNAVAILABLE, sidecar};
#[path = "home.rs"]
pub(crate) mod home;

const INVALID: &str = "invalid_response";
const OFFLINE: &str = "offline";

struct Session {
    id: uuid::Uuid,
    local: bool,
    endpoint: String,
    token: Option<zeroize::Zeroizing<String>>,
    managed: bool,
    client: Client,
    confirmation: tokio::sync::Mutex<Option<home::Pending>>,
}

#[derive(Default)]
pub struct Services {
    // Concurrent reads share one profile. A profile change is exclusive.
    active: RwLock<Option<Session>>,
    pub worker: sidecar::Local,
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

impl Session {
    async fn open(endpoint: String, token: Option<String>, local: bool) -> Reply<(Self, Value)> {
        let client = Client::connect(&endpoint, token.clone())
            .await
            .map_err(|_| UNAVAILABLE)?;
        let session = Self {
            id: uuid::Uuid::new_v4(),
            managed: false,
            token: token.map(zeroize::Zeroizing::new),
            endpoint,
            local,
            client,
            confirmation: Default::default(),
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

    async fn contracted_read(&self, name: &str, args: Value) -> Reply<Value> {
        if name == "mijia_get_device"
            && args["evidence"] == true
            && !self
                .client
                .supports_device_evidence()
                .await
                .map_err(|_| UNAVAILABLE)?
        {
            return Err("evidence_unsupported");
        }
        self.client.call(name, args).await.map_err(|_| UNAVAILABLE)
    }

    async fn status(&self) -> Reply<Value> {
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
            "connected":value["connected"].as_bool().ok_or(INVALID)?,
            "responsive":value["responsive"].as_bool().ok_or(INVALID)?,
        });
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

#[tauri::command]
pub async fn service_status(services: State<'_, Services>) -> Reply<Value> {
    let failed = {
        let active = services.active.read().await;
        let Some(session) = active.as_ref() else {
            return Ok(offline());
        };
        if session.local && !services.worker.running() {
            return Err(UNAVAILABLE);
        }
        match session.status().await {
            Err(UNAVAILABLE) => session.id,
            other => return other,
        }
    };
    // The NAS may have restarted or expired an idle MCP session. Reopen
    // only that transport. A concurrent disconnect or profile change wins.
    let mut active = services.active.write().await;
    let Some(current) = active.as_ref() else {
        return Ok(offline());
    };
    if current.id != failed {
        return current.status().await;
    }
    if current.local && !services.worker.running() {
        return Err(UNAVAILABLE);
    }
    reconnect(&mut active).await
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
    let managed = current.managed;
    let pair = Session::open(
        current.endpoint.clone(),
        current.token.as_deref().cloned(),
        current.local,
    )
    .await?;
    Ok(replace(active, pair, managed).await)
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
    services.worker.stop();
    Ok(replace(&mut active, pair, false).await)
}

#[tauri::command]
pub async fn start_local(services: State<'_, Services>) -> Reply<Value> {
    start_worker(&services, None).await
}
#[tauri::command]
pub async fn start_managed(app: tauri::AppHandle, services: State<'_, Services>) -> Reply<Value> {
    use tauri::Manager;
    let path = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "account_storage")?
        .join("local");
    start_worker(&services, Some(path)).await
}
#[tauri::command]
pub async fn reopen_service(app: tauri::AppHandle, services: State<'_, Services>) -> Reply<Value> {
    let (url, token, local, managed) = services.access().await?;
    if local && managed {
        disconnect_service(services.clone()).await?;
        return start_managed(app, services).await;
    }
    if local {
        return Err(OFFLINE);
    }
    connect_shared(services, url, token.map(|s| s.to_string())).await
}
pub(crate) type Access = (String, Option<zeroize::Zeroizing<String>>, bool, bool);
impl Services {
    pub(crate) fn background(&self) -> bool {
        self.active
            .try_read()
            .is_ok_and(|v| v.as_ref().is_some_and(|s| s.managed))
    }
    pub(crate) async fn access(&self) -> Reply<Access> {
        let active = self.active.read().await;
        let s = active.as_ref().ok_or(OFFLINE)?;
        Ok((s.endpoint.clone(), s.token.clone(), s.local, s.managed))
    }
}
async fn start_worker(services: &Services, dir: Option<std::path::PathBuf>) -> Reply<Value> {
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
    if active.as_ref().is_some_and(|s| s.local) {
        if let Some(old) = active.take() {
            old.client.close().await;
        }
        services.worker.stop();
    }
    let token = uuid::Uuid::new_v4().to_string();
    let receiver = services.worker.spawn(&token, dir.as_deref())?;
    let attempt = async {
        let url = sidecar::endpoint(receiver).await?;
        Session::open(url, Some(token), true).await
    }
    .await;
    let pair = attempt.inspect_err(|_| services.worker.stop())?;
    Ok(replace(&mut active, pair, dir.is_some()).await)
}

#[tauri::command]
pub async fn disconnect_service(services: State<'_, Services>) -> Reply<Value> {
    let mut active = services.active.write().await;
    if let Some(session) = active.take() {
        // End this client's MCP transport, never the shared gateway session.
        session.client.close().await;
    }
    services.worker.stop();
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
    agent_read(
        services,
        "mijia_get_devices".into(),
        json!({"response_format":"json"}),
    )
    .await
}

#[tauri::command]
pub async fn get_graph(services: State<'_, Services>, id: String) -> Reply<Value> {
    let active = services.active.read().await;
    let mut page = active
        .as_ref()
        .ok_or(OFFLINE)?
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
    // Preserve compatibility only for the pre-existing shared list views.
    // All detailed results sent to the model require a valid output schema.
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
