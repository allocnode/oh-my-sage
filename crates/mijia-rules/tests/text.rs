use mijia_rules::{
    nodes::lookup,
    notes,
    revision::Revisions,
    text::{Context, combined, parse, render},
};
use serde_json::{Value, json};

fn data() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/rules/cards.json")).unwrap()
}
fn context() -> Context {
    let mut ctx = Context::empty("Rdemo".parse().unwrap());
    let fixture = data();
    ctx.devices = fixture["devices"].as_object().unwrap().clone();
    ctx.devices.get_mut("lamp1").unwrap()["properties"] = fixture["properties"].clone();
    ctx.devices.insert("speaker".into(),json!({"name":"Test speaker","properties":[{"siid":2,"piid":1,"dtype":"uint8","desc":"Volume"}],
        "actions":[{"siid":7,"aiid":3,"type":"action","desc":"Play Text"}]}));
    ctx
}

#[test]
fn lossless_card_corpus_and_legacy_notes() {
    let ctx = context();
    let fixture = data();
    let mut nodes = fixture["nodes"].as_array().unwrap().clone();
    nodes.extend_from_slice(fixture["extra"].as_array().unwrap());
    let text = render(&nodes, &ctx).unwrap();
    assert!(text.contains("# id: ignored"));
    assert!(text.contains("future raw "));
    assert!(text.contains("wait delay 1h"));
    let roundtrip = parse(&text, &ctx, &[]).unwrap();
    assert_eq!(
        Revisions::of(&nodes).unwrap().hash,
        Revisions::of(&roundtrip.nodes).unwrap().hash
    );
    for (original, decoded) in nodes.iter().zip(&roundtrip.nodes) {
        assert!(
            original["outputs"]
                .as_object()
                .unwrap()
                .keys()
                .eq(decoded["outputs"].as_object().unwrap().keys())
        );
        assert_eq!(original["outputs"], decoded["outputs"]);
    }
}

#[test]
fn filters_and_line_diagnostics() {
    let ctx = context();
    for case in data()["dates"].as_array().unwrap() {
        let line = case["line"].as_str().unwrap();
        let parsed = parse(line, &ctx, &[]).unwrap();
        assert_eq!(parsed.nodes[0]["props"]["filter"], case["filter"]);
        assert_eq!(render(&parsed.nodes, &ctx).unwrap(), line);
    }
    for line in [
        "a at 24:00:00",
        "a at 07:00:00 days=1,7",
        "a last 0s",
        "a sunset -1.5 @12,14",
        "a sunrise +1 @91,0",
        "a vget $x include [1]",
        "a vchange $x between 1",
        "a onLoad -> w | output: w",
        "a delay 3s -> ghost",
        "<<< note extra\n>>>",
    ] {
        let error = parse(&format!("w delay 1s\n{line}"), &ctx, &[]).unwrap_err();
        assert_eq!(error.line, 2, "{line}");
    }
}

#[test]
fn links_between_replacements_and_additions_resolve_with_untouched_sources() {
    let ctx = context();
    let original = parse("s onLoad -> j.input2\nj signalOr\nstart onLoad", &ctx, &[]).unwrap();
    let result = combined(
        "gap delay 1s -> j.input1",
        "start onLoad -> gap\nj signalOr -> gap",
        &ctx,
        &original.nodes,
    )
    .unwrap();
    assert!(combined("start onLoad", "", &ctx, &original.nodes).is_err());
    assert!(combined("", "missing onLoad", &ctx, &original.nodes).is_err());
    assert!(combined("gap2 delay 1s\r", "start onLoad", &ctx, &original.nodes).is_ok());
    assert_eq!(
        result.nodes[2]["inputs"],
        json!({"input0":null,"input1":null,"input2":null})
    );
    assert_eq!(result.nodes[1]["outputs"]["output"], json!(["gap.input"]));
    assert_eq!(result.nodes[0]["outputs"]["output"], json!(["j.input1"]));
}

#[test]
fn indexed_exports_keep_numbered_inputs_and_ignore_replaced_wires() {
    let ctx = context();
    let text = "s onLoad -> gate.input5\ngate signalOr -> gate.input2";
    let initial = parse(text, &ctx, &[]).unwrap();
    assert_eq!(render(&initial.nodes, &ctx).unwrap(), text);
    let focused =
        mijia_rules::text::matching_blocks(&initial.nodes, &ctx, |n| n["id"] == "gate").unwrap();
    assert_eq!(focused, ["gate signalOr -> gate.input2"]);
    let next = combined(
        "",
        "s onLoad\ngate signalOr -> gate.input2",
        &ctx,
        &initial.nodes,
    )
    .unwrap();
    assert_eq!(
        next.nodes[1]["inputs"],
        json!({"input0":null,"input1":null,"input2":null})
    );
    assert_eq!(
        render(&next.nodes, &ctx).unwrap(),
        "s onLoad\ngate signalOr -> gate.input2"
    );
}

