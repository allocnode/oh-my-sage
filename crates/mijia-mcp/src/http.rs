use mijia_rules::language::msg;
use std::{
    net::{IpAddr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Request, State},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, Version, header, uri::Authority};
use http_body_util::BodyExt;
use rmcp::transport::{
    StreamableHttpServerConfig, StreamableHttpService,
    streamable_http_server::session::local::LocalSessionManager,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::Handler;
mod provision;
pub use provision::AccountSetup;

pub const MAX_BODY: usize = 8 * 1024 * 1024;
pub type Transport = StreamableHttpService<Handler, LocalSessionManager>;

pub fn transport(handler: Handler, hosts: Vec<String>, idle: Duration) -> Transport {
    make_transport(handler, hosts, idle, CancellationToken::new())
}

fn make_transport(
    handler: Handler,
    hosts: Vec<String>,
    idle: Duration,
    stop: CancellationToken,
) -> Transport {
    let mut sessions = LocalSessionManager::default();
    sessions.session_config.keep_alive = Some(idle);
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(hosts)
        .with_legacy_session_mode(true)
        .with_cancellation_token(stop)
        .with_max_request_body_bytes(MAX_BODY);
    Transport::new(move || Ok(handler.clone()), Arc::new(sessions), config)
}

pub struct Options {
    provisioning: Option<provision::Enrollment>,
    host: String,
    port: u16,
    hosts: Vec<String>,
    idle: Duration,
    digest: Option<Zeroizing<[u8; 32]>>,
}

fn normalized_host(value: &str) -> Option<String> {
    if let Some(bracketed) = value.strip_prefix('[') {
        let ip = bracketed.strip_suffix(']')?;
        ip.parse::<Ipv6Addr>().ok()?;
        return Some(ip.to_ascii_lowercase());
    }
    if value.parse::<IpAddr>().is_err() {
        let name = value.strip_suffix('.').unwrap_or(value);
        if name.len() > 253
            || name.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
    }
    Some(value.to_ascii_lowercase())
}

// 端口映射不改变白名单中的主机，但错误端口不能被当作省略端口。
fn authority_host(value: &str) -> Option<String> {
    if value.contains('@') {
        return None;
    }
    let authority = value.parse::<Authority>().ok()?;
    let host = authority.host();
    if host != value {
        let port = value.strip_prefix(host)?.strip_prefix(':')?;
        if port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        authority.port_u16()?;
    }
    normalized_host(host)
}

impl Options {
    pub fn parse(env: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let bind = env("MCP_HTTP_HOST")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "127.0.0.1".into());
        let host = normalized_host(bind.trim())
            .ok_or(msg("MCP_HTTP_HOST 无效", "invalid MCP_HTTP_HOST"))?;
        let port = match env("MCP_HTTP_PORT").filter(|v| !v.trim().is_empty()) {
            Some(port) => port
                .trim()
                .parse::<u16>()
                .map_err(|_| msg("MCP_HTTP_PORT 无效", "invalid MCP_HTTP_PORT"))?,
            None => 3790,
        };
        let minutes = match env("MCP_SESSION_TTL_MINUTES").filter(|v| !v.trim().is_empty()) {
            Some(ttl) => ttl.trim().parse::<f64>().map_err(|_| {
                msg(
                    "MCP_SESSION_TTL_MINUTES 无效",
                    "invalid MCP_SESSION_TTL_MINUTES",
                )
            })?,
            None => 30.0,
        };
        let idle = Duration::try_from_secs_f64(minutes * 60.0).map_err(|_| {
            msg(
                "MCP_SESSION_TTL_MINUTES 无效",
                "invalid MCP_SESSION_TTL_MINUTES",
            )
        })?;
        if idle.is_zero() || std::time::Instant::now().checked_add(idle).is_none() {
            return Err(msg(
                "MCP_SESSION_TTL_MINUTES 无效",
                "invalid MCP_SESSION_TTL_MINUTES",
            ));
        }
        let loopback =
            host == "localhost" || host.parse::<IpAddr>().is_ok_and(|addr| addr.is_loopback());
        let token = env("MCP_AUTH_TOKEN").map(Zeroizing::new);
        // HTTP 请求头不能传递首尾空白或非可见字符。拒绝无法匹配的配置，
        // 也不能把全空白的配置当成关闭鉴权。
        if token.as_ref().is_some_and(|value| {
            value.trim() != value.as_str()
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_graphic() || matches!(b, b' ' | b'\t'))
        }) {
            return Err(msg("MCP_AUTH_TOKEN 无效", "invalid MCP_AUTH_TOKEN"));
        }
        let digest = token
            .filter(|value| !value.is_empty())
            .map(|secret| Zeroizing::new(Sha256::digest(secret.as_bytes()).into()));
        if !loopback && digest.is_none() {
            return Err(msg(
                "监听非本机地址时必须设置 MCP_AUTH_TOKEN",
                "MCP_AUTH_TOKEN is required off loopback",
            ));
        }
        let mut hosts = vec![
            "127.0.0.1".to_owned(),
            "localhost".to_owned(),
            "::1".to_owned(),
        ];
        let list = env("MCP_ALLOWED_HOSTS").unwrap_or_default();
        let mut extra = list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .peekable();
        if extra.peek().is_none()
            && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified())
            && !hosts.contains(&host)
        {
            hosts.push(host.clone());
        }
        for value in extra {
            // 配置里允许裸 IPv6，带端口时和 HTTP Host 一样必须加方括号。
            let entry = if value.parse::<Ipv6Addr>().is_ok() {
                value.to_ascii_lowercase()
            } else {
                authority_host(value)
                    .ok_or(msg("MCP_ALLOWED_HOSTS 无效", "invalid MCP_ALLOWED_HOSTS"))?
            };
            if !hosts.contains(&entry) {
                hosts.push(entry);
            }
        }
        Ok(Self {
            provisioning: None,
            host,
            port,
            hosts,
            idle,
            digest,
        })
    }

    pub fn address(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    fn allowed(&self, headers: &HeaderMap) -> bool {
        let mut hosts = headers.get_all(header::HOST).iter();
        let Some(host) = hosts.next().and_then(|h| h.to_str().ok()) else {
            return false;
        };
        hosts.next().is_none()
            && authority_host(host).is_some_and(|name| self.hosts.contains(&name))
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(expected) = &self.digest else {
            return true;
        };
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let Some((kind, token)) = values
            .next()
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.trim().split_once(char::is_whitespace))
        else {
            return false;
        };
        if values.next().is_some() || !kind.eq_ignore_ascii_case("bearer") {
            return false;
        }
        let digest: [u8; 32] = Sha256::digest(token.trim().as_bytes()).into();
        bool::from(expected.as_ref().ct_eq(&digest))
    }
}

