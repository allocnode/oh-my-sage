use mijia_rules::{
    diff::{Changes, carry, patch},
    layout::{Mode, Options, arrange, positions, report},
    nodes::lookup,
    notes,
};
use serde_json::{Value, json};

fn node(id: &str, kind: &str) -> Value {
    lookup(kind).unwrap().template(id)
}
fn pos(x: i32, y: i32) -> Value {
    json!({"x":x,"y":y,"width":528,"height":164})
}

#[test]
fn fixed_positions_isolated_regions_and_pinned_full_layout() {
    let mut a = node("a", "onLoad");
    a["cfg"]["pos"] = pos(5000, 5000);
    a["outputs"]["output"] = json!(["b.input"]);
    let mut b = node("b", "delay");
    b["cfg"]["pos"] = pos(100, 100);
    b["cfg"]["pos"]["width"] = json!(160);
    let c = node("c", "onLoad");
    let initial = [a, b, c, node("note", "nop")];
    assert_eq!(report(&initial).missing_positions, ["c", "note"]);
    let incremental = arrange(&initial, &Options::default()).unwrap();
    assert_eq!(incremental.nodes[..2], initial[..2]);
    assert_eq!(incremental.report.regions.len(), 2);
    assert!(incremental.nodes[2]["cfg"]["pos"]["y"].as_i64().unwrap() > 5164);
    assert!(incremental.nodes[3]["cfg"]["pos"]["y"].as_i64().unwrap() < 0);
    let full = arrange(
        &initial,
        &Options {
            mode: Mode::Full,
            pinned: vec!["a".into()],
        },
    )
    .unwrap();
    assert_eq!(full.nodes[0], initial[0]);
    assert_eq!(full.nodes[1]["cfg"]["pos"]["width"], 160);
    assert!(full.nodes[1]["cfg"]["pos"]["x"].as_i64().unwrap() > 5000);
    assert!(full.report.overlaps.is_empty());
}

#[test]
fn branch_loop_and_advisory_routes() {
    let mut list = vec![
        node("load", "onLoad"),
        node("cond", "condition"),
        node("on", "deviceOutput"),
        node("off", "deviceOutput"),
        node("wait", "delay"),
        node("other", "onLoad"),
    ];
    list[0]["outputs"]["output"] = json!(["cond.trigger"]);
    list[1]["outputs"] = json!({"met":["on.trigger"],"unmet":["off.trigger"]});
    list[2]["outputs"]["output"] = json!(["wait.input"]);
    list[4]["outputs"]["output"] = json!(["cond.trigger"]);
    list[5]["outputs"]["output"] = json!(["on.trigger"]);
    let layout = arrange(&list, &Options::default()).unwrap();
    assert!(layout.report.overlaps.is_empty());
    assert!(layout.report.possible_overlaps.is_empty());
    assert_eq!(layout.report.back_edges, 1);
    assert_eq!(
        layout.nodes[2]["cfg"]["pos"]["x"],
        layout.nodes[3]["cfg"]["pos"]["x"]
    );
    assert_eq!(layout.report.model["verifiedInNativeUi"], false);
}

#[test]
fn overlaps_and_reordering_are_independent() {
    let mut nodes = vec![node("a", "onLoad"), node("b", "delay"), node("c", "delay")];
    nodes[0]["outputs"]["output"] = json!(["c.input"]);
    positions(
        &mut nodes,
        &json!({"a":pos(0,0),"b":pos(800,0),"c":pos(1500,0)}),
    )
    .unwrap();
    let report_before = report(&nodes);
    assert_eq!(report_before.edges_through_cards[0]["cards"], json!(["b"]));
    let mut changed = nodes.clone();
    changed.reverse();
    let diff = Changes::between(&nodes, &changed).unwrap();
    assert!(diff.reordered && diff.any() && diff.moved.is_empty());
    positions(&mut changed, &json!({"b":pos(1,0)})).unwrap();
    let diff = Changes::between(&nodes, &changed).unwrap();
    assert_eq!(diff.moved, ["b"]);
    assert!(diff.conflicts(&report(&changed).overlaps, &[]));
    assert!(!Changes::default().conflicts(&report(&changed).overlaps, &[]));
}

