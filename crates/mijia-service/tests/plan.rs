use mijia_rules::{
    layout::{Mode, Options},
    model::Graph,
    revision::{Base, RevisionError},
    text::Context,
    validation::Variables,
};
use mijia_service::{
    Error,
    plan::{self, Action, Edit, Intent, Patch, VariableEdit},
    ports::WriteMethod,
};
use serde_json::{Value, json};

fn sample() -> Graph {
    let data: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/hub/scenarios.json")).unwrap();
    data["graphs"]["demo"].clone().try_into().unwrap()
}

fn legacy_graph(target: &str) -> Graph {
    let mut raw = sample().into_raw();
    raw["nodes"][0]["outputs"]["output"] = json!([format!("{target}.input")]);
    let mut wait = mijia_rules::nodes::lookup("delay")
        .unwrap()
        .template(target);
    wait["props"]["timeout"] = json!(1000);
    wait["cfg"]["pos"] = json!({"x":1200,"y":5,"width":740,"height":180,"extra":true});
    wait["cfg"]["simplified"] = json!(true);
    raw["nodes"].as_array_mut().unwrap().push(wait);
    Graph::try_from(raw).unwrap()
}

fn edit(graph: &Graph, edit: Edit) -> Intent {
    Intent::Existing {
        id: graph.id().parse().unwrap(),
        base: Base {
            base_hash: graph.revisions().unwrap().hash,
            base_layout_hash: None,
        },
        edit,
    }
}

#[test]
fn previews_are_pure_and_keep_the_validated_candidate() {
    let previous = sample();
    let intent = edit(
        &previous,
        Edit::Patch(Box::new(Patch {
            add: "d delay 1s".into(),
            replace: "a onLoad -> d".into(),
            ..Default::default()
        })),
    );
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let make = || {
        plan::validate(
            plan::candidate(&intent, Some(previous.clone()), &ctx, 1).unwrap(),
            &ctx,
            Variables::new(),
        )
        .unwrap()
    };
    let preview = make();
    let commit = make();
    assert_eq!(preview.action(), Action::Save);
    assert_eq!(
        preview.preview()["hash"],
        commit.graph().unwrap().revisions().unwrap().hash.as_str()
    );
    assert_eq!(
        preview.graph().unwrap().raw(),
        commit.graph().unwrap().raw()
    );
    assert_eq!(preview.preview()["added"], json!(["d"]));
    assert_eq!(previous.nodes().len(), 1);
    assert_eq!(
        commit.graph().unwrap().nodes()[0]["cfg"]["pos"],
        previous.nodes()[0]["cfg"]["pos"]
    );
}

#[test]
fn editor_keeps_explicit_positions_tags_and_viewport() {
    let original = sample();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let mut nodes = original.nodes().to_vec();
    nodes[0]["cfg"]["pos"] = json!({"x":-42.5,"y":66,"width":156,"height":72});
    let transform = json!({"x":27,"y":100,"scale":0.61,"rotate":0});
    let mut cfg = original.raw()["cfg"].clone();
    cfg["userData"]["transform"] = transform.clone();
    cfg["userData"]["tags"] = json!(["Bathroom"]);
    let saved = original.revisions().unwrap();
    let intent = Intent::Canvas {
        id: "demo".parse().unwrap(),
        base: Some(Base {
            base_hash: saved.hash,
            base_layout_hash: Some(saved.layout_hash),
        }),
        cfg,
        nodes: Some(nodes.clone()),
        variables: vec![],
    };
    let candidate = plan::candidate(&intent, Some(original), &ctx, 2).unwrap();
    let plan = plan::validate(candidate, &ctx, Variables::new()).unwrap();
    let graph = plan.graph().unwrap();
    assert_eq!(graph.nodes(), nodes.as_slice());
    assert_eq!(graph.raw()["cfg"]["userData"]["transform"], transform);
    assert_eq!(graph.raw()["cfg"]["userData"]["tags"], json!(["Bathroom"]));
    assert_eq!(plan.preview()["placed"], json!([]));
    assert_eq!(plan.action(), Action::Save);
}

#[test]
fn editor_accepts_the_native_new_drawing_config_and_checks_identity() {
    let id = "1000000000002";
    let ctx = Context::empty(format!("R{id}").parse().unwrap());
    let create = |target: &str| Intent::Canvas {
        id: id.parse().unwrap(),
        base: None,
        cfg: json!({"id":target,"uiType":"test","enable":false,"userData":{"name":"Night","tags":["Room"]}}),
        nodes: Some(sample().nodes().to_vec()),
        variables: vec![],
    };
    assert!(plan::candidate(&create("wrong"), None, &ctx, 1).is_err());
    let candidate = plan::candidate(&create(id), None, &ctx, 1).unwrap();
    let plan = plan::validate(candidate, &ctx, Variables::new()).unwrap();
    let graph = plan.graph().unwrap();
    assert_eq!(graph.id(), id);
    assert_eq!(graph.name(), "Night");
    assert!(!graph.enabled());
    assert_eq!(graph.raw()["cfg"]["uiType"], "test");
    assert_eq!(plan.action(), Action::Create);
}

