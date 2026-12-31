use super::*;
use mijia_service::ports::Operation;
use std::sync::Mutex;

const EXAMPLE: &str = include_str!("../../../../tests/fixtures/rules/demo.rule");
const CONTENT: &str = "eff114b7f6403aad";
const LAYOUT: &str = "9631aae30524fd11";

// Synthetic revisions only. The mock enforces the previous pair on each
// request, allowing tests to detect reuse of a stale or preview revision.
struct Remote {
    saved: Value,
    writes: usize,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            saved: json!({"id":"demo","name":"Morning","enable":true,"text":"a onLoad",
                "hash":CONTENT,"layoutHash":LAYOUT}),
            writes: 0,
        }
    }
}

impl Remote {
    fn put(&mut self, args: &Value) -> Result<Value> {
        if args["id"] != self.saved["id"] || args["baseHash"] != self.saved["hash"] {
            return Err(Error::Conflict("stale baseHash"));
        }
        if args
            .get("baseLayoutHash")
            .is_some_and(|v| v != &self.saved["layoutHash"])
        {
            return Err(Error::Conflict("stale baseLayoutHash"));
        }
        let next = self.writes + 1;
        let mut result = json!({
            "graphId":args["id"], "message":"saved",
            "hash":format!("{next:016x}"), "layoutHash":format!("{:016x}", next + 100),
        });
        if args["dryRun"] == true {
            result["message"] = json!("preview");
            result["warnings"] = json!(["preview warning"]);
        } else {
            self.writes = next;
            result["text"] = args["text"].clone();
            for key in ["hash", "layoutHash", "text"] {
                self.saved[key] = result[key].clone();
            }
        }
        Ok(result)
    }
}

#[derive(Default)]
struct Fake {
    sent: Mutex<Vec<(String, Value)>>,
    remote: Mutex<Remote>,
    reply: Option<Value>,
    concurrent_edit: Option<PathBuf>,
}

impl Tools for Fake {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> Operation<'a, Value> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((name.to_owned(), args.clone()));
            if let Some(reply) = &self.reply
                && args["detail"] != "summary"
            {
                return Ok(reply.clone());
            }
            match name {
                "mijia_get_graphs" => {
                    Ok(json!({"count":1,"graphs":[{"id":"demo","name":"Morning","enable":true}]}))
                }
                "mijia_get_graph" if args["detail"] == "full" => {
                    let hub: Value = serde_json::from_str(include_str!(
                        "../../../../tests/fixtures/hub/scenarios.json"
                    ))
                    .unwrap();
                    Ok(json!({"hash":CONTENT,"graph":hub["graphs"]["demo"]}))
                }
                "mijia_get_graph" if args["id"] == "demo" => {
                    let mut data = self.remote.lock().unwrap().saved.clone();
                    if args["detail"] == "summary" {
                        data.as_object_mut().unwrap().shift_remove("text");
                    } else {
                        assert_eq!(args["format"], "text");
                    }
                    Ok(data)
                }
                "mijia_put_graph_text" => {
                    let result = self.remote.lock().unwrap().put(&args)?;
                    if let Some(path) = &self.concurrent_edit {
                        fs::write(path, format!("{EXAMPLE}b delay 5s\n")).unwrap();
                    }
                    Ok(result)
                }
                "mijia_call_api" if args["method"] == "getDevList" => {
                    Ok(json!({"method":"getDevList","params":{},"result":{"devList":{}}}))
                }
                "mijia_status" => Ok(json!({"connected":false})),
                _ => Err(Error::Invalid("unknown request")),
            }
        })
    }
}