#[test]
fn note_resizing_retains_manual_position() {
    let mut previous = node("memo", "nop");
    previous["cfg"]["pos"] = pos(5, -300);
    let mut after = [node("memo", "nop")];
    let text = "a\nb\nc\nd\ne\nf";
    after[0]["cfg"]["contents"] = notes::from_markdown(text).unwrap();
    carry(&[previous], &mut after).unwrap();
    assert_eq!(after[0]["cfg"]["pos"]["x"], 5);
    assert_eq!(after[0]["cfg"]["pos"]["height"], notes::height(text));
}

#[test]
fn mixed_patches_keep_original_indices_after_removals_and_reject_duplicate_edits() {
    let mut original = vec![node("a", "onLoad"), node("b", "delay"), node("c", "delay")];
    original[0]["outputs"]["output"] = json!(["b.input", "c.input"]);
    let mut replacement = original[2].clone();
    replacement["props"]["timeout"] = json!(10);
    let merge = json!({"id":"a","cfg":{"name":"Start"}});
    let updated = patch(
        &original,
        vec![replacement.clone(), node("d", "delay")],
        std::slice::from_ref(&merge),
        &["b".into()],
    )
    .unwrap();
    assert_eq!(updated[0]["outputs"]["output"], json!(["c.input"]));
    assert_eq!(updated[0]["cfg"]["name"], "Start");
    assert_eq!(updated[1], replacement);
    assert_eq!(updated[2]["id"], "d");
    assert!(patch(&original, vec![replacement], &[], &["c".into()]).is_err());
    assert!(patch(&original, vec![original[0].clone()], &[merge], &[]).is_err());
    assert!(patch(&original, vec![], &[], &["ghost".into()]).is_err());
    assert!(patch(&original, vec![], &[], &["a".into(), "a".into()]).is_err());
}

#[test]
fn legacy_id_removal_matches_the_whole_target_and_rejects_ambiguity() {
    use mijia_rules::validation::{structure, structure_for_edit};
    let mut list = vec![
        node("src", "onLoad"),
        node("x", "delay"),
        node("x.y", "delay"),
        node("x.y.z", "delay"),
    ];
    list[0]["outputs"]["output"] = json!(["x.input", "x.y.input", "x.y.z.input"]);
    assert!(
        structure(&list)
            .iter()
            .any(|issue| issue.kind == "invalid_id")
    );
    assert!(structure_for_edit(&list, &list).is_empty());
    assert!(patch(&list, vec![node("x.new", "delay")], &[], &[]).is_err());
    assert!(
        mijia_rules::diff::note(&mut list, Some("new.note"), &[json!({"set":"text"})]).is_err()
    );
    let result = patch(&list, vec![], &[], &["x.y".into()]).unwrap();
    assert_eq!(
        result[0]["outputs"]["output"],
        json!(["x.input", "x.y.z.input"])
    );
    assert!(structure_for_edit(&list, &result).is_empty());
    list[1]["inputs"]["y.z.input"] = Value::Null;
    assert!(
        structure_for_edit(&list, &list)
            .iter()
            .any(|issue| issue.kind == "ambiguous_target")
    );
    assert!(patch(&list, vec![], &[], &["x.y.z".into()]).is_err());
    list[1]["inputs"] = json!({"input":null});
    list.push(node("x.input", "delay"));
    for remove in ["x", "x.input"] {
        assert!(patch(&list, vec![], &[], &[remove.into()]).is_err());
    }
    assert!(
        structure_for_edit(&list, &list[..4])
            .iter()
            .any(|issue| issue.kind == "ambiguous_target")
    );
    let mut bare = vec![node("src", "onLoad"), node("a.b", "delay")];
    bare[0]["outputs"]["output"] = json!(["a.b"]);
    assert_eq!(
        patch(&bare, vec![], &[], &["a.b".into()]).unwrap()[0]["outputs"]["output"],
        json!([])
    );
}

#[test]
fn dotted_and_bare_targets_split_at_the_last_dot() {
    let mut list = vec![
        node("a", "onLoad"),
        node("x.y", "delay"),
        node("b", "delay"),
        node("c", "delay"),
    ];
    list[0]["outputs"]["output"] = json!(["x.y.input", "b", "c.input"]);
    positions(
        &mut list,
        &json!({"a":pos(0,0),"x.y":pos(800,0),"b":pos(0,800),"c":pos(0,1600)}),
    )
    .unwrap();
    assert_eq!(report(&list).regions.len(), 1);
    let next = patch(&list, vec![], &[], &["x.y".into(), "b".into()]).unwrap();
    assert_eq!(next[0]["outputs"]["output"], json!(["c.input"]));
}
