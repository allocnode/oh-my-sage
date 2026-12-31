use mijia_rules::{
    model::Graph,
    text::{Context, parse},
};
use mijia_service::{
    ports::ReadMethod,
    query::{logs, shape},
};
use serde_json::{Value, json};

#[test]
fn split_detail_focus_and_full_revisions() {
    let source: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/hub/scenarios.json")).unwrap();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let mut raw = source["graphs"]["demo"].clone();
    let graph = Graph::try_from(raw.clone()).unwrap();
    let summary = shape(&graph, &json!({}), &ctx).unwrap();
    assert_eq!(summary["hash"], "eff114b7f6403aad");
    assert_eq!(summary["layoutHash"], "9631aae30524fd11");
    assert_eq!(
        shape(&graph, &json!({"detail":"full"}), &ctx).unwrap()["graph"],
        raw
    );
    assert_eq!(
        shape(&graph, &json!({"ifNoneMatch":summary["hash"]}), &ctx).unwrap(),
        json!({"id":"demo","unchanged":true,"hash":summary["hash"]})
    );
    assert_eq!(
        shape(
            &graph,
            &json!({"ifNoneMatch":summary["hash"],"detail":"summary"}),
            &ctx
        )
        .unwrap(),
        json!({"id":"demo","unchanged":true,"hash":summary["hash"],"name":summary["name"],"enable":summary["enable"],"layoutHash":summary["layoutHash"],"nodeCount":summary["nodeCount"]})
    );
    let nodes = parse(
        "a onLoad -> b\nb delay 1s -> c\nc delay 2s\n<<< memo\n# id: ignored\n>>>",
        &ctx,
        &[],
    )
    .unwrap()
    .nodes;
    raw["nodes"] = json!(nodes);
    let graph = Graph::try_from(raw).unwrap();
    let focused = shape(&graph, &json!({"focus":["b","missing"]}), &ctx).unwrap();
    assert_eq!(focused["nodeCount"], 4);
    assert_eq!(focused["missingIds"], json!(["missing"]));
    assert_eq!(
        focused["text"],
        "a onLoad -> b\nb delay 1s -> c\nc delay 2s"
    );
    assert_eq!(
        focused["hash"],
        shape(&graph, &json!({}), &ctx).unwrap()["hash"]
    );
}

#[test]
fn focus_and_link_logs_resolve_legacy_dotted_ids_without_prefix_matches() {
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let mut nodes = parse(
        "source onLoad -> dest\ndest delay 1s\nother delay 2s",
        &ctx,
        &[],
    )
    .unwrap()
    .nodes;
    nodes[0]["outputs"]["output"] = json!(["dest.old.input"]);
    nodes[2]["id"] = json!("dest.old");
    let graph = Graph::try_from(json!({"id":"demo","cfg":{"id":"demo","userData":{"name":"Demo"},"enable":false},"nodes":nodes})).unwrap();
    let focused = shape(&graph, &json!({"focus":["source"]}), &ctx).unwrap();
    let parsed = parse(focused["text"].as_str().unwrap(), &ctx, &[]).unwrap();
    assert_eq!(parsed.nodes.len(), 2);
    assert_eq!(parsed.nodes[1]["id"], "dest.old");
    let now = 1767268800000;
    let log = format!("3|{now}|l|g|source.output|dest.old.input|null");
    assert_eq!(
        logs(&log, &json!({"nodes":["dest.old"]}), now).unwrap()["total"],
        1
    );
    assert_eq!(
        logs(&log, &json!({"nodes":["dest"]}), now).unwrap()["total"],
        0
    );
}

#[test]
fn log_counts_include_the_entire_window_and_use_utc_plus_eight() {
    let now = 1767268800000;
    let log = format!(
        "3|{}|l|g1|a.output|b.input|null\r\n3|{now}|i|g1|b|1\r\n3|{now}|i|g1|c|a|b\r\n3|{now}|i|g1|c|success\r\n3|{now}|i|g2|c|1",
        now - 30 * 60000
    );
    let all = logs(&log, &json!({"graph":"g1"}), now).unwrap();
    assert_eq!(all["total"], 4);
    let lines: Vec<_> = all["lines"].as_str().unwrap().lines().collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0], "2026-01-01 19:30:00.000 a.output -> b.input");
    assert_eq!(lines[2], "2026-01-01 20:00:00.000 c = a|b");
    let last = logs(&log, &json!({"limit":1,"nodes":["b"]}), now).unwrap();
    assert_eq!(
        last,
        json!({"total":2,"lines":"2026-01-01 20:00:00.000 g1 b = 1"})
    );
    assert_eq!(
        logs(&log, &json!({"summary":true,"limit":1,"graph":"g1"}), now).unwrap(),
        json!({"total":2,"counts":{"g1/b":1,"g1/c":1},"activity":{
            "g1/a":{"incoming":0,"outgoing":1,"values":0,"success":0,"failure":0},
            "g1/b":{"incoming":1,"outgoing":0,"values":1,"success":0,"failure":0},
            "g1/c":{"incoming":0,"outgoing":0,"values":1,"success":1,"failure":0}
        }})
    );
}

#[test]
fn log_limit_uses_timestamps_and_excludes_future_rows() {
    let records = "3|120|i|a|light|latest\n3|10|i|a|light|older\n3|140|i|a|light|future";
    let result = logs(records, &json!({"limit":1}), 130).unwrap();
    assert_eq!(result["total"], 2);
    assert!(
        result["lines"]
            .as_str()
            .unwrap()
            .ends_with("light = latest")
    );
}

#[test]
fn exact_log_markers_do_not_count_other_text_or_neighbouring_nodes() {
    let sample: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/geek-log.json")).unwrap();
    let lines: Vec<_> = sample["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        logs(
            &lines.join("\r\n"),
            &sample["query"],
            sample["now"].as_u64().unwrap()
        )
        .unwrap(),
        sample["expected"]
    );
}

#[test]
fn diagnostics_are_closed_over_twelve_read_methods() {
    let methods = [
        "getApiList",
        "getBackupConfig",
        "getBackupList",
        "getBackupProgress",
        "getDevList",
        "getGraph",
        "getGraphList",
        "getLog",
        "getVarConfig",
        "getVarList",
        "getVarScopeList",
        "getVarValue",
    ];
    for name in methods {
        // Adding a new diagnostic also requires reviewing this closed list.
        let method: ReadMethod = serde_json::from_value(json!(name)).unwrap();
        use ReadMethod::*;
        let expected = match method {
            GetApiList => "getApiList",
            GetBackupConfig => "getBackupConfig",
            GetBackupList => "getBackupList",
            GetBackupProgress => "getBackupProgress",
            GetDevList => "getDevList",
            GetGraph => "getGraph",
            GetGraphList => "getGraphList",
            GetLog => "getLog",
            GetVarConfig => "getVarConfig",
            GetVarList => "getVarList",
            GetVarScopeList => "getVarScopeList",
            GetVarValue => "getVarValue",
        };
        assert_eq!(expected, name);
        assert_eq!(json!(method), name);
    }
    for name in ["createVar", "deleteVar", "setGraph", "restore", "unknown"] {
        assert!(serde_json::from_value::<ReadMethod>(json!(name)).is_err());
    }
}
