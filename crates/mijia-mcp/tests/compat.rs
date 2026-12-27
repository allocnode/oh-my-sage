//! Legacy JSON-RPC clients run entirely in memory, with no sockets or real hub.
use std::time::Duration;

use bytes::Bytes;
use http::Request;
use http_body_util::{BodyExt, Full};
use mijia_mcp::{
    Handler,
    http::{Transport, transport},
    result::{DISPLAY_LIMIT, STRUCTURED_LIMIT, cap, reply},
    stdio,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    time::timeout,
};
mod support;

const VERSIONS: [&str; 2] = ["2025-03-26", "2025-06-18"];
const WAIT: Duration = Duration::from_secs(5);

fn conversation(version: &str) -> Vec<Value> {
    let mut frames = vec![
        json!({"jsonrpc":"2.0","method":"initialize","id":0,"params":{
            "protocolVersion":version, "clientInfo":{"name":"fixture","version":"1"},"capabilities":{}
        }}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","method":"tools/list","id":10}),
    ];
    frames.extend(
        pairs()
            .into_iter()
            .take(3)
            .map(|mut pair| pair["request"].take()),
    );
    frames
}

fn pairs() -> Vec<Value> {
    serde_json::from_str(include_str!("../../../tests/fixtures/mcp/calls.json")).unwrap()
}

fn connected_requests() -> [Value; 2] {
    [
        json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"mijia_status","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"mijia_get_graph","arguments":{"id":"demo","format":"text"}}}),
    ]
}

fn login() -> Value {
    json!({"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"mijia_auth","arguments":{"passcode":"0".repeat(6)}}})
}

fn disconnect() -> Value {
    json!({"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"mijia_disconnect","arguments":{}}})
}

fn session_frames(version: &str) -> Vec<Value> {
    let mut frames = conversation(version);
    frames.push(login());
    frames.extend(connected_requests());
    // Compare exact legacy envelopes after rmcp has negotiated the protocol.
    frames.extend(
        pairs()
            .into_iter()
            .skip(3)
            .take(2)
            .map(|mut pair| pair["request"].take()),
    );
    frames.push(disconnect());
    frames
}

fn check(version: &str, request: &Value, response: &Value) {
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(request["id"], response["id"]);
    let result = &response["result"];
    match request["method"].as_str().unwrap() {
        "initialize" => {
            assert_eq!(result["protocolVersion"], version);
            assert_eq!(result["serverInfo"]["name"], "oh-my-sage");
            assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        }
        "tools/list" => {
            let tools = result["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 47);
            let reference: Value =
                serde_json::from_str(include_str!("../../../tests/fixtures/mcp/catalog.json"))
                    .unwrap();
            let native: Value = serde_json::from_str(include_str!(
                "../../../tests/fixtures/mcp/native-catalog.json"
            ))
            .unwrap();
            let expected = reference["tools"]
                .as_array()
                .unwrap()
                .iter()
                .chain(native["tools"].as_array().unwrap());
            for (tool, expected) in tools.iter().zip(expected) {
                let name = expected["name"].as_str().unwrap();
                for field in [
                    "name",
                    "title",
                    "description",
                    "inputSchema",
                    "outputSchema",
                    "annotations",
                ] {
                    assert_eq!(tool[field], expected[field], "{name}.{field}");
                }
                if name == "mijia_get_graph" {
                    assert_eq!(
                        tool["outputSchema"]["properties"]["graph"]["properties"]["nodes"]["items"]
                            ["type"],
                        "object"
                    );
                }
            }
        }
        "tools/call" if request["id"] == 18 || request["id"] == 19 => {
            assert_eq!(result["structuredContent"]["success"], true);
            assert_eq!(
                result["structuredContent"]["connected"],
                request["id"] == 18
            );
        }
        "tools/call" if request["id"] == 20 => {
            assert_eq!(result["structuredContent"], json!({"connected":true}))
        }
        "tools/call" if request["id"] == 21 => {
            let data = &result["structuredContent"];
            assert_eq!(data["text"], "a onLoad");
            assert_eq!(data["hash"], "eff114b7f6403aad");
            assert_eq!(data["layoutHash"], "9631aae30524fd11");
        }
        "tools/call" => {
            let pair = pairs()
                .into_iter()
                .find(|p| p["request"] == *request)
                .unwrap();
            assert_eq!(result, &pair["response"]["result"]);
        }
        _ => panic!("unexpected response"),
    }
}

#[tokio::test]
async fn legacy_stdio() {
    for version in VERSIONS {
        let (server, client) = tokio::io::duplex(65536);
        let (reader, writer) = tokio::io::split(server);
        let handler = support::handler();
        let task = tokio::spawn(stdio::serve(handler, reader, writer));
        let (reader, mut writer) = tokio::io::split(client);
        let mut lines = BufReader::new(reader).lines();
        for request in session_frames(version) {
            writer
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            if request.get("id").is_none() {
                continue;
            }
            let line = timeout(WAIT, lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            check(version, &request, &serde_json::from_str(&line).unwrap());
        }
        writer.shutdown().await.unwrap();
        timeout(WAIT, task).await.unwrap().unwrap().unwrap();
    }
}

async fn exchange(service: &Transport, version: &str, session: &mut Option<String>, frame: Value) {
    let mut request = Request::post("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(id) = session.as_ref() {
        request = request
            .header("mcp-session-id", id)
            .header("mcp-protocol-version", version);
    }
    let response = service
        .handle(
            request
                .body(Full::new(Bytes::from(frame.to_string())))
                .unwrap(),
        )
        .await;
    assert!(response.status().is_success(), "{}", response.status());
    if session.is_none() {
        *session = Some(
            response.headers()["mcp-session-id"]
                .to_str()
                .unwrap()
                .to_owned(),
        );
    }
    if frame.get("id").is_none() {
        return;
    }
    let mut body = response.into_body();
    let mut bytes = vec![];
    while let Some(part) = body.frame().await {
        if let Ok(data) = part.unwrap().into_data() {
            bytes.extend_from_slice(&data);
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for line in text.lines() {
            let candidate = line.strip_prefix("data:").unwrap_or(line).trim();
            if let Ok(value) = serde_json::from_str::<Value>(candidate)
                && value.get("id").is_some()
            {
                check(version, &frame, &value);
                return;
            }
        }
    }
    panic!("no response to {}", frame["method"]);
}

#[tokio::test]
async fn conditional_read_of_empty_graph_uses_the_frozen_legacy_envelope() {
    let conditional = pairs()
        .into_iter()
        .find(|p| p["case"] == "conditional read of an empty graph")
        .unwrap();
    for version in VERSIONS {
        let service = transport(
            support::empty_graph_handler(),
            vec!["localhost".into()],
            Duration::from_secs(60),
        );
        let mut session = None;
        let frames = conversation(version).into_iter().take(2).chain([
            login(),
            conditional["request"].clone(),
            disconnect(),
        ]);
        for frame in frames {
            timeout(WAIT, exchange(&service, version, &mut session, frame))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn legacy_http() {
    let service = transport(
        support::handler(),
        vec!["localhost".into()],
        Duration::from_secs(1800),
    );
    for version in VERSIONS {
        let mut session = None;
        for request in session_frames(version) {
            timeout(WAIT, exchange(&service, version, &mut session, request))
                .await
                .unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn http_session_expiry_and_stream_ownership_are_independent_of_shared_login() {
    let ops = support::operations();
    let server = Handler::with_operations(ops.clone()).unwrap();
    let service = transport(
        server.clone(),
        vec!["localhost".into()],
        Duration::from_secs(60),
    );
    let mut clients = [None, None];
    for (version, session) in VERSIONS.into_iter().zip(&mut clients) {
        for frame in conversation(version).into_iter().take(2) {
            timeout(WAIT, exchange(&service, version, session, frame))
                .await
                .unwrap();
        }
    }
    assert_ne!(clients[0], clients[1]);
    exchange(&service, VERSIONS[0], &mut clients[0], login()).await;
    for (version, session) in VERSIONS.into_iter().zip(&mut clients) {
        for request in connected_requests() {
            timeout(WAIT, exchange(&service, version, session, request))
                .await
                .unwrap();
        }
    }
    let session_request = |method: &str, index: usize| {
        Request::builder()
            .method(method)
            .uri("/mcp")
            .header("host", "localhost")
            .header("accept", "text/event-stream")
            .header("mcp-protocol-version", VERSIONS[index])
            .header("mcp-session-id", clients[index].as_ref().unwrap())
            .body(Full::new(Bytes::new()))
            .unwrap()
    };
    let stream = service.handle(session_request("GET", 1)).await;
    assert!(stream.status().is_success());
    tokio::time::sleep(Duration::from_secs(125)).await;
    let stale = service.handle(session_request("GET", 0)).await;
    assert_eq!(stale.status(), 404);
    let mut active = clients[1].clone();
    timeout(
        WAIT,
        exchange(
            &service,
            VERSIONS[1],
            &mut active,
            connected_requests()[0].clone(),
        ),
    )
    .await
    .unwrap();
    drop(stream);
    assert!(
        service
            .handle(session_request("DELETE", 1))
            .await
            .status()
            .is_success()
    );
    assert_eq!(
        service.handle(session_request("GET", 1)).await.status(),
        404
    );
    assert!(server.connected());
    let mut fresh = None;
    for frame in conversation(VERSIONS[0]).into_iter().take(2) {
        exchange(&service, VERSIONS[0], &mut fresh, frame).await;
    }
    exchange(&service, VERSIONS[0], &mut fresh, disconnect()).await;
    assert!(!server.connected());
}

#[tokio::test]
async fn injected_tool_handlers_follow_read_schemas() {
    let operations = support::operations();
    let server = Handler::with_operations(operations.clone()).unwrap();
    assert!(!server.connected());
    let login = operations
        .invoke("mijia_auth", json!({"passcode":"0".repeat(6)}))
        .await;
    assert_ne!(login.is_error, Some(true));
    assert!(server.connected());
    let list: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp/catalog.json")).unwrap();
    let expected = list["tools"].as_array().unwrap();
    for (name, args) in [
        ("mijia_get_graphs", json!({})),
        ("mijia_get_graph", json!({"id":"demo","detail":"summary"})),
        (
            "mijia_get_graph",
            json!({"id":"demo","focus":["a","missing"],"depth":0}),
        ),
        (
            "mijia_get_graph",
            json!({"id":"demo","node_ids":["a","missing"]}),
        ),
        ("mijia_get_graph", json!({"id":"demo","format":"text"})),
        ("mijia_get_graph", json!({"id":"demo","detail":"full"})),
        (
            "mijia_get_graph",
            json!({"id":"demo","node_ids":["missing"]}),
        ),
        ("mijia_get_devices", json!({})),
        ("mijia_get_device", json!({"dids":["lamp","missing"]})),
        (
            "mijia_get_device",
            json!({"dids":["lamp","missing"],"siids":[2],"detail":"full","response_format":"json"}),
        ),
        ("mijia_find_device_usage", json!({"dids":["missing"]})),
        ("mijia_check_layout", json!({"id":"demo"})),
        ("mijia_query_rules", json!({"nodeType":"onLoad"})),
        ("mijia_get_log", json!({"summary":true})),
        ("mijia_get_log", json!({})),
        (
            "mijia_validate_graph",
            json!({"graph":{"id":"demo","nodes":[{}]}}),
        ),
        ("mijia_validate_graph_capabilities", json!({"id":"demo"})),
        ("mijia_get_variables", json!({})),
        (
            "mijia_get_variables",
            json!({"scope":"Rdemo","response_format":"json"}),
        ),
        ("mijia_get_variable_value", json!({"id":"test"})),
        ("mijia_get_variable_config", json!({"id":"test"})),
        ("mijia_call_api", json!({"method":"getApiList"})),
        ("mijia_status", json!({"verify":true})),
    ] {
        let result = operations.invoke(name, args.clone()).await;
        assert_ne!(result.is_error, Some(true), "{name}: {:?}", result.content);
        let data = result.structured_content.unwrap();
        let schema = &expected.iter().find(|v| v["name"] == name).unwrap()["outputSchema"];
        assert!(
            jsonschema::validator_for(schema).unwrap().is_valid(&data),
            "{name}"
        );
        if name == "mijia_validate_graph" {
            assert_eq!(data["valid"], false);
        }
        if name == "mijia_get_graph" {
            assert_eq!(data["hash"], "eff114b7f6403aad");
            assert_eq!(data["layoutHash"], "9631aae30524fd11");
            if args["detail"] == "full" {
                assert_eq!(data["graph"]["cfg"]["userData"]["name"], "Morning");
            } else {
                assert_eq!(data["name"], "Morning");
                assert_eq!(data["enable"], true);
            }
            if args.get("focus").is_some() {
                assert_eq!(data["text"], "a onLoad");
                assert_eq!(data["missingIds"], json!(["missing"]));
            }
            if let Some(ids) = args["node_ids"].as_array() {
                assert_eq!(data["missingIds"], json!(["missing"]));
                assert_eq!(data["nodes"].as_array().unwrap().len(), ids.len() - 1);
            }
        }
        if name == "mijia_get_variables" {
            if args["scope"] == "Rdemo" {
                assert_eq!(data, json!({"scope":"Rdemo","count":0,"variables":[]}));
            } else {
                assert_eq!(data["scope"], "global");
                assert_eq!(data["variables"][0]["value"], 5);
            }
        }
        if name == "mijia_get_device" {
            assert_eq!(data["notFound"], json!(["missing"]));
            assert_eq!(data["devices"][0]["online"], false);
            assert_eq!(data["devices"][0]["properties"][0]["piid"], 1);
            assert_eq!(data["devices"][0]["geek"]["trigger"], "unavailable");
            assert_eq!(data["devices"][0]["geek"]["reasons"][0], "offline");
            assert!(data["devices"][1].get("geek").is_none());
        }
    }
    assert_eq!(
        operations
            .invoke("mijia_call_api", json!({"method":"setGraph"}))
            .await
            .is_error,
        Some(true)
    );
    assert_eq!(
        operations
            .invoke("mijia_disconnect", json!({}))
            .await
            .structured_content
            .unwrap()["connected"],
        false
    );
    assert!(!server.connected());
}

#[tokio::test]
async fn synthetic_writes_have_complete_catalog_receipts() {
    use mijia_service::ports::WriteMethod::*;
    use rmcp::ServerHandler;
    let (ops, peer) = support::isolated(true);
    let handler = Handler::with_operations(ops.clone()).unwrap();
    let catalog: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp/catalog.json")).unwrap();
    let tools = catalog["tools"].as_array().unwrap();
    let invoke = async |name: &str, args: Value| {
        let result = ops.invoke(name, args).await;
        assert_ne!(result.is_error, Some(true), "{name}: {:?}", result.content);
        let data = result.structured_content.unwrap();
        let expected = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert!(
            jsonschema::validator_for(&expected["outputSchema"])
                .unwrap()
                .is_valid(&data),
            "{name}"
        );
        assert!(
            data.get("truncated").is_none(),
            "unexpected fallback for {name}"
        );
        data
    };
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(handler.get_tool(name).is_some(), "{name}");
    }
    let login = invoke(
        "mijia_auth",
        json!({"passcode":"0".repeat(6),"gateway_url":"http://test.invalid"}),
    )
    .await;
    assert_eq!(login["gateway_url"], "http://test.invalid");
    let before = invoke("mijia_get_graph", json!({"id":"demo"})).await;
    for (name, params) in [
        ("mijia_patch_graph", json!({"id":"demo","add":"b delay 1s"})),
        (
            "mijia_put_graph_text",
            json!({"id":"demo","text":"a onLoad"}),
        ),
        ("mijia_update_graph", json!({"id":"demo","name":"Renamed"})),
        ("mijia_toggle_graph", json!({"id":"demo","enable":false})),
        ("mijia_delete_graph", json!({"id":"demo"})),
    ] {
        for preview in [false, true] {
            if preview && !matches!(name, "mijia_patch_graph" | "mijia_put_graph_text") {
                continue;
            }
            for base in [None, Some("bad"), Some("0000000000000000")] {
                let mut args = params.clone();
                if let Some(base) = base {
                    args["baseHash"] = json!(base);
                }
                if preview {
                    args["dryRun"] = json!(true);
                }
                let rejected = ops.invoke(name, args).await;
                assert_eq!(
                    rejected.is_error,
                    Some(true),
                    "{name} {base:?} preview={preview}"
                );
                if base != Some("0000000000000000") {
                    assert!(
                        rejected.content[0]
                            .as_text()
                            .unwrap()
                            .text
                            .contains("baseHash")
                    );
                }
                assert!(peer.writes().is_empty());
            }
        }
    }
    let mut patch = json!({"id":"demo","baseHash":before["hash"],"add":"b delay 1s","dryRun":true});
    let preview = invoke("mijia_patch_graph", patch.clone()).await;
    assert!(peer.writes().is_empty());
    patch["dryRun"] = json!(false);
    let saved = invoke("mijia_patch_graph", patch.clone()).await;
    assert_eq!(preview["hash"], saved["hash"]);
    assert_eq!(preview["layoutHash"], saved["layoutHash"]);
    assert_eq!(
        ops.invoke("mijia_patch_graph", patch).await.is_error,
        Some(true)
    );
    let put=invoke("mijia_put_graph_text",json!({"id":"demo","text":"a onLoad","baseHash":saved["hash"],"baseLayoutHash":saved["layoutHash"]})).await;
    assert_eq!(put["text"], "a onLoad");
    assert_eq!(put["hash"], before["hash"]);
    invoke(
        "mijia_update_graph",
        json!({"id":"demo","baseHash":put["hash"],"name":"Renamed"}),
    )
    .await;
    invoke(
        "mijia_toggle_graph",
        json!({"id":"demo","baseHash":put["hash"],"enable":false}),
    )
    .await;
    invoke(
        "mijia_delete_graph",
        json!({"id":"demo","baseHash":put["hash"]}),
    )
    .await;
    let created = invoke(
        "mijia_create_graph",
        json!({"name":"Other","text":"a onLoad"}),
    )
    .await;
    assert_eq!(created["graphId"].as_str().unwrap().len(), 13);
    invoke(
        "mijia_create_variable",
        json!({"id":"x","type":"number","value":"0"}),
    )
    .await;
    invoke("mijia_set_variable", json!({"id":"x","value":3})).await;
    invoke("mijia_delete_variable", json!({"id":"x"})).await;
    let begun = invoke("mijia_graph_draft_begin", json!({"name":"Example"})).await;
    let draft = &begun["draftId"];
    let node = json!({"id":"start","type":"onLoad","cfg":{},"inputs":{},"outputs":{"output":[]},"props":{}});
    let batch = json!({"draftId":draft,"nodes":[node]});
    assert_eq!(
        invoke("mijia_graph_draft_append", batch.clone()).await["nodeCount"],
        1
    );
    assert_eq!(
        invoke("mijia_graph_draft_append", batch).await["appended"],
        0
    );
    invoke(
        "mijia_graph_draft_edit",
        json!({"draftId":draft,"upsert":[node]}),
    )
    .await;
    let args = json!({"draftId":draft});
    assert_eq!(
        invoke("mijia_graph_draft_status", args.clone()).await["status"],
        "building"
    );
    let result = invoke("mijia_graph_draft_commit", args.clone()).await;
    assert_eq!(
        invoke("mijia_graph_draft_commit", args.clone()).await["graphId"],
        result["graphId"]
    );
    assert_eq!(
        invoke("mijia_graph_draft_discard", args).await["discarded"],
        true
    );
    assert_eq!(
        peer.writes(),
        [
            SaveGraph,
            SaveGraph,
            SaveGraph,
            ChangeGraphConfig,
            DeleteGraph,
            SaveGraph,
            CreateVariable,
            SetVariable,
            DeleteVariable,
            SaveGraph
        ]
    );
}

#[test]
fn limits_apply_to_bytes_and_preserve_write_receipts() {
    for limit in [0, 5, 112, DISPLAY_LIMIT] {
        assert!(cap(&"文".repeat(DISPLAY_LIMIT), limit, "hint").len() <= limit);
    }
    let payload = json!({"graphId":"demo", "message":"ok", "text":"x".repeat(STRUCTURED_LIMIT)});
    assert_eq!(
        reply(payload.clone(), false, None, DISPLAY_LIMIT).is_error,
        Some(true)
    );
    let receipt = reply(payload, true, None, DISPLAY_LIMIT)
        .structured_content
        .unwrap();
    assert_eq!(receipt["graphId"], "demo");
    assert_eq!(receipt["truncated"], true);
    assert!(receipt.get("text").is_none());
}
