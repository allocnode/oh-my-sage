//! Mobile automations use the selected service's authorized Xiaomi session.
//! Older services can use a local binding or a separate desktop-only grant.
use crate::{
    Reply, onboard,
    service::{self, Access, Services},
};
use mijia_gateway::cloud::{enroll, scenes};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tauri::State;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;
use zeroize::Zeroizing;

const LOGIN: &str = "login_required";
const CHANGED: &str = "source_changed";
const STORE: &str = "credential_store";
const KEY: &str = "mobile-scenes-v1";
type Grant = Zeroizing<Vec<u8>>;

#[derive(Default)]
pub struct Mobile {
    pending: Mutex<Option<Pending>>,
    selected: Mutex<Option<Selection>>,
}

struct Pending {
    id: String,
    poll: Option<Zeroizing<String>>,
    expires: Instant,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Clone, PartialEq)]
struct Selection {
    session: Option<Uuid>,
    source: &'static str,
    scope: String,
}

fn failure(error: &'static str) -> Value {
    match error {
        "expired" | "cancelled" => json!({"status":error}),
        _ => json!({"status":"error","error":error}),
    }
}

async fn credential<T: Send + 'static>(
    run: impl FnOnce(keyring::Entry) -> Reply<T> + Send + 'static,
) -> Reply<T> {
    tokio::task::spawn_blocking(move || run(onboard::credential(KEY)?))
        .await
        .map_err(|_| STORE)?
}

impl Mobile {
    async fn begin(&self) -> Reply<Value> {
        let mut slot = self.pending.lock().await;
        *slot = None;
        let id = enroll::attempt_id()?;
        let ticket = enroll::begin().await?;
        *slot = Some(Pending {
            id: id.clone(),
            poll: Some(ticket.poll),
            expires: Instant::now() + Duration::from_secs(ticket.expires_in),
            cancel: None,
        });
        Ok(
            json!({"status":"pending","attempt":id,"qr":ticket.display,"expiresIn":ticket.expires_in}),
        )
    }

    async fn wait(
        &self,
        id: &str,
        poll: impl AsyncFnOnce(&str, Duration) -> Reply<Grant>,
        store: impl AsyncFnOnce(Grant) -> Reply<()>,
    ) -> Reply<Value> {
        let (tx, rx) = oneshot::channel();
        let (url, timeout) = {
            let mut slot = self.pending.lock().await;
            let ticket = slot.as_mut().filter(|p| p.id == id).ok_or("cancelled")?;
            let timeout = ticket.expires.saturating_duration_since(Instant::now());
            if timeout.is_zero() {
                *slot = None;
                return Err("expired");
            }
            let url = ticket.poll.take().ok_or("busy")?;
            ticket.cancel = Some(tx);
            (url, timeout)
        };
        let result = tokio::select! {
            _ = rx => return Err("cancelled"),
            result = poll(&url, timeout) => result,
        };
        // A cancelled or replaced QR code can never publish a late result.
        let mut slot = self.pending.lock().await;
        if slot.as_ref().is_none_or(|p| p.id != id) {
            return Err("cancelled");
        }
        *slot = None;
        let grant = result?;
        let mut selected = self.selected.lock().await;
        store(grant).await?;
        *selected = None;
        Ok(json!({"status":"authorized"}))
    }

    async fn cancel(&self, id: &str, forget: bool) -> Reply<Value> {
        let mut slot = self.pending.lock().await;
        if forget || slot.as_ref().is_some_and(|p| p.id == id) {
            *slot = None;
        }
        if forget {
            let mut selected = self.selected.lock().await;
            credential(|entry| match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                _ => Err(STORE),
            })
            .await?;
            *selected = None;
        }
        Ok(json!({"status":"cancelled"}))
    }
}

