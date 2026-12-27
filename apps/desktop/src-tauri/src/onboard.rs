//! The renderer never receives the NAS bearer token, even for a saved profile.
use crate::{
    Reply, UNAVAILABLE,
    service::{self, Services},
};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use tauri::State;
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;
use url::Url;
use zeroize::Zeroizing;
#[path = "discovery.rs"]
mod discovery;
use discovery::Configured;

const STORE: &str = "credential_store";
const BAD: &str = "invalid_request";

pub(crate) fn http(timeout: u64) -> Reply<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(timeout))
        .build()
        .map_err(|_| UNAVAILABLE)
}
pub(crate) async fn send(url: &str, token: Option<&str>, body: Value) -> Reply<Value> {
    let wait = body["op"] == "wait";
    let mut addr = service::trusted_url(&service::endpoint(url)?)?;
    addr.set_path("/desktop/v1");
    let mut req = http(if wait { 400 } else { 25 })?.post(addr).json(&body);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let mut res = req.send().await.map_err(|_| UNAVAILABLE)?;
    match res.status().as_u16() {
        400 if matches!(
            body["op"].as_str(),
            Some("password" | "pair_password" | "set_password")
        ) =>
        {
            return Err("invalid_password");
        }
        401 | 403 => return Err("pair_rejected"),
        409 => return Err("password_already_set"),
        429 => return Err("password_locked"),
        200 => (),
        _ => return Err("setup_unsupported"),
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(c) = res.chunk().await.map_err(|_| UNAVAILABLE)? {
        if c.len() + bytes.len() > 65536 {
            return Err(BAD);
        }
        bytes.extend_from_slice(&c);
    }
    serde_json::from_slice(&bytes).map_err(|_| BAD)
}
fn official(raw: &str) -> Reply<Url> {
    mijia_service::gateway_url::xiaomi_display_url(raw).map_err(|_| BAD)
}

#[tauri::command]
pub fn open_xiaomi(app: tauri::AppHandle, link: String) -> Reply<()> {
    let link = official(&link)?;
    app.opener()
        .open_url(link.as_str(), None::<&str>)
        .map_err(|_| UNAVAILABLE)
}

#[tauri::command]
pub async fn account_step(
    services: State<'_, Services>,
    op: String,
    attempt: Option<String>,
    did: Option<String>,
) -> Reply<Value> {
    if !matches!(
        op.as_str(),
        "begin" | "wait" | "bind" | "cancel" | "status" | "invite"
    ) {
        return Err(BAD);
    }
    let (url, token, local, managed) = services.access().await?;
    if local && !managed {
        return Err("setup_unsupported");
    }
    let data = send(
        &url,
        Some(token.as_ref().ok_or("setup_unsupported")?.as_str()),
        json!({"op":op,"attempt":attempt,"did":did}),
    )
    .await?;
    if data["status"] == "pending" {
        official(data["qr"].as_str().ok_or(BAD)?)?;
    }
    if services.access().await?.0 != url {
        return Err("offline");
    }
    Ok(data)
}

fn entry() -> Reply<keyring::Entry> {
    keyring::Entry::new("io.github.allocnode.ohmysage", "desktop-profile-v1").map_err(|_| STORE)
}

#[tauri::command]
pub async fn remember_service(services: State<'_, Services>) -> Reply<()> {
    let (endpoint, token, local, _) = services.access().await?;
    if local {
        return Err(BAD);
    }
    tokio::task::spawn_blocking(move || {
        let text = Zeroizing::new(
            serde_json::to_string(&(endpoint, token.as_ref().map(|x| x.as_str())))
                .map_err(|_| STORE)?,
        );
        entry()?.set_password(&text).map_err(|_| STORE)
    })
    .await
    .map_err(|_| STORE)?
}

#[tauri::command]
pub async fn forget_service() -> Reply<()> {
    *PAIR_RETRY.lock().await = None;
    tokio::task::spawn_blocking(|| match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(STORE),
    })
    .await
    .map_err(|_| STORE)?
}

#[tauri::command]
pub async fn restore_service(services: State<'_, Services>) -> Reply<Value> {
    let (url, token) = tokio::task::spawn_blocking(|| {
        let text = Zeroizing::new(entry()?.get_password().map_err(|_| STORE)?);
        serde_json::from_str::<(String, Option<String>)>(&text).map_err(|_| STORE)
    })
    .await
    .map_err(|_| STORE)??;
    service::connect_shared(services, url, token).await
}