struct Shared {
    transport: Transport,
    options: Options,
    handler: Handler,
    stop: CancellationToken,
}

fn rpc_error(status: StatusCode, code: i32, message: &str) -> Response {
    (
        status,
        Json(json!({"jsonrpc":"2.0","id":null,"error":{"code":code,"message":message}})),
    )
        .into_response()
}

fn reject_upload(version: Version, unread: Body, mut response: Response) -> Response {
    // 丢弃接收端，让 Hyper 关闭未读完的请求。不能等待客户端发完，也不能复用此 HTTP/1 连接。
    drop(unread);
    if matches!(version, Version::HTTP_10 | Version::HTTP_11) {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

fn oversized(version: Version, unread: Body) -> Response {
    reject_upload(
        version,
        unread,
        rpc_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            -32000,
            msg(
                "请求体过大（上限 8 MiB）",
                "Request exceeds the 8 MiB limit",
            ),
        ),
    )
}

async fn dispatch(State(shared): State<Arc<Shared>>, req: Request) -> Response {
    if !shared.options.allowed(req.headers()) {
        return rpc_error(
            StatusCode::FORBIDDEN,
            -32000,
            msg("Host 不在允许列表中", "Host is not allowed"),
        );
    }
    if !shared.options.authorized(req.headers()) {
        let mut response = rpc_error(
            StatusCode::UNAUTHORIZED,
            -32001,
            msg("未授权", "Unauthorized"),
        );
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"mijia-geek\""),
        );
        return response;
    }
    if !matches!(*req.method(), Method::GET | Method::POST | Method::DELETE) {
        let mut response = rpc_error(StatusCode::METHOD_NOT_ALLOWED, -32000, "Method not allowed");
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST, GET, DELETE"));
        return response;
    }
    let (parts, mut body) = req.into_parts();
    if parts.method == Method::POST {
        if parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|h| h.to_str().ok()?.parse::<u64>().ok())
            .is_some_and(|n| n > MAX_BODY as u64)
        {
            return oversized(parts.version, body);
        }
        // This is the adapter's copy of the POST, which may contain a login
        // code. Wipe it on early return and when rmcp drops the final Bytes.
        let mut data = Zeroizing::new(Vec::<u8>::new());
        loop {
            // 尚未提交给 rmcp 的请求可以直接中止，不能让半个 POST 拖住停机。
            let frame = tokio::select! {
                biased;
                _ = shared.stop.cancelled() => return reject_upload(
                    parts.version, body,
                    rpc_error(StatusCode::SERVICE_UNAVAILABLE, -32000, msg("服务正在关闭", "Service shutting down")),
                ),
                frame = body.frame() => frame,
            };
            let Some(frame) = frame else { break };
            let Ok(frame) = frame else {
                return rpc_error(
                    StatusCode::BAD_REQUEST,
                    -32000,
                    msg("读取请求体失败", "Cannot read the request body"),
                );
            };
            if let Ok(chunk) = frame.into_data() {
                if chunk.len() > MAX_BODY - data.len() {
                    return oversized(parts.version, body);
                }
                let required = data.len() + chunk.len();
                if required > data.capacity() {
                    // Vec's normal growth would release an unwiped allocation.
                    let capacity = required
                        .max(data.capacity().saturating_mul(2))
                        .min(MAX_BODY);
                    let mut next = Zeroizing::new(Vec::with_capacity(capacity));
                    next.extend_from_slice(&data);
                    data = next;
                }
                data.extend_from_slice(&chunk);
            }
        }
        body = Body::from(Bytes::from_owner(data));
    }
    shared
        .transport
        .handle(Request::from_parts(parts, body))
        .await
        .map(Body::new)
}