#[test]
fn creation_validates_new_durations_and_rejects_unrecognized_cards() {
    let ctx = Context::empty("R1000000000001".parse().unwrap());
    for (kind, message) in [
        ("delay", "invalid_duration"),
        ("futureCard", "unsupported card"),
    ] {
        let intent = Intent::Create {
            id: "1000000000001".parse().unwrap(),
            name: "Demo".into(),
            enable: false,
            nodes: vec![json!({
                "id":"n", "type":kind, "cfg":{}, "props":{"timeout":-1},
                "inputs":{}, "outputs":{}
            })],
            variables: vec![],
        };
        let Err(error) = plan::candidate(&intent, None, &ctx, 1) else {
            panic!("invalid new card accepted");
        };
        assert!(error.to_string().contains(message));
    }
}

#[test]
fn stale_base_and_missing_layout_revision_stop_before_any_effect() {
    let previous = sample();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let edits = [
        Edit::Delete,
        Edit::Toggle(false),
        Edit::Replace {
            nodes: None,
            name: Some("Different".into()),
            enable: None,
        },
        Edit::Text {
            text: "a onLoad".into(),
            layout: Default::default(),
        },
        Edit::Patch(Box::default()),
    ];
    for kind in edits {
        let mut intent = edit(&previous, kind);
        if let Intent::Existing { base, .. } = &mut intent {
            base.base_hash = "0000000000000000".parse().unwrap();
        }
        assert!(matches!(
            plan::candidate(&intent, Some(previous.clone()), &ctx, 1),
            Err(Error::Revision(RevisionError::Stale))
        ));
    }
    let full = Options {
        mode: Mode::Full,
        ..Default::default()
    };
    let mut moved = previous.nodes().to_vec();
    moved[0]["cfg"]["pos"]["x"] = json!(100);
    for kind in [
        Edit::Patch(Box::new(Patch {
            positions: Some(json!({"a":{"x":10,"y":20}})),
            ..Default::default()
        })),
        Edit::Patch(Box::new(Patch {
            layout: full.clone(),
            ..Default::default()
        })),
        Edit::Text {
            text: "a onLoad".into(),
            layout: full,
        },
        Edit::Replace {
            nodes: Some(moved),
            name: None,
            enable: None,
        },
    ] {
        let mut intent = edit(&previous, kind);
        for revision in [None, Some("0000000000000000".parse().unwrap())] {
            if let Intent::Existing { base, .. } = &mut intent {
                base.base_layout_hash = revision;
            }
            assert!(matches!(
                plan::candidate(&intent, Some(previous.clone()), &ctx, 1),
                Err(Error::Revision(RevisionError::Layout))
            ));
        }
    }
}

#[test]
fn invalid_edits_and_unknown_variables_cannot_be_committed() {
    let previous = sample();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    for text in [
        "q vget $missing = 1",
        "a set missing 2/1 = 0",
        "c condition",
    ] {
        let intent = edit(
            &previous,
            Edit::Text {
                text: text.into(),
                layout: Default::default(),
            },
        );
        let candidate = plan::candidate(&intent, Some(previous.clone()), &ctx, 1).unwrap();
        assert!(plan::validate(candidate, &ctx, Variables::new()).is_err());
    }
    let value = json!({"type":"number","value":7});
    let delete = VariableEdit::Delete {
        scope: "global".parse().unwrap(),
        id: "x".parse().unwrap(),
    };
    assert!(plan::variable(&delete, Some(&value), true).is_err());
    assert_eq!(
        plan::variable(&delete, Some(&value), false).unwrap().0,
        WriteMethod::DeleteVariable
    );
}

#[test]
fn metadata_only_updates_preserve_unknown_fields_and_incomplete_positions() {
    let mut raw = sample().into_raw();
    raw["nodes"][0]["cfg"] = json!({"flag":null});
    raw["cfg"]["userData"]["color"] = json!("blue");
    let previous = Graph::try_from(raw).unwrap();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let intent = edit(
        &previous,
        Edit::Replace {
            nodes: None,
            name: Some("Renamed".into()),
            enable: None,
        },
    );
    let candidate = plan::candidate(&intent, Some(previous.clone()), &ctx, 5).unwrap();
    let graph = candidate.graph.unwrap();
    assert_eq!(graph.nodes(), previous.nodes());
    assert_eq!(graph.raw()["cfg"]["userData"]["color"], "blue");
    let noop = edit(&previous, Edit::Toggle(true));
    assert_eq!(
        plan::candidate(&noop, Some(previous), &ctx, 5)
            .unwrap()
            .mode,
        Action::None
    );
}