#[test]
fn macros_literals_and_names() {
    let mut ctx = context();
    let result=parse("var $R.s string \"hi\"\nvar onLoad\n@pulse a $x hold=3min\n@tts b \"Test speaker\" volume=50 text=$R.s\nq getvar Lamp 2/1 $R.y\ns sset $R.s = \"a -> b\"",&ctx,&[]).unwrap();
    assert_eq!(result.nodes[0]["id"], "var");
    assert_eq!(result.nodes[2]["props"]["timeout"], 10);
    assert_eq!(result.nodes[4]["props"]["timeout"], 180000);
    assert_eq!(result.nodes[9]["props"]["ins"][0]["scope"], "Rdemo");
    assert_eq!(result.variables[1]["id"], "bVol");
    assert_eq!(result.nodes[12]["props"]["dtype"], "boolean");
    assert_eq!(result.nodes[13]["props"]["elements"][0]["value"], "a -> b");
    ctx.devices.insert("other".into(), json!({"name":"Lamp"}));
    assert!(parse("a in Lamp 2/1 = true", &ctx, &[]).is_err());
    assert!(parse("a in lamp1 2/1 = true", &ctx, &[]).is_ok());
}

#[test]
fn notes_never_lose_an_unrepresentable_attribute() {
    let note = "**Title**\n- literal\n\n**变更**\n1. old";
    assert_eq!(
        notes::markdown(&notes::from_markdown(note).unwrap()).as_deref(),
        Some(note)
    );
    assert!(notes::markdown(&json!([{"insert":"x","attributes":{"italic":true}}])).is_none());
    let edited = notes::apply(
        note,
        &[
            json!({"section":"Title","append":"more"}),
            json!({"replace":"literal","with":"$1"}),
            json!({"changelog":"new"}),
        ],
    )
    .unwrap();
    assert_eq!(edited, "**Title**\n- $1\n- more\n\n**变更**\n- new\n1. old");
}