async fn local_grant(app: &tauri::AppHandle) -> Reply<Grant> {
    let path = crate::sidecar::account_file(&service::managed_path(app)?);
    tokio::task::spawn_blocking(move || mijia_state::private_file::read_grant(&path))
        .await
        .map_err(|_| STORE)?
        .map_err(|_| LOGIN)
}

async fn desktop_grant() -> Reply<Grant> {
    credential(|entry| match entry.get_secret() {
        Ok(bytes) => Ok(Zeroizing::new(bytes)),
        Err(keyring::Error::NoEntry) => Err(LOGIN),
        _ => Err(STORE),
    })
    .await
}

async fn saved_grant(app: &tauri::AppHandle) -> Reply<Grant> {
    match local_grant(app).await {
        Err(LOGIN) => desktop_grant().await,
        result => result,
    }
}

// Older MCP services accept a hub code but have no Xiaomi login UI. Run
// their short-lived authorization through the same QR flow as mobile scenes.
#[derive(Default)]
pub struct HubLogin {
    qr: Mobile,
    current: std::sync::Arc<Mutex<Option<HubChoice>>>,
}

struct HubChoice {
    session: Uuid,
    attempt: String,
    owner: Option<(Grant, Vec<enroll::Hub>)>,
}

impl HubChoice {
    fn target(
        &self,
        session: Uuid,
        attempt: &str,
        did: &str,
    ) -> Reply<(std::net::Ipv4Addr, &[u8])> {
        if session != self.session || self.attempt != attempt {
            return Err("expired");
        }
        let (grant, hubs) = self.owner.as_ref().ok_or("expired")?;
        let ip = hubs
            .iter()
            .find(|hub| hub.online && hub.did == did)
            .and_then(|hub| hub.ip.parse::<std::net::Ipv4Addr>().ok())
            .filter(std::net::Ipv4Addr::is_private)
            .ok_or("hub_unavailable")?;
        Ok((ip, grant))
    }
}

impl HubLogin {
    pub(crate) async fn start(
        &self,
        app: &tauri::AppHandle,
        session: Uuid,
        op: &str,
    ) -> Reply<Value> {
        if op == "options" {
            return Ok(
                json!({"status":"ready","desktop":true,"reuse":saved_grant(app).await.is_ok()}),
            );
        }
        let mut current = self.current.lock().await;
        let mut reply = if op == "reuse" {
            json!({"attempt":enroll::attempt_id()?})
        } else {
            self.qr.begin().await?
        };
        let attempt = format!("desktop:{}", reply["attempt"].as_str().ok_or(LOGIN)?);
        *current = Some(HubChoice {
            session,
            attempt: attempt.clone(),
            owner: None,
        });
        drop(current);
        if op == "reuse" {
            let grant = saved_grant(app).await.map_err(|_| "xiaomi_login")?;
            return self.choices(session, &attempt, grant).await;
        }
        reply["attempt"] = json!(attempt);
        reply["desktop"] = json!(true);
        Ok(reply)
    }