// A successful /pair consumes the invitation before MCP initialization.
// Preserve one verified exchange only long enough to retry that second step.
// It is never written to a profile, reused on another endpoint, or returned
// to the renderer. A retry does not extend the deadline.
struct PairRetry {
    endpoint: String,
    invitation: Zeroizing<String>,
    token: Zeroizing<String>,
    until: Instant,
}
static PAIR_RETRY: tokio::sync::Mutex<Option<PairRetry>> = tokio::sync::Mutex::const_new(None);

impl PairRetry {
    async fn obtain(
        previous: Option<Self>,
        endpoint: &str,
        code: &str,
        exchange: impl Future<Output = Reply<Value>>,
    ) -> Reply<Self> {
        let invitation = uuid::Uuid::parse_str(code).map_err(|_| "pair_rejected")?;
        if let Some(stored) = previous
            && stored.endpoint == endpoint
            && stored.invitation.as_str() == code
            && Instant::now() < stored.until
        {
            return Ok(stored);
        }
        let mut reply = exchange.await?;
        let Some(Value::String(token)) = reply.get_mut("token").map(Value::take) else {
            return Err(BAD);
        };
        let token = Zeroizing::new(token);
        let issued = uuid::Uuid::parse_str(&token).map_err(|_| BAD)?;
        if issued.is_nil() || issued == invitation || token.as_str() != issued.to_string() {
            return Err(BAD);
        }
        Ok(Self {
            endpoint: endpoint.into(),
            invitation: Zeroizing::new(code.into()),
            token,
            until: Instant::now() + Duration::from_secs(120),
        })
    }

    fn verified(&self, status: &Reply<Value>) -> bool {
        Instant::now() < self.until
            && matches!(status,
            Ok(data) if matches!(data["status"].as_str(), Some("idle" | "bound")))
    }
}

#[tauri::command]
pub async fn pair_service(
    services: State<'_, Services>,
    endpoint: String,
    code: String,
    password: Option<String>,
) -> Reply<Value> {
    let url = service::endpoint(&endpoint)?;
    let code = Zeroizing::new(code);
    if let Some(password) = password {
        let password = Zeroizing::new(password);
        uuid::Uuid::parse_str(&code).map_err(|_| "pair_rejected")?;
        let response = send(
            &url,
            None,
            json!({"op":"pair_password","code":code.as_str(),"password":password.as_str()}),
        )
        .await?;
        let token = crate::password::issued_token(response)?;
        if token == *code {
            return Err(BAD);
        }
        return service::connect_shared(services, url, Some(token)).await;
    }
    let mut slot = PAIR_RETRY.try_lock().map_err(|_| UNAVAILABLE)?;
    let receipt = PairRetry::obtain(
        slot.take(),
        &url,
        &code,
        send(&url, None, json!({"op":"pair","code":code.as_str()})),
    )
    .await?;
    let result =
        service::connect_shared(services, url.clone(), Some(receipt.token.to_string())).await;
    if matches!(result, Err(UNAVAILABLE)) {
        // The MCP adapter folds authentication and transport errors together.
        // Confirm this credential via a read-only status call before retaining it.
        let status = send(&url, Some(&receipt.token), json!({"op":"status"})).await;
        if receipt.verified(&status) {
            let until = receipt.until;
            *slot = Some(receipt);
            tokio::spawn(async move {
                tokio::time::sleep_until(until.into()).await;
                let mut pending = PAIR_RETRY.lock().await;
                if pending.as_ref().is_some_and(|v| v.until <= Instant::now()) {
                    *pending = None;
                }
            });
        } else if matches!(status, Err("pair_rejected")) {
            return Err("pair_rejected");
        }
    }
    result
}

#[tauri::command]
pub fn manage_startup(app: tauri::AppHandle, enabled: Option<bool>) -> Reply<bool> {
    let item = app.autolaunch();
    if let Some(enabled) = enabled {
        if enabled {
            item.enable()
        } else {
            item.disable()
        }
        .map_err(|_| "startup_failed")?;
    }
    item.is_enabled().map_err(|_| "startup_failed")
}