#[test]
fn reference_exports_decode_from_the_same_baseline() {
    let ctx = context();
    let one = |line: &str| parse(line, &ctx, &[]).unwrap().nodes.remove(0);
    let note = json!({"id":"note1","type":"nop","cfg":{"name":"nop","version":0,"background":"#80CAFF","contents":[{"insert":"ab"},{"insert":"c\n"}]},"props":{},"inputs":{},"outputs":{"output":[]}});
    assert_eq!(
        one(
            r##"note1 nop +{"cfg":{"version":0,"background":"#80CAFF","contents":[{"insert":"ab"},{"insert":"c\n"}]}}"##
        ),
        note
    );
    assert!(parse("<<< note1 +{\"cfg\":{\"contents\":[]}}\n>>>", &ctx, &[]).is_err());
    assert_eq!(
        one(r#"x futureCard +{"cfg":{"version":3},"props":{"a":1},"ports":["side"]}"#),
        json!({"id":"x","type":"futureCard","cfg":{"name":"futureCard","version":3},"props":{"a":1},"inputs":{},"outputs":{"side":[]}})
    );
    assert!(parse("x future-card", &ctx, &[]).is_err());
    let sensor = one("a in lamp1 2/1 ~ 1 5 preload");
    assert_eq!(sensor["props"]["operator"], "~");
    assert_eq!(sensor["props"]["v2"], 5);
    assert_eq!(sensor["props"]["preload"], true);
    assert!(
        one("a get lamp1 2/1 between 1")["props"]
            .get("v2")
            .is_none()
    );
    assert_eq!(one("a vchange $x = 1 5 preload")["props"]["v2"], 5);
    assert!(parse("a vget $x ~ 1", &ctx, &[]).is_err());
    assert!(parse("a get lamp1 2/1 = true preload", &ctx, &[]).is_err());
}

#[test]
fn branch_preload_and_second_values_stay_shorthand() {
    let ctx = context();
    let nodes = [
        json!({"id":"q","type":"deviceGet","cfg":{"name":"deviceGet","version":1,"urn":"urn:test:lamp"},"props":{"did":"lamp1","siid":2,"piid":1,"operator":"=","v1":true,"v2":false,"dtype":"boolean","preload":true},"inputs":{"input":null},"outputs":{"output":[],"output2":[]}}),
    ];
    assert_eq!(
        render(&nodes, &ctx).unwrap(),
        r#"q get lamp1 2/1 = true false +{"props":{"preload":true}}"#
    );
}

#[test]
fn legacy_node_ids_render_as_raw_lines() {
    let ctx = context();
    let card = |id: &str, kind: &str| lookup(kind).unwrap().template(id);
    let mut nodes = vec![
        card("s", "onLoad"),
        card("node-1", "delay"),
        card("a b", "delay"),
        card("节点", "onLoad"),
    ];
    nodes[0]["outputs"]["output"] = json!(["node-1.input", "a b.input"]);
    let text = render(&nodes, &ctx).unwrap();
    assert!(text.starts_with("s onLoad -> node-1, a b\nnode-1 raw {"));
    assert!(text.contains("\n\"a b\" raw {") && text.contains("\n\"节点\" raw {"));
    assert_eq!(
        Revisions::of(&nodes).unwrap().hash,
        Revisions::of(&parse(&text, &ctx, &[]).unwrap().nodes)
            .unwrap()
            .hash
    );
    let dotted = parse("n.1 raw {\"type\":\"onLoad\"}", &ctx, &[]).unwrap();
    assert_eq!(dotted.nodes[0]["id"], "n.1");
    assert!(parse("a-b onLoad", &ctx, &[]).is_err());
}

#[test]
fn shorthand_edits_use_only_previously_saved_legacy_ids() {
    use mijia_rules::text::replacement;
    let ctx = context();
    let before = [
        lookup("onLoad").unwrap().template("src"),
        lookup("delay").unwrap().template("a.b"),
        lookup("nop").unwrap().template("旧 备注"),
    ];
    let text = "src onLoad -> a.b.input\n\"a.b\" delay 3s\n<<< \"旧 备注\"\n新版\n>>>";
    let edited = replacement(text, &ctx, &before).unwrap();
    assert_eq!(edited.nodes[0]["outputs"]["output"], json!(["a.b.input"]));
    assert_eq!(edited.nodes[1]["id"], "a.b");
    assert_eq!(edited.nodes[2]["id"], "旧 备注");
    assert!(replacement(text, &ctx, &[]).is_err());
    assert!(replacement("src onLoad -> a.b.input", &ctx, &before).is_err());
    assert!(combined("x.y raw {\"type\":\"onLoad\"}", "", &ctx, &before).is_err());
    let patch = combined("", "src onLoad -> a.b.input", &ctx, &before).unwrap();
    assert_eq!(patch.nodes[0], edited.nodes[0]);
}

#[test]
fn ambiguous_links_only_round_trip_as_raw_data() {
    let ctx = context();
    let mut nodes = [
        lookup("onLoad").unwrap().template("src"),
        lookup("delay").unwrap().template("x"),
        lookup("delay").unwrap().template("x.input"),
    ];
    nodes[0]["outputs"]["output"] = json!(["x.input"]);
    for line in ["src onLoad -> x", "src onLoad -> x.input"] {
        assert!(
            combined("", line, &ctx, &nodes)
                .unwrap_err()
                .message
                .contains("ambiguous")
        );
    }
    let text = render(&nodes, &ctx).unwrap();
    assert!(text.starts_with("src raw "));
    assert_eq!(parse(&text, &ctx, &[]).unwrap().nodes, nodes);
}

#[test]
fn separators_in_an_old_target_never_export_as_two_different_targets() {
    let ctx = context();
    for id in ["a, b", "a|b", "a:b", "a  b"] {
        let mut nodes = [
            lookup("onLoad").unwrap().template("src"),
            lookup("delay").unwrap().template(id),
            lookup("delay").unwrap().template("a"),
            lookup("delay").unwrap().template("b"),
            lookup("delay").unwrap().template("a b"),
        ];
        nodes[0]["outputs"]["output"] = json!([format!("{id}.input")]);
        let text = render(&nodes, &ctx).unwrap();
        assert!(text.starts_with("src raw "), "{id}");
        let reparsed = mijia_rules::text::replacement(&text, &ctx, &nodes).unwrap();
        assert_eq!(reparsed.nodes, nodes);
    }
}

#[test]
fn malformed_variable_markers_are_literal_text() {
    let ctx = context();
    let elements = |text: &str| {
        parse(&format!("s sset $R.s = {}", json!(text)), &ctx, &[])
            .unwrap()
            .nodes[0]["props"]["elements"]
            .clone()
    };
    assert_eq!(
        elements("{{$a-b}} x{{$"),
        json!([{"type":"const","value":"{{$a-b}} x{{$"}])
    );
    assert_eq!(
        elements("{{${{$a}}"),
        json!([{"type":"const","value":"{{$"},{"type":"var","id":"a","scope":"global"}])
    );
    assert!(parse(r#"s sset $R.s = "{{$a.b.c}}""#, &ctx, &[]).is_err());
    let nodes = parse(r#"s sset $R.s = "{{$a-b}}""#, &ctx, &[])
        .unwrap()
        .nodes;
    assert!(render(&nodes, &ctx).unwrap().starts_with("s sset "));
}

#[test]
fn numeric_literals_compare_by_value() {
    let mut ctx = context();
    ctx.devices.insert(
        "f".into(),
        serde_json::from_str(r#"{"properties":[{"siid":2.0,"piid":1.0,"dtype":"float"}]}"#)
            .unwrap(),
    );
    let parsed = parse("g get f 2/1 > 1", &ctx, &[]).unwrap();
    assert_eq!(parsed.nodes[0]["props"]["dtype"], "float");
    assert!(
        parse(
            r#"a sunset -30 @1,2 +{"props":{"offset":-30.0}}"#,
            &ctx,
            &[]
        )
        .is_ok()
    );
    assert!(
        parse(
            r#"a sunset -30 @1,2 +{"props":{"offset":-30.5}}"#,
            &ctx,
            &[]
        )
        .is_err()
    );
}