#[test]
fn headers_and_receipts_fail_closed() {
    let input = EXAMPLE
        .replace(
            "a onLoad",
            "<<< memo\n# base: bad\n# id: different\n>>>\na onLoad",
        )
        .replace('\n', "\r\n");
    let original = Rule::parse(&input).unwrap();
    assert_eq!(original.id, "demo");
    assert!(original.text.contains("# id: different"));
    assert!(Rule::parse(&format!("# base: abc0000000000001\n{input}")).is_err());
    assert!(Rule::parse(&EXAMPLE.replace("a onLoad", "var $x number 0")).is_err());
    for bad in [
        "",
        "# only comments",
        "var $x number 1",
        "# id: other\na onLoad",
    ] {
        let reply =
            json!({"id":"demo","text":bad,"hash":original.base,"layoutHash":original.layout});
        assert!(Rule::receipt(&reply, "demo", Some(&original)).is_err());
    }
    let mut receipt = json!({"graphId":"other","text":"a onLoad","hash":original.base,"layoutHash":original.layout});
    assert!(Rule::receipt(&receipt, "demo", Some(&original)).is_err());
    receipt["graphId"] = json!("demo");
    receipt["layoutHash"] = Value::Null;
    assert!(Rule::receipt(&receipt, "demo", Some(&original)).is_err());
    let legacy = Rule::parse(&EXAMPLE.replace("# layout: 9631aae30524fd11\n", "")).unwrap();
    assert!(legacy.arguments(false).get("baseLayoutHash").is_none());
    let reply = json!({"graphId":"demo","text":original.text,"hash":original.base,"layoutHash":original.layout});
    let refreshed = Rule::receipt(&reply, "demo", Some(&legacy)).unwrap();
    assert_eq!(refreshed.layout, original.layout);
    assert!(refreshed.text.contains("# id: different"));
    for header in [
        "# layout: 0000000000000000",
        "# enable: false",
        "# name: unexpected",
        "# base: 0000000000000000",
    ] {
        let reply = json!({"id":"demo","hash":CONTENT,"text":format!("{header}\na onLoad")});
        assert!(Rule::receipt(&reply, "demo", None).is_err());
    }
    for bad in ["../../demo", "undefined", "../example", "", "a:b"] {
        assert!(check_id(bad).is_err());
    }
}

fn command(args: &[&str]) -> Command {
    Command::parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()).unwrap()
}

#[tokio::test]
async fn push_uses_the_last_complete_receipt_and_preview_leaves_bytes_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("规则 with spaces");
    let dir = root.to_str().unwrap();
    let peer = Fake::default();
    command(&["pull", "--dir", dir])
        .execute(&peer)
        .await
        .unwrap();
    let status = command(&["status", "--dir", dir]);
    status.execute(&peer).await.unwrap();
    let path = root.join("demo.rule");
    let file = path.to_str().unwrap();
    assert_eq!(read(&path).unwrap(), EXAMPLE);
    let text = "<<< memo\n# id: other\n# name: 备注\n# base: invalid\n>>>\na onLoad";
    let edited = EXAMPLE
        .replace("# layout: 9631aae30524fd11\n", "")
        .replace("a onLoad", text)
        .replace('\n', "\r\n");
    fs::write(&path, &edited).unwrap();
    let preview = command(&["push", file, "--dry-run"]);
    preview.execute(&peer).await.unwrap();
    assert_eq!(read(&path).unwrap(), edited);
    assert_eq!(peer.remote.lock().unwrap().writes, 0);
    let push = command(&["push", file]);
    push.execute(&peer).await.unwrap();
    let first = Rule::parse(&read(&path).unwrap()).unwrap();
    assert_eq!(first.text, text);
    assert!(first.layout.is_some());
    let next = format!("{text}\nb delay 1s");
    fs::write(&path, first.encode().replace(text, &next)).unwrap();
    push.execute(&peer).await.unwrap();
    let second = Rule::parse(&read(&path).unwrap()).unwrap();
    assert_eq!(second.text, next);
    assert_eq!(second.id, "demo");
    assert_eq!(second.name.as_deref(), Some("Morning"));
    assert_eq!(second.enabled, Some(true));
    assert_ne!(first.base, second.base);
    assert_ne!(first.layout, second.layout);
    status.execute(&peer).await.unwrap();
    let remote = peer.remote.lock().unwrap();
    assert_eq!(remote.writes, 2);
    assert!(second.matches_status(&remote.saved).unwrap());
    assert!(!first.matches_status(&remote.saved).unwrap());
    let sent = peer.sent.lock().unwrap();
    assert_eq!(sent.len(), 10);
    assert_eq!(sent[0].0, "mijia_get_graphs");
    assert_eq!(sent[1].1, json!({"id":"demo","format":"text"}));
    for i in [2, 9] {
        assert_eq!(sent[i].1, json!({"id":"demo","format":"text"}));
    }
    for i in [3, 5, 7] {
        assert_eq!(sent[i].1, json!({"id":"demo","detail":"summary"}));
    }
    for (i, dry_run) in [(4, true), (6, false)] {
        assert_eq!(
            sent[i].1,
            json!({"id":"demo","text":text,"baseHash":CONTENT,"dryRun":dry_run})
        );
    }
    assert_eq!(
        sent[8].1,
        json!({"id":"demo","text":next,"baseHash":first.base,
        "baseLayoutHash":first.layout,"dryRun":false})
    );
}