// Only inspect local loopback, explicit configuration and services announced
// on this link. Never submit a bearer or search an address range.
fn discover() -> (BTreeSet<String>, BTreeSet<String>) {
    let mut services = BTreeSet::new();
    let mut hosts = BTreeSet::new();
    if let Ok(d) = ServiceDaemon::new() {
        let events = ["_ohmysage._tcp.local.", "_smb._tcp.local."].map(|s| d.browse(s).ok());
        let until = Instant::now() + Duration::from_millis(1350);
        while Instant::now() < until {
            for (i, r) in events.iter().enumerate() {
                if let Some(r) = r
                    && let Ok(ServiceEvent::ServiceResolved(s)) =
                        r.recv_timeout(Duration::from_millis(50))
                {
                    for a in s.get_addresses_v4() {
                        if !a.is_private() {
                            continue;
                        }
                        if i == 0 && s.get_port() > 0 {
                            services.insert(format!("http://{a}:{}/mcp", s.get_port()));
                            if services.len() > 24 {
                                services.pop_last();
                            }
                        }
                        // A NAS with SMB disabled can still advertise Oh My Sage.
                        // These are host suggestions only, never trusted identities.
                        hosts.insert(a.to_string());
                        if hosts.len() > 32 {
                            hosts.pop_last();
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let _ = d.shutdown();
    }
    (services, hosts)
}
#[tauri::command]
pub async fn discover_services() -> Reply<Value> {
    // The welcome flow restores and verifies the saved profile first. This
    // fallback must not authenticate or contact any configured address.
    let lan = tokio::task::spawn_blocking(discover);
    let explicit = std::env::var("OH_MY_SAGE_URL")
        .ok()
        .and_then(|raw| service::endpoint(&raw).ok());
    let loopback = "http://127.0.0.1:3790";
    let healthy = if let Ok(res) = http(1)?.get(format!("{loopback}/healthz")).send().await
        && res.status().is_success()
        && res.content_length().is_some_and(|n| n < 4096)
        && let Ok(v) = res.json::<Value>().await
    {
        v["ok"] == true && v["connected"].is_boolean()
    } else {
        false
    };
    let (mut services, hosts) = lan.await.map_err(|_| UNAVAILABLE)?;
    if healthy {
        services.insert(format!("{loopback}/mcp"));
    }
    tokio::task::spawn_blocking(move || {
        Configured::load(None).suggestions(explicit, services, hosts)
    })
    .await
    .map_err(|_| UNAVAILABLE)
}

#[tauri::command]
pub async fn connect_configured(
    services: State<'_, Services>,
    endpoint: String,
    source: String,
) -> Reply<Value> {
    // Match the exact canonical pair returned by discovery. Never accept a
    // replacement origin, path, filename, or credential from the renderer.
    let (endpoint, token) = tokio::task::spawn_blocking(move || {
        Configured::load(Some(&source))
            .take(&source, &endpoint)
            .map(|token| (endpoint, token))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
    .ok_or("configured_unavailable")?;
    service::connect_shared(services, endpoint, Some(token.to_string())).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "current_thread")]
    async fn retry_is_scoped_to_one_verified_exchange_and_never_extends_it() {
        let code = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let token = uuid::Uuid::new_v4().to_string();
        let url = "http://10.0.0.2:3790/mcp";
        let initial = || PairRetry::obtain(None, url, &code, async { Ok(json!({"token":token})) });
        let denied = || std::future::ready(Err("pair_rejected"));
        let first = initial().await.unwrap();
        let until = first.until;
        let retry = PairRetry::obtain(Some(first), url, &code, denied())
            .await
            .unwrap();
        assert_eq!(retry.until, until);
        assert_eq!(retry.token.as_str(), token);
        assert!(retry.verified(&Ok(json!({"status":"idle"}))));
        assert!(retry.verified(&Ok(json!({"status":"bound"}))));
        for reply in [
            Err("pair_rejected"),
            Err(UNAVAILABLE),
            Ok(json!({})),
            Ok(json!({"status":"error"})),
        ] {
            assert!(!retry.verified(&reply));
        }
        assert!(
            PairRetry::obtain(Some(retry), url, &other, denied())
                .await
                .is_err()
        );
        assert!(
            PairRetry::obtain(
                Some(initial().await.unwrap()),
                "http://10.0.0.2:3791/mcp",
                &code,
                denied()
            )
            .await
            .is_err()
        );
        let mut expired = initial().await.unwrap();
        expired.until = Instant::now();
        assert!(
            PairRetry::obtain(Some(expired), url, &code, denied())
                .await
                .is_err()
        );
        for invalid in [
            json!([]),
            json!("invalid"),
            json!({}),
            json!({"token":"malformed"}),
            json!({"token":code}),
            json!({"token":uuid::Uuid::nil().to_string()}),
        ] {
            assert!(
                PairRetry::obtain(None, url, &code, async { Ok(invalid) })
                    .await
                    .is_err()
            );
        }
    }
    #[test]
    fn browser_only_opens_official_login() {
        assert!(official("https://account.xiaomi.com/longPolling/login?ticket=test").is_ok());
        for url in [
            "http://account.xiaomi.com/longPolling/login",
            "https://account.xiaomi.com.example.org/longPolling/login",
            "https://example.net",
            "https://account.xiaomi.com@evil.invalid/longPolling/login",
        ] {
            assert!(official(url).is_err());
        }
    }
}