    async fn choices(&self, session: Uuid, attempt: &str, grant: Grant) -> Reply<Value> {
        let hubs = enroll::hubs(&grant).await?;
        if hubs.is_empty() {
            return Err("no_hub");
        }
        let mut current = self.current.lock().await;
        let selected = current
            .as_mut()
            .filter(|v| v.session == session && v.attempt == attempt)
            .ok_or("cancelled")?;
        let reply = json!({"status":"authorized","desktop":true,"attempt":attempt,"hubs":hubs});
        selected.owner = Some((grant, hubs));
        let id = attempt.to_owned();
        let choices = self.current.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let mut current = choices.lock().await;
            if current.as_ref().is_some_and(|v| v.attempt == id) {
                *current = None;
            }
        });
        Ok(reply)
    }

    pub(crate) async fn step(
        &self,
        services: &Services,
        session: Uuid,
        op: &str,
        attempt: &str,
        did: Option<&str>,
    ) -> Reply<Value> {
        let id = attempt.strip_prefix("desktop:").ok_or("expired")?;
        match op {
            "cancel" => {
                let mut current = self.current.lock().await;
                if current.as_ref().is_some_and(|v| v.attempt == attempt) {
                    *current = None;
                }
                self.qr.cancel(id, false).await
            }
            "wait" => {
                let mut grant = None;
                self.qr
                    .wait(id, enroll::wait, async |raw| {
                        grant = Some(raw);
                        Ok(())
                    })
                    .await?;
                self.choices(session, attempt, grant.ok_or(LOGIN)?).await
            }
            "bind" => {
                let did = did.ok_or("no_hub")?;
                let mut current = self.current.try_lock().map_err(|_| "busy")?;
                let (ip, grant) = current
                    .as_ref()
                    .ok_or("expired")?
                    .target(session, attempt, did)?;
                services.sign_in_hub(session, did, ip, grant).await?;
                *current = None;
                Ok(json!({"status":"bound","desktop":true}))
            }
            _ => Err("invalid_request"),
        }
    }
}

async fn remote(access: &Access, input: &Value) -> Reply<Value> {
    let (endpoint, token, local, managed) = access;
    if *local && !managed {
        return Err(LOGIN);
    }
    let token = token.as_ref().ok_or(LOGIN)?;
    if input["op"] == "list" {
        let hello = match onboard::send(endpoint, None, json!({"op":"hello"})).await {
            Err("setup_unsupported" | "pair_rejected") => return Err(LOGIN),
            result => result?,
        };
        if hello["application"] != "oh-my-sage" || hello["mobileScenes"] != true {
            return Err(LOGIN);
        }
    }
    match onboard::send(
        endpoint,
        Some(token),
        json!({"op":"mobile_scenes", "input":input}),
    )
    .await
    {
        Err("setup_unsupported" | "pair_rejected") => Err(LOGIN),
        Err(_) if !matches!(input["op"].as_str(), Some("list" | "detail" | "catalog")) => {
            Err("unconfirmed")
        }
        result => result,
    }
}

async fn send(
    app: &tauri::AppHandle,
    access: Option<&Access>,
    source: &str,
    input: &Value,
) -> Reply<Value> {
    let grant = match source {
        "service" => return remote(access.ok_or(LOGIN)?, input).await,
        "local" => local_grant(app).await?,
        "desktop" => desktop_grant().await?,
        _ => return Err(CHANGED),
    };
    Ok(scenes::execute(&grant, input.clone()).await)
}