#[tokio::test]
async fn incomplete_or_duplicate_lists_stop_before_any_file_is_written() {
    let dir = tempfile::tempdir().unwrap();
    for reply in [
        json!({"count":1,"graphs":[{"id":"demo"}],"truncated":true}),
        json!({"count":2,"graphs":[{"id":"demo"}]}),
        json!({"count":2,"graphs":[{"id":"demo"},{"id":"demo"}]}),
        json!({"count":2,"graphs":[{"id":"demo"},{"id":"../invalid"}]}),
    ] {
        let peer = Fake {
            reply: Some(reply),
            ..Default::default()
        };
        assert!(
            Command::Pull(dir.path().to_owned(), vec![])
                .execute(&peer)
                .await
                .is_err()
        );
        assert_eq!(peer.sent.lock().unwrap().len(), 1);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn unchanged_pull_preserves_existing_file_identity_and_detects_concurrent_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.rule");
    let alias = dir.path().join("original");
    let rule = Rule::parse(EXAMPLE).unwrap();
    fs::write(&path, EXAMPLE).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    save(&rule, &path, Some(EXAMPLE)).unwrap();
    fs::write(&alias, "concurrent edit").unwrap();
    assert!(matches!(
        save(&rule, &path, Some(EXAMPLE)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(read(&path).unwrap(), "concurrent edit");
    assert!(
        rule.matches_status(
            &json!({"id":"demo","graphId":"other","hash":CONTENT,"layoutHash":LAYOUT})
        )
        .is_err()
    );
}

#[tokio::test]
async fn direct_read_and_round_trip_request_only_the_expected_data() {
    let check = Fake::default();
    command(&["check"]).execute(&check).await.unwrap();
    command(&["call", "mijia_status", r#"{"verify":false}"#])
        .execute(&check)
        .await
        .unwrap();
    assert_eq!(
        *check.sent.lock().unwrap(),
        [
            (
                "mijia_call_api".to_owned(),
                json!({"method":"getDevList","params":{}})
            ),
            (
                "mijia_get_graphs".to_owned(),
                json!({"response_format":"json"})
            ),
            (
                "mijia_get_graph".to_owned(),
                json!({"id":"demo","detail":"full"})
            ),
            ("mijia_status".to_owned(), json!({"verify":false})),
        ]
    );
}

#[tokio::test]
async fn stale_revisions_stop_preview_and_push_without_refreshing_or_retrying() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    let local = format!("{EXAMPLE}b delay 2s\n");
    fs::write(&path, &local).unwrap();
    for key in ["hash", "layoutHash"] {
        let peer = Fake::default();
        peer.remote.lock().unwrap().saved[key] = json!("1111111111111111");
        let rule = Rule::parse(&local).unwrap();
        assert!(
            !rule
                .matches_status(&peer.remote.lock().unwrap().saved)
                .unwrap()
        );
        for preview in [true, false] {
            let result = Command::Push(vec![path.clone()], preview)
                .execute(&peer)
                .await;
            assert!(matches!(result, Err(Error::Conflict(_))));
            assert_eq!(peer.remote.lock().unwrap().writes, 0);
            assert_eq!(read(&path).unwrap(), local);
        }
        let sent = peer.sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        for (name, args) in sent.iter() {
            assert_eq!(name, "mijia_get_graph");
            assert_eq!(args["detail"], "summary");
        }
    }
}

#[tokio::test]
async fn legacy_rules_with_omitted_metadata_can_still_be_pushed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    let peer = Fake::default();
    let saved = peer.remote.lock().unwrap().saved.clone();
    let source = EXAMPLE
        .replace("# name: Morning\n", "")
        .replace("# enable: true\n", "");
    let rule = Rule::parse(&source).unwrap();
    assert_eq!(rule.name, None);
    assert_eq!(
        rule.status(&saved).unwrap(),
        Rule::parse(EXAMPLE).unwrap().status(&saved).unwrap()
    );
    fs::write(&path, format!("{source}b delay 1s\n")).unwrap();
    Command::Push(vec![path.clone()], false)
        .execute(&peer)
        .await
        .unwrap();
    let pushed = read(&path).unwrap();
    assert!(!pushed.contains("# name: demo"));
    assert!(pushed.ends_with("b delay 1s\n"));
    assert_eq!(peer.remote.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn status_sees_body_edits_and_push_refuses_changed_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    let peer = Fake::default();
    let saved = peer.remote.lock().unwrap().saved.clone();
    let clean = Rule::parse(EXAMPLE).unwrap().status(&saved).unwrap();
    assert_ne!(
        Rule::parse(&format!("{EXAMPLE}b delay 2s\n"))
            .unwrap()
            .status(&saved)
            .unwrap(),
        clean
    );
    for changed in [
        EXAMPLE.replace("Morning", "Evening"),
        EXAMPLE.replace("true", "false"),
    ] {
        fs::write(&path, &changed).unwrap();
        assert_ne!(
            Rule::parse(&changed).unwrap().status(&saved).unwrap(),
            clean
        );
        assert!(matches!(
            Command::Push(vec![path.clone()], false)
                .execute(&peer)
                .await,
            Err(Error::Conflict(_))
        ));
        assert_eq!(read(&path).unwrap(), changed);
    }
    assert_eq!(peer.remote.lock().unwrap().writes, 0);
}

#[tokio::test]
async fn bad_receipts_keep_the_local_file_and_stop_the_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    let local = format!("{EXAMPLE}b delay 2s\n");
    fs::write(&path, &local).unwrap();
    for (field, value) in [
        ("truncated", json!(true)),
        ("graphId", json!("other")),
        ("id", json!("other")),
        ("hash", json!("invalid")),
        ("layoutHash", Value::Null),
        ("text", json!("# no nodes")),
        ("text", Value::Null),
    ] {
        let mut reply = json!({"graphId":"demo","message":"saved","hash":CONTENT,
            "layoutHash":LAYOUT,"text":"a onLoad"});
        if value.is_null() {
            reply.as_object_mut().unwrap().shift_remove(field);
        } else {
            reply[field] = value;
        }
        let peer = Fake {
            reply: Some(reply),
            ..Default::default()
        };
        let result = Command::Push(vec![path.clone(), path.clone()], false)
            .execute(&peer)
            .await;
        assert!(matches!(result, Err(Error::Partial(_))), "{field}");
        assert_eq!(peer.sent.lock().unwrap().len(), 2);
        assert_eq!(read(&path).unwrap(), local);
    }
}

#[tokio::test]
async fn malformed_layout_receipts_cannot_report_success_for_status_or_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    fs::write(&path, EXAMPLE).unwrap();
    for command in [
        Command::Status(tmp.path().to_owned()),
        Command::Push(vec![path.clone()], true),
    ] {
        for layout in [None, Some("invalid")] {
            let mut reply = match &command {
                Command::Status(_) => json!({"id":"demo","hash":CONTENT}),
                _ => json!({"graphId":"demo","hash":CONTENT,"message":"preview"}),
            };
            if let Some(value) = layout {
                reply["layoutHash"] = json!(value);
            }
            let peer = Fake {
                reply: Some(reply),
                ..Default::default()
            };
            assert!(command.execute(&peer).await.is_err());
            assert_eq!(
                peer.sent.lock().unwrap().len(),
                if matches!(command, Command::Status(_)) {
                    1
                } else {
                    2
                }
            );
            assert_eq!(read(&path).unwrap(), EXAMPLE);
        }
    }
}

#[tokio::test]
async fn concurrent_edit_during_a_confirmed_push_survives() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.rule");
    fs::write(&path, format!("{EXAMPLE}b delay 1s\n")).unwrap();
    let peer = Fake {
        concurrent_edit: Some(path.clone()),
        ..Default::default()
    };
    let result = Command::Push(vec![path.clone()], false)
        .execute(&peer)
        .await;
    assert!(matches!(result, Err(Error::Partial(_))));
    assert_eq!(peer.remote.lock().unwrap().writes, 1);
    assert_eq!(peer.sent.lock().unwrap().len(), 2);
    assert_eq!(read(&path).unwrap(), format!("{EXAMPLE}b delay 5s\n"));
}

#[tokio::test]
async fn pull_keeps_mismatched_and_concurrently_edited_files() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("demo.rule");
    let peer = Fake::default();
    let conflict = EXAMPLE.replace("# id: demo", "# id: other");
    fs::write(&file, &conflict).unwrap();
    let pull = Command::Pull(temp.path().to_owned(), vec!["demo".into()]);
    assert!(pull.execute(&peer).await.is_err());
    assert_eq!(read(&file).unwrap(), conflict);
    assert!(peer.sent.lock().unwrap().is_empty());
    let proposed = Rule::parse(EXAMPLE).unwrap();
    assert!(save(&proposed, &file, Some(EXAMPLE)).is_err());
    assert_eq!(read(&file).unwrap(), conflict);
}

#[tokio::test]
async fn pull_refreshes_matching_headers_but_preserves_unsent_edits() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("demo.rule");
    let peer = Fake::default();
    let pull = Command::Pull(temp.path().to_owned(), vec!["demo".into()]);
    let edited = EXAMPLE.replace("a onLoad", "a onLoad\nb delay 1s");
    fs::write(&file, &edited).unwrap();
    assert!(matches!(pull.execute(&peer).await, Err(Error::Conflict(_))));
    assert_eq!(read(&file).unwrap(), edited);

    let outdated = EXAMPLE
        .replace("eff114b7f6403aad", "0000000000000000")
        .replace("# layout: 9631aae30524fd11\n", "")
        .replace('\n', "\r\n");
    fs::write(&file, outdated).unwrap();
    pull.execute(&peer).await.unwrap();
    assert_eq!(read(&file).unwrap(), EXAMPLE);
    let sent = peer.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(name, _)| name == "mijia_get_graph"));
}

#[tokio::test]
async fn call_keeps_session_changes_out_of_command_arguments_and_requests() {
    let peer = Fake::default();
    for name in ["mijia_auth", "mijia_disconnect"] {
        let result = Command::parse(&["call".into(), name.into(), "{}".into()]);
        assert!(matches!(result, Err(message) if message.contains(name)));
        assert!(
            Command::Call(name.into(), json!({}))
                .execute(&peer)
                .await
                .is_err()
        );
    }
    assert!(peer.sent.lock().unwrap().is_empty());
    assert!(Command::parse(&["call".into(), "mijia_status".into()]).is_ok());
}
