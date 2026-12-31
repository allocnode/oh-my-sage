//! Operator/CI-only process test. Exercise the real HTTP client against a
//! stateless loopback MCP peer with scripted replies and no gateway adapter.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_mijia-geek-mcp");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const FILE: &str = "rules with spaces/demo.rule";
const FIXTURE: &str = include_str!("../../../tests/fixtures/rules/demo.rule");
const LIMIT: Duration = Duration::from_secs(20);

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

// One bounded HTTP/1.1 POST per connection. No session ID, SSE or redirects.
fn request(socket: &mut TcpStream) -> Value {
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input = BufReader::new(socket.take(64 * 1024));
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    assert_eq!(line, "POST /mcp HTTP/1.1\r\n");
    let mut authorized = false;
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(input.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        if key.eq_ignore_ascii_case("authorization") {
            authorized = value.trim() == "Bearer cli-fixture-only";
        }
        if key.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    assert!(authorized);
    let size = length.unwrap();
    assert!(size <= 32 * 1024);
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

type Exchange<'a> = (&'a str, Value, Value);

fn respond(mut socket: TcpStream, step: usize, expected: &Exchange<'_>) {
    let frame = request(&mut socket);
    assert_eq!(frame["jsonrpc"], "2.0");
    let result = match step {
        0 => {
            assert_eq!(frame["method"], "initialize");
            let params = &frame["params"];
            assert_eq!(params["protocolVersion"], "2025-06-18");
            assert_eq!(params["clientInfo"]["name"], "mijia-geek-rules");
            assert_eq!(params["clientInfo"]["version"], VERSION);
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},
                "serverInfo":{"name":"oh-my-sage","version":"fixture"}})
        }
        1 => {
            assert_eq!(frame["method"], "notifications/initialized");
            write!(
                socket,
                "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            return;
        }
        2 if expected.0 == "mijia_put_graph_text" => {
            assert_eq!(frame["method"], "tools/call");
            assert_eq!(frame["params"]["name"], "mijia_get_graph");
            assert_eq!(
                frame["params"]["arguments"],
                json!({"id":"demo","detail":"summary"})
            );
            structured(json!({"id":"demo","name":"Morning","enable":true,
                "hash":expected.1["baseHash"],"layoutHash":expected.1["baseLayoutHash"]}))
        }
        2 | 3 => {
            assert_eq!(frame["method"], "tools/call");
            assert_eq!(frame["params"]["name"], expected.0);
            assert_eq!(frame["params"]["arguments"], expected.1);
            expected.2.clone()
        }
        _ => panic!("unexpected extra HTTP request, possibly a retried write"),
    };
    let body = json!({"jsonrpc":"2.0","id":frame["id"],"result":result}).to_string();
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

