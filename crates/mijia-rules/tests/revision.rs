use mijia_rules::revision::{Base, RevisionError, Revisions, canonical, canonical_nodes};
use serde_json::{Value, json};

#[test]
fn legacy_bytes_and_revisions() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/rules/revisions.json")).unwrap();
    let nodes = fixture["nodes"].as_array().unwrap();
    let (content, layout) = canonical_nodes(nodes).unwrap();
    assert_eq!(content, fixture["canonical"]);
    assert_eq!(layout, fixture["layout"]);
    let assert_revisions = |items: &[Value], expected: &Value| {
        let actual = Revisions::of(items).unwrap();
        assert_eq!(actual.hash.as_str(), expected["hash"]);
        assert_eq!(actual.layout_hash.as_str(), expected["layoutHash"]);
    };
    assert_revisions(nodes, &fixture);
    assert_revisions(&[], &fixture["empty"]);
    let mut reversed = nodes.clone();
    reversed.reverse();
    assert_revisions(&reversed, &fixture["reversed"]);
    let mut moved = nodes.clone();
    moved[0]["cfg"]["pos"] = fixture["moved"]["pos"].clone();
    assert_revisions(&moved, &fixture["moved"]);
}

#[test]
fn reject_lossy_numbers_and_missing_bases() {
    let bad = serde_json::from_str("9007199254740993").unwrap();
    assert_eq!(canonical(&bad), Err(RevisionError::LossyNumber));
    let numbers = serde_json::from_str("[-0.0,1.200,1e-6,1e-7,1e21]").unwrap();
    assert_eq!(canonical(&numbers).unwrap(), "[0,1.2,0.000001,1e-7,1e+21]");
    for base in [
        json!({}),
        json!({"baseHash":""}),
        json!({"baseHash":"0123456789ABCDEF"}),
    ] {
        assert!(serde_json::from_value::<Base>(base).is_err());
    }
    let revisions = Revisions::of(&[]).unwrap();
    let base = Base {
        base_hash: revisions.hash.clone(),
        base_layout_hash: None,
    };
    assert!(revisions.check(&base, false).is_ok());
    assert_eq!(revisions.check(&base, true), Err(RevisionError::Layout));
}

#[test]
fn only_unsafe_integer_literals_are_lossy() {
    let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    assert_eq!(
        canonical(&parse(
            "[0.79999999999999993,1.0,2.50,1E2,1000000000000000000000,9007199254740992]"
        ))
        .unwrap(),
        "[0.7999999999999999,1,2.5,100,1e+21,9007199254740992]"
    );
    for lossy in ["12345678901234567890", "-9007199254740993"] {
        assert_eq!(canonical(&parse(lossy)), Err(RevisionError::LossyNumber));
    }
}