#[test]
fn legacy_cards_resubmitted_without_edits_do_not_restart_the_rule() {
    let mut raw = sample().into_raw();
    raw["nodes"][0]["cfg"] = json!({"pos":{"x":12,"y":1},"custom":null});
    let graph = Graph::try_from(raw).unwrap();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    for change in [
        Edit::Replace {
            nodes: Some(graph.nodes().to_vec()),
            name: None,
            enable: None,
        },
        Edit::Patch(Box::new(Patch {
            upsert: graph.nodes().to_vec(),
            ..Default::default()
        })),
        Edit::Text {
            text: mijia_rules::text::render(graph.nodes(), &ctx).unwrap(),
            layout: Default::default(),
        },
    ] {
        let intent = edit(&graph, change);
        let planned = plan::candidate(&intent, Some(graph.clone()), &ctx, 123).unwrap();
        assert_eq!(planned.mode, Action::None);
        assert_eq!(planned.graph.unwrap().raw(), graph.raw());
    }
    let intent = edit(
        &graph,
        Edit::Patch(Box::new(Patch {
            add:
                r#"b raw {"type":"onLoad","cfg":{},"props":{},"inputs":{},"outputs":{"output":[]}}"#
                    .into(),
            ..Default::default()
        })),
    );
    let planned = plan::candidate(&intent, Some(graph.clone()), &ctx, 123).unwrap();
    let updated = planned.graph.unwrap();
    assert_eq!(updated.nodes()[0], graph.nodes()[0]);
    assert_eq!(updated.nodes()[1]["cfg"]["name"], "onLoad");
    assert_eq!(updated.nodes()[1]["cfg"]["version"], 1);
}

#[test]
fn card_moves_require_a_layout_revision_and_retain_measurements() {
    let mut raw = sample().into_raw();
    raw["nodes"][0]["cfg"]["pos"] = json!({"x":0,"y":0,"width":710,"height":100,"user":null});
    raw["nodes"][0]["cfg"]["simplified"] = json!(true);
    let graph = Graph::try_from(raw).unwrap();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let mut replacement = sample().nodes().to_vec();
    replacement[0]["cfg"]["pos"] = json!({"x":42,"y":12});
    for change in [
        Edit::Replace {
            nodes: Some(replacement.clone()),
            name: None,
            enable: None,
        },
        Edit::Patch(Box::new(Patch {
            upsert: replacement.clone(),
            ..Default::default()
        })),
    ] {
        let mut intent = edit(&graph, change);
        assert!(matches!(
            plan::candidate(&intent, Some(graph.clone()), &ctx, 2),
            Err(Error::Revision(RevisionError::Layout))
        ));
        if let Intent::Existing { base, .. } = &mut intent {
            base.base_layout_hash = Some(graph.revisions().unwrap().layout_hash);
        }
        let planned = plan::candidate(&intent, Some(graph.clone()), &ctx, 2).unwrap();
        assert_eq!(planned.changes.moved, ["a"]);
        assert!(planned.changes.changed.is_empty());
        let updated = planned.graph.unwrap();
        assert_eq!(updated.nodes()[0]["cfg"]["simplified"], true);
        assert_eq!(
            updated.nodes()[0]["cfg"]["pos"],
            json!({"x":42,"y":12,"width":710,"height":100,"user":null})
        );
    }
}

#[test]
fn saved_legacy_ids_round_trip_and_support_targeted_edits() {
    let ctx = Context::empty("Rdemo".parse().unwrap());
    for name in [
        "a.old.1",
        "旧 卡片",
        "a_b",
        "id-1",
        "a,b|c",
        "a\"b",
        "#tag",
        "a:b",
    ] {
        let graph = legacy_graph(name);
        let export = mijia_rules::text::render(graph.nodes(), &ctx).unwrap();
        let unchanged = edit(
            &graph,
            Edit::Text {
                text: export.clone(),
                layout: Default::default(),
            },
        );
        let noop = plan::candidate(&unchanged, Some(graph.clone()), &ctx, 123).unwrap();
        assert_eq!(noop.mode, Action::None, "{name}");
        assert_eq!(noop.graph.unwrap().raw(), graph.raw());
        let mut changed = graph.nodes()[1].clone();
        changed["props"]["timeout"] = json!(2000);
        for change in [
            Edit::Patch(Box::new(Patch {
                merge: vec![json!({"id":name,"props":{"timeout":2000}})],
                ..Default::default()
            })),
            Edit::Patch(Box::new(Patch {
                upsert: vec![changed.clone()],
                ..Default::default()
            })),
            Edit::Patch(Box::new(Patch {
                replace: format!("{} delay 2000ms", json!(name)),
                ..Default::default()
            })),
            Edit::Text {
                text: export.replace("\"timeout\":1000", "\"timeout\":2000"),
                layout: Default::default(),
            },
        ] {
            let intent = edit(&graph, change);
            let candidate = plan::candidate(&intent, Some(graph.clone()), &ctx, 123).unwrap();
            let result = plan::validate(candidate, &ctx, Variables::new()).unwrap();
            assert_eq!(result.action(), Action::Save, "{name}");
            assert_eq!(result.preview()["changed"], json!([name]));
            assert_eq!(result.graph().unwrap().nodes()[0], graph.nodes()[0]);
            assert_eq!(result.graph().unwrap().nodes()[1], changed);
        }
    }
}

