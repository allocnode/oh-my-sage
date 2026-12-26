use mijia_rules::{
    model::{Edit, Graph, Section},
    nodes::{Inputs, REGISTRY, links, lookup},
};
use serde_json::{Value, json};
use std::collections::HashSet;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/rules/cards.json")).unwrap()
}

#[test]
fn all_reference_ports_preserve_order_and_empty_branches() {
    let data = fixture();
    let nodes = data["nodes"].as_array().unwrap();
    let names = nodes
        .iter()
        .map(|n| n["type"].as_str().unwrap())
        .collect::<HashSet<_>>();
    assert_eq!(names, REGISTRY.iter().map(|card| card.name).collect());
    for node in nodes {
        let card = lookup(node["type"].as_str().unwrap()).unwrap();
        let expected = card.template(node["id"].as_str().unwrap());
        if matches!(card.inputs, Inputs::Fixed(_)) {
            assert_eq!(expected["inputs"], node["inputs"]);
        }
        if card.name != "modeSwitch" {
            assert!(
                node["outputs"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .eq(card.outputs.iter().copied())
            );
        }
        for (_, target) in links(node) {
            let (id, port) = target.split_once('.').unwrap();
            assert!(
                nodes.iter().find(|other| other["id"] == id).unwrap()["inputs"]
                    .get(port)
                    .is_some()
            );
        }
    }
}

#[test]
fn raw_graph_retains_extensions_while_typed_updates_distinguish_keep_null_and_remove() {
    let data = fixture();
    let nodes = data["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .chain(data["extra"].as_array().unwrap())
        .collect::<Vec<_>>();
    let raw = json!({"id":"graph_01","extension":{},"nodes":nodes,"cfg":{"id":"graph_01","enable":false,"userData":{"name":"Demo","untouched":null}}});
    let mut graph = Graph::try_from(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(&graph).unwrap(), raw);
    let id = "sensor".parse().unwrap();
    graph
        .edit_field(&id, Section::Properties, "new", Edit::Keep)
        .unwrap();
    assert!(graph.nodes()[0]["props"].get("new").is_none());
    graph
        .edit_field(&id, Section::Properties, "new", Edit::Set(Value::Null))
        .unwrap();
    assert_eq!(graph.nodes()[0]["props"].get("new"), Some(&Value::Null));
    graph
        .edit_field(&id, Section::Properties, "new", Edit::Remove)
        .unwrap();
    assert!(
        graph
            .edit_field(
                &"future".parse().unwrap(),
                Section::Inputs,
                "x",
                Edit::Remove
            )
            .is_err()
    );
    assert_eq!(graph.into_raw(), raw);
}

#[test]
fn split_reads_cannot_hide_a_disagreement() {
    let id = "graph_01".parse().unwrap();
    let detail = json!({"id":"graph_01","nodes":[]});
    let row = json!({"id":"graph_01","enable":false,"userData":{"name":"Title","custom":[]}});
    let graph = Graph::from_split(&id, detail, std::slice::from_ref(&row)).unwrap();
    assert_eq!(id.scope().as_str(), "Rgraph_01");
    assert!(!graph.enabled());
    assert_eq!(graph.raw()["cfg"]["userData"]["custom"], json!([]));
    assert!(Graph::from_split(&id, json!({"nodes":[],"cfg":{"enable":true}}), &[row]).is_err());
    assert!(Graph::from_split(&id, json!({"nodes":[]}), &[]).is_err());
}

#[test]
fn split_metadata_defaults_follow_the_reference() {
    let id = "graph_01".parse().unwrap();
    let row = json!({"id":"graph_01","enable":true,"userData":{"name":null,"lastUpdateTime":null}});
    let graph = Graph::from_split(&id, json!({"nodes":[]}), &[row]).unwrap();
    assert_eq!(graph.name(), "graph_01");
    assert_eq!(graph.raw()["cfg"]["userData"]["lastUpdateTime"], 0);
    assert!(graph.raw()["cfg"]["userData"].get("transform").is_none());
    let row = json!({"id":"graph_01","enable":true,"userData":{"name":"","lastUpdateTime":5}});
    let detail =
        serde_json::from_str(r#"{"nodes":[],"cfg":{"userData":{"lastUpdateTime":5.0}}}"#).unwrap();
    let graph = Graph::from_split(&id, detail, &[row]).unwrap();
    assert_eq!(graph.name(), "graph_01");
}