struct Fixture {
    listener: TcpListener,
    root: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self {
            listener,
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn run(&self, args: &[&str], expected: Option<Exchange<'_>>, success: bool) -> String {
        let root = self.root.path();
        let address = self.listener.local_addr().unwrap();
        let mut command = Command::new(BIN);
        command
            .args(args)
            .current_dir(root)
            .env_clear()
            .env("OH_MY_SAGE_LANG", "en")
            .env("OH_MY_SAGE_URL", format!("http://{address}/mcp"))
            .env("OH_MY_SAGE_STATE_DIR", root.join("state"))
            .env("OH_MY_SAGE_TOKEN", "cli-fixture-only")
            .env("NO_PROXY", "*")
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("LOCALAPPDATA", root)
            .env("TEMP", root)
            .env("TMP", root)
            .env("TMPDIR", root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        let mut child = Running(command.spawn().unwrap());
        let deadline = Instant::now() + LIMIT;
        let mut step = 0;
        let status = loop {
            assert!(Instant::now() < deadline, "CLI timeout: {args:?}");
            match self.listener.accept() {
                Ok((socket, peer)) => {
                    assert!(peer.ip().is_loopback());
                    respond(
                        socket,
                        step,
                        expected.as_ref().expect("unexpected network request"),
                    );
                    step += 1;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if let Some(status) = child.0.try_wait().unwrap() {
                        break status;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("loopback accept: {error}"),
            }
        };
        let mut out = String::new();
        let mut err = String::new();
        child
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        child
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        assert!(!out.contains("cli-fixture-only") && !err.contains("cli-fixture-only"));
        assert_eq!(status.success(), success, "{args:?}: {err}");
        assert_eq!(
            step,
            match expected {
                Some(("mijia_put_graph_text", _, _)) => 4,
                Some(_) => 3,
                None => 0,
            },
            "{args:?}: {err}"
        );
        if success { out } else { err }
    }
}

fn structured(data: Value) -> Value {
    // The display text is deliberately not JSON.
    json!({"content":[{"type":"text","text":"display only"}],"structuredContent":data})
}

#[test]
fn verify_keeps_valid_devices_when_a_peer_omits_one_urn() {
    let fixture = Fixture::new();
    let model = json!({"siid":2,"piid":1,"desc":"Switch","access":["read"],"dtype":"bool"});
    let response = json!({"count":2,"notFound":[],"devices":[
        {"did":"absent","found":true},
        {"did":"lamp","found":true,"urn":"urn:fixture:light","properties":[model],"actions":[],"events":[],
          "evidence":{"items":[{"siid":2,"piid":1,"cards":["deviceGet","deviceGetSetVar"],"editor":"available",
          "visibility":"standard","spec":{"access":["read"],"format":"bool"},"stored":[]}],
          "summary":{"declared":1,"eligible":1,"unknown":0,"unavailable":0,"stored":0}}}
    ],"evidenceScan":{"complete":true,"skipped":[],"scanned":0}});
    let run = |index: usize| {
        let entry = &response["devices"][index];
        let did = entry["did"].as_str().unwrap();
        let page = json!({"count":1,"notFound":[],"devices":[entry],"evidenceScan":response["evidenceScan"]});
        let args = json!({"dids":[did],"detail":"full","evidence":true,"response_format":"json"});
        let out = fixture.run(
            &["rules", "scan", "--verify", did],
            Some(("mijia_get_device", args, structured(page))),
            true,
        );
        serde_json::from_str::<Value>(&out).unwrap()
    };
    let missing = run(0);
    assert_eq!(missing["complete"], false);
    assert_eq!(missing["devices"][0]["error"], "spec_unavailable");
    let report = run(1);
    assert_eq!(report["complete"], true);
    assert_eq!(report["verification"]["passedSamples"], 2);
    assert_eq!(report["verification"]["timedQueryCandidates"], 1);
    assert_eq!(
        report["devices"][0]["evidence"]["items"][0]["nativeCards"],
        json!(["deviceGet", "deviceGetSetVar"])
    );
}

#[test]
fn help_version_and_session_controls_do_not_contact_the_server() {
    let fixture = Fixture::new();
    assert_eq!(fixture.run(&["--version"], None, true).trim(), VERSION);
    assert!(fixture.run(&["--help"], None, true).contains("rules push"));
    for name in ["mijia_auth", "mijia_disconnect"] {
        assert!(
            fixture
                .run(&["rules", "call", name], None, false)
                .contains(name)
        );
    }
}

#[test]
fn local_rehearsal_reads_json_without_opening_a_gateway_connection() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    let input = json!({"graph":{"nodes":[
        {"id":"start","type":"onLoad","outputs":{"output":["lamp.trigger"]}},
        {"id":"lamp","type":"deviceOutput","props":{"did":"test","siid":2,"piid":1,"value":true}}
    ]}});
    fs::write(root.join("a.json"), format!("\u{feff}{input}")).unwrap();
    let mut after = input.clone();
    after["graph"]["nodes"][1]["props"]["value"] = json!(false);
    fs::write(root.join("b.json"), after.to_string()).unwrap();
    fs::write(root.join("scenario.json"), "{}").unwrap();
    let run: Value = serde_json::from_str(&fixture.run(
        &["rules", "simulate", "a.json", "scenario.json", "--json"],
        None,
        true,
    ))
    .unwrap();
    assert_eq!(run["execute"], false);
    assert_eq!(run["actions"][0]["value"], true);
    let compare: Value = serde_json::from_str(&fixture.run(
        &["rules", "compare", "a.json", "b.json", "scenario.json"],
        None,
        true,
    ))
    .unwrap();
    assert_eq!(compare["before"], run);
    assert_eq!(compare["changed"], true);
    assert_eq!(compare["added"][0]["value"], false);
    assert_eq!(compare["removed"][0]["value"], true);
    fixture.run(
        &["rules", "simulate", "a.json", "scenario.json", "--execute"],
        None,
        false,
    );
    fixture.run(
        &["rules", "compare", "a.json", "scenario.json"],
        None,
        false,
    );
    fixture.run(
        &["rules", "simulate", "missing", "scenario.json"],
        None,
        false,
    );
    fs::write(
        root.join("scenario.json"),
        r#"{"events":[{"at":0,"node":"missing"}]}"#,
    )
    .unwrap();
    let message = fixture.run(
        &["rules", "simulate", "a.json", "scenario.json"],
        None,
        false,
    );
    assert!(message.contains("unknown source card ID"), "{message}");
    assert!(!root.join("state").exists());
    assert_eq!(
        fs::read_to_string(root.join("a.json")).unwrap(),
        format!("\u{feff}{input}")
    );
}

#[test]
fn scan_requires_opt_in_for_local_reads_and_never_guesses_legacy_support() {
    let fixture = Fixture::new();
    let evidence: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/geek-evidence.json")).unwrap();
    let response = json!({"count":1,"notFound":[],"devices":[{"did":"d","found":true,"evidence":evidence["expected"]}],"evidenceScan":evidence["evidenceScan"]});
    let args = json!({"dids":["d"],"evidence":true,"response_format":"json"});
    let out = fixture.run(
        &["rules", "scan", "d"],
        Some((
            "mijia_get_device",
            args.clone(),
            structured(response.clone()),
        )),
        true,
    );
    let result: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(result["summary"], evidence["expected"]["summary"]);
    assert_eq!(result["skippedGraphs"], json!(["missing"]));
    assert_eq!(result["local"], false);
    assert_eq!(result["complete"], false);
    assert!(result["checkedAt"].as_u64().is_some_and(|ms| ms > 0));
    assert!(result["devices"][0].get("evidence").is_none());
    let out = fixture.run(
        &["rules", "scan", "--details", "d"],
        Some(("mijia_get_device", args.clone(), structured(response))),
        true,
    );
    let result: Value = serde_json::from_str(&out).unwrap();
    let prop = &result["devices"][0]["evidence"]["items"][2];
    assert_eq!(prop["access"], json!(["notify", "read", "write"]));
    assert_eq!(prop["stored"][0]["nodeId"], "p");
    assert!(prop.get("spec").is_none());
    let legacy = json!({"count":1,"notFound":[],"devices":[{"did":"d","found":true}]});
    let err = fixture.run(
        &["rules", "scan", "d"],
        Some(("mijia_get_device", args, structured(legacy))),
        false,
    );
    assert!(err.contains("0.6.0"));
    fixture.run(&["rules", "scan", "d", "d"], None, false);
    fixture.run(&["rules", "scan", "--shared", "--shared"], None, false);
    fixture.run(&["rules", "scan", "--local", "--local"], None, false);
    fixture.run(&["rules", "scan", "--verify", "--verify"], None, false);
    fixture.run(&["rules", "push", "--verify"], None, false);
    fixture.run(&["rules", "pull", "--local"], None, false);
}

#[test]
fn real_cli_uses_structured_http_replies_and_chains_confirmed_revisions() {
    let fixture = Fixture::new();
    let file = fixture.root.path().join(FILE);
    let base = "eff114b7f6403aad";
    let layout = "9631aae30524fd11";
    let status = json!({"connected":false,"responsive":false});
    let output = fixture.run(
        &["rules", "call", "mijia_status", r#"{"verify":true}"#],
        Some((
            "mijia_status",
            json!({"verify":true}),
            structured(status.clone()),
        )),
        true,
    );
    assert_eq!(serde_json::from_str::<Value>(&output).unwrap(), status);
    let graph = json!({"id":"demo","name":"Morning","enable":true,"hash":base,
        "layoutHash":layout,"text":"a onLoad"});
    fixture.run(
        &["rules", "pull", "demo", "--dir", "rules with spaces"],
        Some((
            "mijia_get_graph",
            json!({"id":"demo","format":"text"}),
            structured(graph.clone()),
        )),
        true,
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), FIXTURE);
    let output = fixture.run(
        &["rules", "status", "--dir", "rules with spaces"],
        Some((
            "mijia_get_graph",
            json!({"id":"demo","format":"text"}),
            structured(graph),
        )),
        true,
    );
    assert!(output.starts_with("unchanged "));

    let edited = format!("{FIXTURE}b delay 1s\n");
    fs::write(&file, &edited).unwrap();
    let put = "mijia_put_graph_text";
    let mut args = json!({"id":"demo","baseHash":base,"baseLayoutHash":layout,
        "text":"a onLoad\nb delay 1s","dryRun":true});
    let preview = json!({"graphId":"demo","message":"preview","hash":"1111111111111111",
        "layoutHash":"2222222222222222","warnings":["preview warning"]});
    let output = fixture.run(
        &["rules", "push", FILE, "--dry-run"],
        Some((put, args.clone(), structured(preview))),
        true,
    );
    assert!(output.contains("preview warning"));
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    args["dryRun"] = json!(false);
    for (hash, pos, appended) in [
        ("1111111111111111", "2222222222222222", "c delay 2s"),
        ("3333333333333333", "4444444444444444", "d delay 3s"),
    ] {
        let saved = json!({"graphId":"demo","message":"saved","hash":hash,"layoutHash":pos,
            "text":args["text"]});
        fixture.run(
            &["rules", "push", FILE],
            Some((put, args.clone(), structured(saved))),
            true,
        );
        let current = fs::read_to_string(&file).unwrap();
        assert!(current.contains(&format!("# base: {hash}\n# layout: {pos}\n")));
        assert!(current.ends_with(&format!("{}\n", args["text"].as_str().unwrap())));
        args["baseHash"] = json!(hash);
        args["baseLayoutHash"] = json!(pos);
        args["text"] = json!(format!("{}\n{appended}", args["text"].as_str().unwrap()));
        fs::write(&file, format!("{current}{appended}\n")).unwrap();
    }
    let before = fs::read(&file).unwrap();
    let rejected = json!({"isError":true,"content":[{"type":"text","text":"stale baseHash"}]});
    let failure = fixture.run(&["rules", "push", FILE], Some((put, args, rejected)), false);
    assert!(failure.contains("stale baseHash"));
    assert_eq!(fs::read(file).unwrap(), before);
}

#[test]
fn only_desktop_owned_http_exits_when_the_parent_pipe_closes() {
    for desktop in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(BIN);
        cmd.arg("--http")
            .env_clear()
            .current_dir(root.path())
            .env("OH_MY_SAGE_STATE_DIR", root.path().join("state"))
            .env("MIJIA_LIVE_GATEWAY", "0")
            .env("MCP_HTTP_HOST", "127.0.0.1")
            .env("MCP_HTTP_PORT", "0")
            .env("MCP_AUTH_TOKEN", "cli-fixture-only")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::null());
        #[cfg(windows)]
        cmd.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        if desktop {
            cmd.env("OH_MY_SAGE_DESKTOP_STDIN", "1");
        }
        let mut child = Running(cmd.spawn().unwrap());
        let stderr = child.0.stderr.take().unwrap();
        let (send, ready) = std::sync::mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.starts_with("mijia-geek-mcp listening on 127.0.0.1:") {
                    let _ = send.send(());
                }
            }
        });
        ready.recv_timeout(LIMIT).unwrap();
        assert!(child.0.try_wait().unwrap().is_none());
        drop(child.0.stdin.take());
        let until = Instant::now()
            + if desktop {
                LIMIT
            } else {
                Duration::from_millis(350)
            };
        let stopped = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break true;
            }
            if Instant::now() >= until {
                break false;
            }
            thread::sleep(Duration::from_millis(15));
        };
        drop(child);
        reader.join().unwrap();
        assert_eq!(stopped, desktop);
    }
}