// Operator recovery is deliberately absent from the MCP tool catalog.
async fn recovery(
    State(shared): State<Arc<Shared>>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<crate::client::Recovery>,
) -> Response {
    if !peer.ip().to_canonical().is_loopback()
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key("forwarded")
        || headers.contains_key("x-forwarded-for")
        || !shared.options.allowed(&headers)
        || !shared.options.authorized(&headers)
        || !headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .and_then(authority_host)
            .is_some_and(|host| host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let result = match shared.handler.operations.recover(&request).await {
        Ok(value) => value,
        Err(e) => json!({"error":e.user_message()}),
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response()
}

async fn editor_request(State(shared): State<Arc<Shared>>, request: Request) -> Response {
    let headers = request.headers();
    if !shared.options.allowed(headers)
        || !shared.options.authorized(headers)
        || headers.contains_key(header::ORIGIN)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Update {
        method: String,
        params: serde_json::Value,
    }
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(update) = serde_json::from_slice::<Update>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = match shared
        .handler
        .operations
        .editor(&update.method, update.params)
        .await
    {
        Ok(value) => json!({"result":value}),
        Err(e) => json!({"error":match e {
            mijia_service::Error::Conflict(_)|mijia_service::Error::Revision(_)=>"editor_conflict",
            mijia_service::Error::Unknown(_)|mijia_service::Error::Reconciled(_)|mijia_service::Error::Partial(_)=>"write_unknown",
            _=>"editor_rejected"
        }}),
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response()
}

async fn health(State(shared): State<Arc<Shared>>) -> impl IntoResponse {
    Json(json!({"ok":true,"connected":shared.handler.connected()}))
}

pub fn router(handler: Handler, options: Options, stop: CancellationToken) -> Router {
    build_router(handler, options, stop, None)
}

fn build_router(
    handler: Handler,
    options: Options,
    stop: CancellationToken,
    setup: Option<AccountSetup>,
) -> Router {
    let transport = make_transport(
        handler.clone(),
        options.hosts.clone(),
        options.idle,
        stop.clone(),
    );
    let extra = provision::routes(&options, setup, stop.clone());
    Router::new()
        .route("/healthz", get(health))
        .route(
            "/local/recovery",
            axum::routing::post(recovery).layer(axum::extract::DefaultBodyLimit::max(1024)),
        )
        .route("/desktop/editor", axum::routing::post(editor_request))
        .route("/mcp", any(dispatch))
        .with_state(Arc::new(Shared {
            transport,
            options,
            handler,
            stop,
        }))
        .merge(extra)
}

pub async fn serve(
    handler: Handler,
    options: Options,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    serve_with_startup(handler, options, shutdown, || ()).await
}

pub async fn serve_with_startup(
    handler: Handler,
    options: Options,
    shutdown: impl Future<Output = ()> + Send + 'static,
    ready: impl FnOnce() + Send,
) -> std::io::Result<()> {
    serve_managed(handler, options, shutdown, ready, None).await
}

pub async fn serve_managed(
    handler: Handler,
    options: Options,
    shutdown: impl Future<Output = ()> + Send + 'static,
    ready: impl FnOnce() + Send,
    setup: Option<AccountSetup>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(options.address()).await?;
    let address = listener.local_addr()?;
    if options.host == "localhost" && !address.ip().is_loopback() {
        return Err(std::io::Error::other("invalid loopback address"));
    }
    let token = CancellationToken::new();
    let _publication = provision::publish(&options);
    let app = build_router(handler, options, token.clone(), setup);
    eprintln!("mijia-geek-mcp listening on {address}/mcp");
    ready();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! { _=shutdown => (), _=token.cancelled()=>() }
        token.cancel();
    })
    .await
}
