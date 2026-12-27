//! Desktop onboarding is opt-in and deliberately outside the model's MCP catalog.
use super::*;
use axum::{extract::DefaultBodyLimit, routing::post};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use serde_json::Value;
use std::{fs, io::Write, path::PathBuf, pin::Pin, sync::Mutex, time::Instant};
use uuid::Uuid;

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
    advertise: Option<std::net::SocketAddrV4>,
}

fn write_new(path: &std::path::Path, s: &str) -> std::io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(s.as_bytes())?;
    f.sync_all()
}

impl Options {
    pub fn parse_with_setup(env: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        if env("OH_MY_SAGE_SETUP").as_deref() != Some("1") {
            return Self::parse(env);
        }
        let code = env("OH_MY_SAGE_PAIR_CODE");
        let provided = env("MCP_AUTH_TOKEN");
        let mut ticket = None;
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
            let spent = dir.join("paired");
            if !spent.try_exists().map_err(|_| FAILED)? {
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
        .route("/desktop/v1", post(request))
        .layer(DefaultBodyLimit::max(4096))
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
        return response(json!({"application":"oh-my-sage","version":env!("CARGO_PKG_VERSION")}));
    }
    if op == "pair" {
        let Ok(mut ticket) = c.access.ticket.lock() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let digest: [u8; 32] =
            Sha256::digest(input["code"].as_str().unwrap_or_default().as_bytes()).into();
        if let Some(t) = ticket.as_ref()
            && Instant::now() < t.until
            && bool::from(digest.ct_eq(&t.digest))
            && t.spent
                .as_ref()
                .is_none_or(|p| write_new(p, "paired").is_ok())
        {
            *ticket = None;
            return response(json!({"token":c.access.token.as_str()}));
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !c.options.authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if op == "invite" {
        if c.access.advertise.is_none() {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Ok(mut slot) = c.access.ticket.lock() else {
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
    #[tokio::test]
    async fn setup_pairing_is_single_use_across_restarts() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let code = Uuid::new_v4().to_string();
        let make = || {
            Options::parse_with_setup(|k| match k {
                "OH_MY_SAGE_STATE_DIR" => Some(dir.to_string_lossy().into_owned()),
                "OH_MY_SAGE_SETUP" => Some("1".into()),
                "OH_MY_SAGE_PAIR_CODE" => Some(code.clone()),
                _ => None,
            })
            .unwrap()
        };
        let body = |op: &str| {
            Request::builder()
                .uri("/desktop/v1")
                .method("POST")
                .header("Host", "localhost")
                .header("Content-Type", "application/json")
                .body(Body::from(json!({"op":op,"code":code}).to_string()))
                .unwrap()
        };
        let cfg = make();
        let app = routes(&cfg, Some(mock), CancellationToken::new());
        assert_eq!(
            app.clone().oneshot(body("begin")).await.unwrap().status(),
            401
        );
        assert_eq!(
            app.clone().oneshot(body("pair")).await.unwrap().status(),
            200
        );
        assert_eq!(app.oneshot(body("pair")).await.unwrap().status(), 401);
        let next = make();
        assert_eq!(cfg.digest, next.digest);
        assert_eq!(
            routes(&next, Some(mock), CancellationToken::new())
                .oneshot(body("pair"))
                .await
                .unwrap()
                .status(),
            401
        );
        fs::remove_dir_all(dir).unwrap()
    }
}