async fn dispatch<F: Future<Output = Reply<Value>> + Send>(
    selected: &mut Option<Selection>,
    session: Option<Uuid>,
    mut input: Value,
    mut send: impl FnMut(&'static str, Value) -> F,
) -> Reply<Value> {
    if input["op"] != "list" {
        // Only listing may choose a different credential. A write is never
        // retried against another service, home or account after an error.
        let chosen = selected.as_ref().ok_or(CHANGED)?;
        if chosen.session != session
            || input["source"] != chosen.source
            || input["scope"] != chosen.scope
        {
            return Err(CHANGED);
        }
        input.as_object_mut().ok_or(CHANGED)?.remove("source");
        return send(chosen.source, input).await;
    }
    for source in ["service", "local", "desktop"] {
        let mut value = match send(source, input.clone()).await {
            Err(LOGIN) => continue,
            Ok(value) if value["status"] == "error" && value["error"] == LOGIN => continue,
            result => result?,
        };
        if value["status"] == "ok" {
            let scope = value["scope"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("invalid_response")?;
            *selected = Some(Selection {
                session,
                source,
                scope: scope.to_owned(),
            });
            value["source"] = json!(source);
        }
        return Ok(value);
    }
    *selected = None;
    Err(LOGIN)
}

async fn operation(
    app: &tauri::AppHandle,
    services: &Services,
    state: &Mobile,
    input: Value,
) -> Reply<Value> {
    let id = input["attempt"].as_str().unwrap_or_default();
    match input["op"].as_str() {
        Some("begin") => return state.begin().await,
        Some("wait") => {
            return state
                .wait(id, enroll::wait, async |grant| {
                    credential(move |entry| entry.set_secret(&grant).map_err(|_| STORE)).await
                })
                .await;
        }
        Some("cancel" | "forget") => return state.cancel(id, input["op"] == "forget").await,
        Some("list" | "detail" | "catalog" | "create" | "update" | "toggle" | "delete") => {}
        _ => return Err("invalid_request"),
    }
    let (mut guard, mut snapshot);
    let mut input = input;
    let catalog = input["op"] == "catalog";
    if catalog && !input["did"].is_string() {
        input["includeProducts"] = json!(true);
    }
    let selected = if catalog {
        // A paginated catalogue can take a few seconds. Do not block home
        // changes or edits, and discard results for a superseded selection.
        snapshot = state.selected.lock().await.clone();
        &mut snapshot
    } else {
        guard = if input["op"] == "list" {
            state.selected.lock().await
        } else {
            state.selected.try_lock().map_err(|_| "busy")?
        };
        &mut *guard
    };
    let active = services.session_access().await.ok();
    let id = active.as_ref().map(|a| a.0);
    let access = active.as_ref().map(|a| &a.1);
    let mut result = dispatch(selected, id, input, |source, body| async move {
        send(app, access, source, &body).await
    })
    .await;
    if services.session_access().await.ok().map(|a| a.0) != id
        || catalog && *selected != *state.selected.lock().await
    {
        *selected = None;
        return Err(CHANGED);
    }
    if catalog && let Ok(value) = &mut result {
        crate::studio::products::absorb_mobile(app, value).await;
    }
    result
}

#[tauri::command]
pub async fn mobile_scenes(
    app: tauri::AppHandle,
    services: State<'_, Services>,
    mobile: State<'_, Mobile>,
    input: Value,
) -> Reply<Value> {
    Ok(operation(&app, &services, &mobile, input)
        .await
        .unwrap_or_else(failure))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[tokio::test]
    async fn desktop_hub_choice_matches_the_selected_service_attempt_and_online_hub() {
        let session = Uuid::new_v4();
        let owner=HubChoice {
            session,
            attempt:"desktop:test".into(),
            owner:Some((Zeroizing::new(vec![1,2,3]),serde_json::from_value(json!([
                {"did":"11111","name":"Desk","model":"sample","ip":"192.168.1.2","online":true},
                {"did":"22222","name":"Dining","model":"sample","ip":"192.168.1.5","online":false}
            ])).unwrap()))
        };
        assert!(
            owner
                .target(Uuid::new_v4(), "desktop:test", "11111")
                .is_err()
        );
        assert!(owner.target(session, "desktop:other", "11111").is_err());
        assert!(owner.target(session, "desktop:test", "22222").is_err());
        assert!(owner.target(session, "desktop:test", "33333").is_err());
        assert_eq!(
            owner
                .target(session, "desktop:test", "11111")
                .unwrap()
                .0
                .to_string(),
            "192.168.1.2"
        );
        let login = HubLogin::default();
        *login.current.lock().await = Some(owner);
        let services = Services::default();
        login
            .step(&services, session, "cancel", "desktop:test", None)
            .await
            .unwrap();
        assert!(login.current.lock().await.is_none());
        assert_eq!(
            login
                .step(&services, session, "bind", "desktop:test", Some("11111"))
                .await,
            Err("expired")
        );
    }

    fn mock_login() -> Mobile {
        Mobile {
            pending: Mutex::new(Some(Pending {
                id: "test-attempt".into(),
                poll: Some(Zeroizing::new("private-poll".into())),
                expires: Instant::now() + Duration::from_secs(60),
                cancel: None,
            })),
            ..Mobile::default()
        }
    }

    #[tokio::test]
    async fn cancelled_qr_never_saves_a_late_grant() {
        let auth = mock_login();
        let pending = auth.wait(
            "test-attempt",
            async |_, _| std::future::pending::<Reply<Grant>>().await,
            async |_| panic!("cancelled grant stored"),
        );
        let cancel = async {
            tokio::task::yield_now().await;
            auth.cancel("other-attempt", false).await.unwrap();
            assert!(auth.pending.lock().await.is_some());
            auth.cancel("test-attempt", false).await.unwrap();
        };
        let (result, _) = tokio::join!(pending, cancel);
        assert_eq!(result, Err("cancelled"));
        assert!(auth.pending.lock().await.is_none());
    }

    #[tokio::test]
    async fn desktop_login_consumes_the_grant_outside_the_webview() {
        let auth = mock_login();
        let result = auth
            .wait(
                "test-attempt",
                async |poll, timeout| {
                    assert_eq!(poll, "private-poll");
                    assert!(timeout <= Duration::from_secs(60));
                    Ok(Zeroizing::new(b"private-grant".to_vec()))
                },
                async |raw| {
                    assert_eq!(raw.as_slice(), b"private-grant");
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(result, json!({"status":"authorized"}));
        assert!(auth.pending.lock().await.is_none());
    }

    #[tokio::test]
    async fn old_service_can_reuse_a_local_grant_or_a_separate_desktop_login() {
        for preferred in ["service", "local", "desktop"] {
            let mut selected = None;
            let mut seen = vec![];
            let result = dispatch(&mut selected, None, json!({"op":"list"}), |source, _| {
                seen.push(source);
                ready(if source == preferred {
                    Ok(json!({"status":"ok","scope":"test","scenes":[]}))
                } else if source == "service" {
                    Ok(failure(LOGIN))
                } else {
                    Err(LOGIN)
                })
            })
            .await
            .unwrap();
            assert_eq!(seen.last(), Some(&preferred));
            assert_eq!(result["source"], preferred);
            assert_eq!(selected.unwrap().source, preferred);
        }
    }

    #[tokio::test]
    async fn profile_switch_and_failed_writes_do_not_fall_back_or_replay() {
        let id = Uuid::new_v4();
        let mut selected = Some(Selection {
            session: Some(id),
            source: "service",
            scope: "home".into(),
        });
        let mut calls = vec![];
        let mut send = |source: &'static str, req: Value| {
            assert!(req.get("source").is_none());
            calls.push(source);
            ready(Err(LOGIN))
        };
        let input = json!({"op":"update","source":"service","scope":"home"});
        for (session, body) in [
            (None, input.clone()),
            (Some(Uuid::new_v4()), input.clone()),
            (
                Some(id),
                json!({"op":"toggle","source":"desktop","scope":"home"}),
            ),
            (
                Some(id),
                json!({"op":"create","source":"service","scope":"new"}),
            ),
        ] {
            assert_eq!(
                dispatch(&mut selected, session, body, &mut send).await,
                Err(CHANGED)
            );
        }
        assert_eq!(
            dispatch(&mut selected, Some(id), input, &mut send).await,
            Err(LOGIN)
        );
        assert_eq!(calls, vec!["service"]);
    }

    #[tokio::test]
    async fn network_failures_are_not_treated_as_missing_accounts() {
        let mut selected = None;
        let result = dispatch(&mut selected, None, json!({"op":"list"}), |source, _| {
            assert_eq!(source, "service");
            ready(Err("xiaomi_network"))
        })
        .await;
        assert_eq!(result, Err("xiaomi_network"));
        let result = dispatch(&mut selected, None, json!({"op":"list"}), |_, _| {
            ready(Err(LOGIN))
        })
        .await;
        assert_eq!(result, Err(LOGIN));
        assert!(selected.is_none());
    }
}
