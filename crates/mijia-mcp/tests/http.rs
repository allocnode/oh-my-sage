use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use mijia_mcp::http::{MAX_BODY, Options, router};
mod support;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

fn configured(name: &str) -> Option<String> {
    match name {
        "MCP_HTTP_HOST" => Some("0.0.0.0".into()),
        "MCP_ALLOWED_HOSTS" => Some("hub.invalid".into()),
        "MCP_AUTH_TOKEN" => Some("x".repeat(12)),
        _ => None,
    }
}

#[test]
fn defaults_and_invalid_settings() {
    let defaults = Options::parse(|_| None).unwrap();
    assert_eq!(defaults.address(), ("127.0.0.1", 3790));
    for (name, value) in [
        ("MCP_HTTP_HOST", "0.0.0.0"),
        ("MCP_HTTP_PORT", "65536"),
        ("MCP_SESSION_TTL_MINUTES", "0"),
        ("MCP_HTTP_HOST", "::"),
        ("MCP_HTTP_HOST", "[localhost]"),
        ("MCP_AUTH_TOKEN", " "),
        ("MCP_AUTH_TOKEN", " padded"),
        ("MCP_AUTH_TOKEN", "padded "),
        ("MCP_AUTH_TOKEN", "line\nbreak"),
        ("MCP_ALLOWED_HOSTS", "nas.local:abc"),
        ("MCP_ALLOWED_HOSTS", "http://nas.local"),
        ("MCP_ALLOWED_HOSTS", "[::1]:x"),
        ("MCP_ALLOWED_HOSTS", "nas.local:65536"),
        ("MCP_ALLOWED_HOSTS", "nas.local:"),
        ("MCP_ALLOWED_HOSTS", "user@nas.local"),
        ("MCP_ALLOWED_HOSTS", "nas..local"),
        ("MCP_ALLOWED_HOSTS", "[nas.local]:443"),
    ] {
        assert!(Options::parse(|key| (key == name).then(|| value.to_owned())).is_err());
    }
}

