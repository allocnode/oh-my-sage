//! Desktop onboarding is opt-in and deliberately outside the model's MCP catalog.
use super::*;
use axum::{extract::DefaultBodyLimit, routing::post};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use serde_json::Value;
use std::{fs, io::Write, path::PathBuf, pin::Pin, time::Instant};
use tokio::sync::Mutex;
use uuid::Uuid;

mod password;

pub type AccountSetup = fn(&'static str, Value) -> Pin<Box<dyn Future<Output = Value> + Send>>;
const FAILED: &str = "desktop setup storage unavailable";
const SERVICE: &str = "_ohmysage._tcp.local.";
struct Ticket {
    digest: [u8; 32],
    until: Instant,
    spent: Option<PathBuf>,
}
impl Ticket {
    fn new(code: &str, seconds: u64, spent: Option<PathBuf>) -> Self {
        Self {
            digest: Sha256::digest(code.as_bytes()).into(),
            until: Instant::now() + Duration::from_secs(seconds),
            spent,
        }
    }
}
#[derive(Clone)]
pub(super) struct Enrollment {
    token: Arc<Zeroizing<String>>,
    ticket: Arc<Mutex<Option<Ticket>>>,
    password: Option<Arc<password::Access>>,
    advertise: Option<std::net::SocketAddrV4>,
}

fn write_new(path: &std::path::Path, s: &str) -> std::io::Result<()> {
    // A crash while writing an identity or hash must not leave a partial
    // enrollment. Use the same no-clobber publication as local rule files.
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(s.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

impl Options {
    pub fn parse_with_setup(env: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        if env("OH_MY_SAGE_SETUP").as_deref() != Some("1") {
            return Self::parse(env);
        }
        let code = env("OH_MY_SAGE_PAIR_CODE");
        let provided = env("MCP_AUTH_TOKEN");
        let mut ticket = None;
        let mut password = None;
        let token = if let Some(code) = code {
            if provided.is_some() || Uuid::parse_str(&code).is_err() {
                return Err("invalid desktop setup");
            }
            let dir = PathBuf::from(env("OH_MY_SAGE_STATE_DIR").ok_or(FAILED)?).join("enrollment");
            if !dir.is_absolute() {
                return Err(FAILED);
            }
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.recursive(true).create(&dir).map_err(|_| FAILED)?;
            if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                return Err(FAILED);
            }
            let path = dir.join("identity");
            if !path.try_exists().map_err(|_| FAILED)? {
                write_new(&path, &Uuid::new_v4().to_string()).map_err(|_| FAILED)?;
            }
            if !path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 36)
            {
                return Err(FAILED);
            }
            let token = fs::read_to_string(path).map_err(|_| FAILED)?;
            Uuid::parse_str(&token).map_err(|_| FAILED)?;
            password = Some(Arc::new(password::Access::new(dir.join("password.phc"))));
            let spent = dir.join("paired");
            if !spent.try_exists().map_err(|_| FAILED)?
                && !password.as_ref().is_some_and(|p| p.is_set())
            {
                ticket = Some(Ticket::new(&code, 3600, Some(spent)));
            }
            token
        } else {
            provided
                .filter(|t| t.len() >= 32)
                .ok_or("desktop requires a private credential")?
        };
        let mut cfg = Self::parse(|k| {
            if k == "MCP_AUTH_TOKEN" {
                Some(token.clone())
            } else {
                env(k)
            }
        })?;
        let advertise = env("OH_MY_SAGE_ADVERTISE")
            .and_then(|v| v.parse::<std::net::SocketAddrV4>().ok())
            .filter(|a| a.ip().is_private() && a.port() > 0);
        cfg.provisioning = Some(Enrollment {
            token: Arc::new(Zeroizing::new(token)),
            ticket: Arc::new(Mutex::new(ticket)),
            password,
            advertise,
        });
        Ok(cfg)
    }
}

pub(super) fn publish(options: &Options) -> Option<ServiceDaemon> {
    let addr = options.provisioning.as_ref()?.advertise?;
    let daemon = ServiceDaemon::new().ok()?;
    let host = format!(
        "sage-{}-{}.local.",
        addr.ip().to_string().replace('.', "-"),
        addr.port()
    );
    let info = ServiceInfo::new(
        SERVICE,
        &format!("Oh My Sage {}", addr.port()),
        &host,
        std::net::IpAddr::V4(*addr.ip()),
        addr.port(),
        None,
    )
    .ok()?;
    daemon.register(info).ok()?;
    Some(daemon)
}

#[derive(Clone)]
struct Context {
    options: Arc<Options>,
    access: Enrollment,
    run: AccountSetup,
    stop: CancellationToken,
}
pub(super) fn routes(
    options: &Options,
    run: Option<AccountSetup>,
    stop: CancellationToken,
) -> Router {
    let (Some(access), Some(run)) = (&options.provisioning, run) else {
        return Router::new();
    };
    let policy = Options {
        host: options.host.clone(),
        port: options.port,
        hosts: options.hosts.clone(),
        idle: options.idle,
        digest: options.digest.clone(),
        provisioning: None,
    };
    Router::new()
        .route(
            "/desktop/v1",
            post(request).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/desktop/v1/mobile-scenes",
            post(mobile_scenes).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
        .with_state(Context {
            options: Arc::new(policy),
            access: access.clone(),
            run,
            stop,
        })
}
fn response(data: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(data)).into_response()
}
// Scene documents can exceed the enrollment form limit. Only the authenticated
// desktop route accepts them. The MCP tool catalog has no mobile account path.
async fn mobile_scenes(
    State(c): State<Context>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if headers.contains_key(header::ORIGIN) || !c.options.allowed(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !c.options.authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !matches!(
        input["op"].as_str(),
        Some("list" | "detail" | "catalog" | "create" | "update" | "delete" | "toggle")
    ) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    response((c.run)("mobile_scenes", input).await)
}

async fn request(
    State(c): State<Context>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if headers.contains_key(header::ORIGIN) || !c.options.allowed(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let op = input["op"].as_str().unwrap_or_default();
    if op == "hello" {
        return response(json!({
            "application":"oh-my-sage",
            "mobileScenes":true,
            "version":env!("CARGO_PKG_VERSION"),
            "passwordSet":c.access.password.as_ref().is_some_and(|p| p.is_set())
        }));
    }
    if matches!(op, "password" | "set_password") {
        let setting = op == "set_password";
        if setting && !c.options.authorized(&headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let Some(access) = c.access.password else {
            return StatusCode::FORBIDDEN.into_response();
        };
        return match access.check(input, setting).await {
            Ok(()) if setting => response(json!({"status":"ok"})),
            Ok(()) => response(json!({"token":c.access.token.as_str()})),
            Err(status) => status.into_response(),
        };
    }
    if matches!(op, "pair" | "pair_password") {
        // Hold the ticket for this exchange only. A bad password must not
        // consume it. A persisted password also retires the bootstrap code
        // if power is lost before the marker is written.
        let Ok(mut ticket) = c.access.ticket.try_lock() else {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        };
        let digest: [u8; 32] =
            Sha256::digest(input["code"].as_str().unwrap_or_default().as_bytes()).into();
        let Some(t) = ticket
            .as_ref()
            .filter(|t| Instant::now() < t.until && bool::from(digest.ct_eq(&t.digest)))
        else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if t.spent.is_some() && c.access.password.as_ref().is_some_and(|p| p.is_set()) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if op == "pair_password" {
            let Some(access) = c.access.password.filter(|_| t.spent.is_some()) else {
                return StatusCode::FORBIDDEN.into_response();
            };
            if let Err(status) = access.check(input, true).await {
                return status.into_response();
            }
        }
        if let Some(path) = &t.spent
            && write_new(path, "paired").is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        *ticket = None;
        return response(json!({"token":c.access.token.as_str()}));
    }
    if !c.options.authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if op == "invite" {
        if c.access.advertise.is_none() {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(mut slot) = c.access.ticket.try_lock() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let code = Uuid::new_v4().to_string();
        *slot = Some(Ticket::new(&code, 300, None));
        return response(json!({"code":code,"expiresIn":300}));
    }
    let Some(op) = ["status", "begin", "wait", "bind", "cancel"]
        .into_iter()
        .find(|s| *s == op)
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = (c.run)(op, input).await;
    if op == "bind" && result["status"] == "bound" {
        // The owner (desktop or Docker) restarts this process using its validated binding.
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            c.stop.cancel()
        });
    }
    response(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;
    fn mock(op: &'static str, _: Value) -> Pin<Box<dyn Future<Output = Value> + Send>> {
        Box::pin(async move { json!({"status":op}) })
    }

    async fn call(app: &Router, input: Value, token: Option<&str>, expected: u16) -> Value {
        at(app, "/desktop/v1", input, token, expected).await
    }

    async fn at(
        app: &Router,
        path: &str,
        input: Value,
        token: Option<&str>,
        expected: u16,
    ) -> Value {
        let mut request = Request::builder()
            .uri(path)
            .method("POST")
            .header("Host", "localhost")
            .header("Content-Type", "application/json");
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(input.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == 200 {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        let body = response.into_body().collect().await.unwrap().to_bytes();
        if expected != 200 {
            assert!(body.is_empty());
            return Value::Null;
        }
        serde_json::from_slice(&body).unwrap()
    }

    fn persistent(dir: &std::path::Path, code: &str) -> Router {
        let cfg = Options::parse_with_setup(|k| match k {
            "OH_MY_SAGE_STATE_DIR" => Some(dir.to_string_lossy().into_owned()),
            "OH_MY_SAGE_SETUP" => Some("1".into()),
            "OH_MY_SAGE_PAIR_CODE" => Some(code.into()),
            _ => None,
        })
        .unwrap();
        routes(&cfg, Some(mock), CancellationToken::new())
    }

    #[tokio::test]
    async fn initial_password_precedes_ticket_consumption_and_survives_a_lost_reply() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let code = Uuid::new_v4().to_string();
        let app = persistent(&dir, &code);
        let password = Uuid::new_v4().to_string();
        let pair = |code: &str, password: &str| json!({"op":"pair_password","code":code,"password":password});
        call(&app, pair("unknown", &password), None, 401).await;
        call(&app, pair(&code, "short"), None, 400).await;
        let ok = call(&app, pair(&code, &password), None, 200).await;
        call(&app, pair(&code, &password), None, 401).await;
        // Simulate interruption after the file was synced but before the marker.
        fs::remove_file(dir.join("enrollment/paired")).unwrap();
        let resumed = persistent(&dir, &code);
        call(&resumed, json!({"op":"pair","code":code}), None, 401).await;
        assert_eq!(
            call(
                &resumed,
                json!({"op":"password","password":password}),
                None,
                200
            )
            .await,
            ok
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn password_is_write_once_and_recovers_the_same_identity_after_restart() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let code = Uuid::new_v4().to_string();
        let password = "密".repeat(8);
        let app = persistent(&dir, &code);
        let hello = json!({"op":"hello"});
        let set = |v: &str| json!({"op":"set_password","password":v});
        let login = |v: &str| json!({"op":"password","password":v});
        assert_eq!(
            call(&app, hello.clone(), None, 200).await["passwordSet"],
            false
        );
        call(&app, login(&password), None, 401).await;
        call(&app, set(&password), None, 401).await;
        call(&app, set(&password), Some(&code), 401).await;
        let paired = call(&app, json!({"op":"pair","code":code}), None, 200).await;
        let token = Some(paired["token"].as_str().unwrap());
        for invalid in [
            "字".repeat(7),
            "x".repeat(129),
            format!(" {password}"),
            format!("{password}\t"),
        ] {
            call(&app, set(&invalid), token, 400).await;
        }
        let file = dir.join("enrollment/password.phc");
        assert!(!file.exists());
        assert_eq!(
            call(&app, set(&password), token, 200).await,
            json!({"status":"ok"})
        );
        assert_eq!(
            call(&app, hello.clone(), None, 200).await["passwordSet"],
            true
        );
        let stored = fs::read_to_string(&file).unwrap();
        assert!(stored.starts_with("$argon2id$") && !stored.contains(&password));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        drop(app);
        let app = persistent(&dir, &code);
        assert_eq!(call(&app, hello, None, 200).await["passwordSet"], true);
        call(&app, set(&password), token, 200).await;
        call(&app, set("different"), token, 409).await;
        call(&app, set("different"), None, 401).await;
        assert_eq!(fs::read_to_string(&file).unwrap(), stored);
        call(&app, login("different"), None, 401).await;
        assert!(call(&app, login(&password), None, 200).await == paired);
        drop(app);
        fs::write(&file, stored.replace("m=19456", "m=65536")).unwrap();
        let app = persistent(&dir, &code);
        call(&app, set(&password), token, 503).await;
        call(&app, login(&password), None, 503).await;
        call(&app, json!({"op":"status"}), token, 200).await;
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn mobile_requires_owner_and_dispatches_only_scene_operations() {
        let token = Uuid::new_v4().to_string();
        let cfg = Options::parse_with_setup(|k| match k {
            "OH_MY_SAGE_SETUP" => Some("1".into()),
            "MCP_AUTH_TOKEN" => Some(token.clone()),
            _ => None,
        })
        .unwrap();
        let app = routes(&cfg, Some(mock), CancellationToken::new());
        assert_eq!(
            call(&app, json!({"op":"hello"}), None, 200).await["mobileScenes"],
            true
        );
        let path = "/desktop/v1/mobile-scenes";
        at(&app, path, json!({"op":"list"}), None, 401).await;
        at(&app, path, json!({"op":"catalog"}), None, 401).await;
        at(&app, path, json!({"op":"delete"}), Some("other"), 401).await;
        at(&app, path, json!({"op":"bind"}), Some(&token), 400).await;
        for op in [
            "list", "detail", "catalog", "create", "update", "toggle", "delete",
        ] {
            let input = json!({"op":op,"payload":"x".repeat(8000)});
            let result = at(&app, path, input, Some(&token), 200).await;
            assert_eq!(result, json!({"status":"mobile_scenes"}));
        }
    }

    #[tokio::test]
    async fn local_setup_keeps_bearer_only() {
        let token = Uuid::new_v4().to_string();
        let cfg = Options::parse_with_setup(|k| match k {
            "OH_MY_SAGE_SETUP" => Some("1".into()),
            "MCP_AUTH_TOKEN" => Some(token.clone()),
            _ => None,
        })
        .unwrap();
        let app = routes(&cfg, Some(mock), CancellationToken::new());
        call(&app, json!({"op":"status"}), Some(&token), 200).await;
        for op in ["password", "set_password"] {
            call(
                &app,
                json!({"op":op,"password":"test-only"}),
                Some(&token),
                403,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn setup_pairing_is_single_use_across_restarts() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let code = Uuid::new_v4().to_string();
        let app = persistent(&dir, &code);
        let pair = json!({"op":"pair","code":code});
        call(&app, json!({"op":"begin"}), None, 401).await;
        let paired = call(&app, pair.clone(), None, 200).await;
        call(&app, pair.clone(), None, 401).await;
        drop(app);
        let next = persistent(&dir, &code);
        call(&next, pair, None, 401).await;
        call(&next, json!({"op":"status"}), paired["token"].as_str(), 200).await;
        fs::remove_dir_all(dir).unwrap()
    }
}