#[test]
fn legacy_id_movement_keeps_revision_checks_and_saved_dimensions() {
    let graph = legacy_graph("a.old");
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let mut intent = edit(
        &graph,
        Edit::Patch(Box::new(Patch {
            positions: Some(json!({"a.old":{"x":2000,"y":15}})),
            ..Default::default()
        })),
    );
    assert!(matches!(
        plan::candidate(&intent, Some(graph.clone()), &ctx, 123),
        Err(Error::Revision(RevisionError::Layout))
    ));
    if let Intent::Existing { base, .. } = &mut intent {
        base.base_layout_hash = Some(graph.revisions().unwrap().layout_hash);
    }
    let candidate = plan::candidate(&intent, Some(graph.clone()), &ctx, 123).unwrap();
    let result = plan::validate(candidate, &ctx, Variables::new()).unwrap();
    let saved = result.graph().unwrap();
    assert_eq!(
        saved.revisions().unwrap().hash,
        graph.revisions().unwrap().hash
    );
    assert_ne!(
        saved.revisions().unwrap().layout_hash,
        graph.revisions().unwrap().layout_hash
    );
    assert_eq!(
        saved.nodes()[1]["cfg"]["pos"],
        json!({"x":2000,"y":15,"width":740,"height":180,"extra":true})
    );
}

#[test]
fn newly_introduced_ids_are_strict_even_in_raw_or_whole_graph_replacements() {
    let ctx = Context::empty("Rdemo".parse().unwrap());
    let graph = legacy_graph("a.old");
    for name in ["a.old.2", "n_2", "中文", "n-2", "has space", " ", "b\n"] {
        let incoming = mijia_rules::nodes::lookup("onLoad").unwrap().template(name);
        let mut with_new = graph.nodes().to_vec();
        with_new.push(incoming.clone());
        let raw = format!("{} raw {incoming}", json!(name));
        for change in [
            Edit::Patch(Box::new(Patch {
                upsert: vec![incoming.clone()],
                ..Default::default()
            })),
            Edit::Patch(Box::new(Patch {
                add: raw.clone(),
                ..Default::default()
            })),
            Edit::Replace {
                nodes: Some(with_new.clone()),
                name: None,
                enable: None,
            },
            Edit::Text {
                text: raw,
                layout: Default::default(),
            },
            Edit::Patch(Box::new(Patch {
                note_id: Some(name.to_owned()),
                note: vec![json!({"set":"x"})],
                ..Default::default()
            })),
        ] {
            let intent = edit(&graph, change);
            assert!(
                plan::candidate(&intent, Some(graph.clone()), &ctx, 123).is_err(),
                "{name}"
            );
        }
        let new_ctx = Context::empty("R1000000000001".parse().unwrap());
        let new = Intent::Create {
            id: "1000000000001".parse().unwrap(),
            name: "New".into(),
            enable: false,
            nodes: vec![incoming],
            variables: vec![],
        };
        assert!(plan::candidate(&new, None, &new_ctx, 123).is_err());
    }
}

#[test]
fn invalid_card_data_cannot_bypass_checks_using_a_delta_or_raw_json() {
    let graph = sample();
    let ctx = Context::empty("Rdemo".parse().unwrap());
    for add in [
        "x at 01:00:00 +{\"props\":{\"hour\":24}}",
        "x at 01:00:00 +{\"props\":{\"filter\":{\"day\":[7]}}}",
        "x sunrise +1 @45,12 +{\"props\":{\"longitude\":181}}",
        "x raw {\"type\":\"onLoad\",\"cfg\":{\"pos\":{\"x\":2}},\"props\":{},\"inputs\":{},\"outputs\":{}}",
    ] {
        let intent = edit(
            &graph,
            Edit::Patch(Box::new(Patch {
                add: add.into(),
                ..Default::default()
            })),
        );
        assert!(
            matches!(
                plan::candidate(&intent, Some(graph.clone()), &ctx, 1),
                Err(mijia_service::Error::Validation(_))
            ),
            "{add}"
        );
    }
}