#[tokio::test]
async fn recovery_requires_local_peer_host_and_operator_authorization() {
    use axum::extract::ConnectInfo;
    let app = router(
        support::handler(),
        Options::parse(configured).unwrap(),
        CancellationToken::new(),
    );
    for (peer, host, auth, browser, expected) in [
        ("127.0.0.1:80", "127.0.0.1", true, false, StatusCode::OK),
        (
            "192.0.2.1:80",
            "127.0.0.1",
            true,
            false,
            StatusCode::FORBIDDEN,
        ),
        (
            "127.0.0.1:80",
            "hub.invalid",
            true,
            false,
            StatusCode::FORBIDDEN,
        ),
        (
            "127.0.0.1:80",
            "127.0.0.1",
            false,
            false,
            StatusCode::FORBIDDEN,
        ),
        (
            "127.0.0.1:80",
            "127.0.0.1",
            true,
            true,
            StatusCode::FORBIDDEN,
        ),
    ] {
        let mut req = Request::post("/local/recovery")
            .extension(ConnectInfo(peer.parse::<std::net::SocketAddr>().unwrap()))
            .header("Host", host)
            .header("Content-Type", "application/json");
        if auth {
            req = req.header("Authorization", format!("Bearer {}", "x".repeat(12)));
        }
        if browser {
            req = req.header("Origin", "http://127.0.0.1");
        }
        let reply = app
            .clone()
            .oneshot(req.body(Body::from(r#"{"action":"pending"}"#)).unwrap())
            .await
            .unwrap();
        assert_eq!(reply.status(), expected);
    }
}

#[tokio::test]
async fn desktop_editor_uses_the_authenticated_writer_and_preserves_layout() {
    use mijia_service::ports::WriteMethod;
    let (ops, peer) = support::isolated(true);
    let _ = ops
        .invoke("mijia_auth", json!({"passcode":"0".repeat(6)}))
        .await;
    let app = router(
        mijia_mcp::Handler::with_operations(ops).unwrap(),
        Options::parse(configured).unwrap(),
        CancellationToken::new(),
    );
    let request = |method: &str, params: Value, auth: bool, browser: bool| {
        let mut b = Request::post("/desktop/editor").header("host", "hub.invalid");
        if auth {
            b = b.header("authorization", format!("Bearer {}", "x".repeat(12)))
        }
        if browser {
            b = b.header("origin", "http://hub.invalid")
        }
        b.body(Body::from(
            json!({"method":method,"params":params}).to_string(),
        ))
        .unwrap()
    };
    for (auth, browser) in [(false, false), (true, true)] {
        let res = app
            .clone()
            .oneshot(request("getDevList", json!({}), auth, browser))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let call = |method: &str, params: Value| {
        let fut = app.clone().oneshot(request(method, params, true, false));
        async move {
            let res = fut.await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            serde_json::from_slice::<Value>(&to_bytes(res.into_body(), MAX_BODY).await.unwrap())
                .unwrap()
        }
    };
    assert_eq!(
        call("setProperties", json!({})).await["error"],
        "editor_rejected"
    );
    let graph = call("getGraph", json!({"id":"demo"})).await["result"].clone();
    assert_eq!(graph["id"], "demo");
    assert!(graph["revision"]["baseLayoutHash"].is_string());
    let mut update =
        json!({"id":"demo","base":graph["revision"],"cfg":graph["cfg"],"nodes":graph["nodes"]});
    update["cfg"]["userData"]["tags"] = json!(["Weekend"]);
    update["nodes"][0]["cfg"]["pos"]["x"] = json!(-100);
    let saved = call("setGraph", update.clone()).await;
    assert!(saved["result"]["baseLayoutHash"].is_string());
    assert_ne!(
        saved["result"]["baseLayoutHash"],
        graph["revision"]["baseLayoutHash"]
    );
    let actual = call("getGraph", json!({"id":"demo"})).await;
    assert_eq!(
        actual["result"]["cfg"]["userData"]["tags"],
        json!(["Weekend"])
    );
    assert_eq!(actual["result"]["nodes"], update["nodes"]);
    update["nodes"][0]["cfg"]["pos"]["x"] = json!(7);
    assert_eq!(call("setGraph", update).await["error"], "editor_conflict");
    assert_eq!(peer.writes(), vec![WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn shutdown_does_not_wait_for_an_incomplete_post() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let app = router(
        support::handler(),
        Options::parse(|_| None).unwrap(),
        stop.clone(),
    );
    let shutdown = stop.clone().cancelled_owned();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
            .unwrap();
    });
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nExpect: 100-continue\r\nContent-Length: 64\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    // 100 Continue 表明分发器已经在等待正文。客户端保持发送端打开。
    let mut interim = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
    timeout(Duration::from_secs(5), stream.read_exact(&mut interim))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stop.cancel();
    timeout(Duration::from_secs(3), server)
        .await
        .expect("shutdown waited for unfinished request")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 503 "));
}

#[tokio::test]
async fn allowlist_compares_hosts_after_validating_ports() {
    let options = Options::parse(|key| match key {
        "MCP_ALLOWED_HOSTS" => {
            Some("NAS.local:3790, [::1]:3790, fe80::1, 192.0.2.1:80, [fd00::2]:443, ,".into())
        }
        _ => configured(key),
    })
    .unwrap();
    let app = router(support::handler(), options, CancellationToken::new());
    for (host, status) in [
        ("nas.local", 404),
        ("NAS.LOCAL:8080", 404),
        ("192.0.2.1:3790", 404),
        ("[::1]", 404),
        ("[fe80::1]:3790", 404),
        ("[FD00::2]:8000", 404),
        ("nas.local:", 403),
        ("nas.local:bad", 403),
        ("nas.local:65536", 403),
        ("user@nas.local", 403),
        ("[fd00::2]:x", 403),
        ("[fd00::2]extra", 403),
        ("other.invalid", 403),
    ] {
        let request = Request::get("/mcp")
            .header("host", host)
            .header(
                "authorization",
                format!("Bearer {}", configured("MCP_AUTH_TOKEN").unwrap()),
            )
            .header("accept", "text/event-stream")
            .header("mcp-session-id", "missing")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status, "{host}");
    }
}

#[tokio::test]
async fn desktop_can_authenticate_a_legacy_service_without_replacing_a_live_hub() {
    use mijia_mcp::client::{Client, Tools};
    use mijia_service::ports::LoginCode;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let app = router(
        support::handler(),
        Options::parse(|_| None).unwrap(),
        stop.clone(),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Client::connect(&format!("http://{addr}/mcp"), None)
        .await
        .unwrap();
    let code = || LoginCode::parse("0".repeat(6)).unwrap();
    let ip = "192.168.1.2".parse().unwrap();
    assert!(
        client
            .tool_names()
            .await
            .unwrap()
            .iter()
            .any(|name| name == "mijia_auth")
    );
    let state = async || {
        client
            .shared_reader()
            .call("mijia_status", json!({"verify":true}))
            .await
            .unwrap()
    };
    assert_eq!(state().await["connected"], false);
    assert!(
        client
            .login_once("203.0.113.1".parse().unwrap(), code())
            .await
            .is_err()
    );
    client.login_once(ip, code()).await.unwrap();
    assert_eq!(state().await["connected"], true);
    assert!(client.login_once(ip, code()).await.is_err());
    assert_eq!(state().await["connected"], true);
    client.close().await;
    stop.cancel();
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn oversized_incomplete_http1_upload_gets_413_and_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(
        support::handler(),
        Options::parse(|_| None).unwrap(),
        CancellationToken::new(),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for chunked in [false, true] {
        timeout(Duration::from_secs(10), async {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let framing = if chunked {
                format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", MAX_BODY + 2)
            } else {
                format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1)
            };
            let request = format!(
                "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nConnection: keep-alive\r\n{framing}"
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            if chunked {
                stream.write_all(&vec![0; MAX_BODY + 1]).await.unwrap();
            }
            // 两种请求都故意不结束上传，也不关闭写端。只有服务端主动关闭才能读到 EOF。
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 413 "));
            assert!(
                head.lines()
                    .any(|line| line.eq_ignore_ascii_case("connection: close"))
            );
            let rpc: Value = serde_json::from_str(body).unwrap();
            assert_eq!(rpc["error"]["code"], -32000);
        })
        .await
        .expect("server waited for the rest of the oversized upload");
    }
    server.abort();
}

#[tokio::test]
async fn isolated_request_policy() {
    let app = router(
        support::handler(),
        Options::parse(configured).unwrap(),
        CancellationToken::new(),
    );
    let auth = format!("Bearer {}", configured("MCP_AUTH_TOKEN").unwrap());
    for (method, host, bearer, status) in [
        ("POST", "other.invalid", auth.as_str(), 403),
        ("POST", "hub.invalid", "", 401),
        ("PUT", "hub.invalid", auth.as_str(), 405),
        ("GET", "hub.invalid:3790", auth.as_str(), 404),
    ] {
        let request = Request::builder()
            .method(method)
            .uri("/mcp")
            .header("host", host)
            .header("authorization", bearer)
            .header("accept", "text/event-stream")
            .header("mcp-session-id", "missing")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status);
    }
    for declared in [true, false] {
        let mut request = Request::post("/mcp")
            .header("host", "hub.invalid")
            .header("authorization", &auth);
        if declared {
            request = request.header("content-length", MAX_BODY + 1);
        }
        let body = if declared {
            Body::empty()
        } else {
            Body::from(vec![0u8; MAX_BODY + 1])
        };
        let response = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(response.headers()["connection"], "close");
        let rpc: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(rpc["error"]["code"], -32000);
    }
    for method in ["GET", "HEAD"] {
        let req = Request::builder()
            .method(method)
            .uri("/healthz")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), 200);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        if method == "HEAD" {
            assert!(body.is_empty());
        } else {
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"ok":true,"connected":false})
            );
        }
    }
}
