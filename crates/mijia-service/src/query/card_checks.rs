//! Validate representative node shapes against a normalized model, without
//! taking a gateway handle or exposing any sample as a runnable command.
use mijia_rules::validation::{
    EditorModel, Variables, capabilities, supported_format, variable_issues,
};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

type Address = (u64, &'static str, u64);
pub type CardChecks = HashMap<Address, Value>;

fn sample(p: &Value) -> Value {
    if let Some(value) = p["list"][0].get("value").or_else(|| p["range"].get("min")) {
        return value.clone();
    }
    match p["dtype"].as_str() {
        Some("string") => json!("sample"),
        Some("hex") => json!("00"),
        Some("bool") => json!(false),
        _ => json!(0),
    }
}

fn target(p: &Value) -> Value {
    let (id, dtype) = match p["dtype"].as_str() {
        Some("string") => ("text", "string"),
        Some("bool") => ("value", "boolean"),
        _ => ("value", "number"),
    };
    json!({"scope":"Rsample","id":id,"dtype":dtype})
}

fn props(card: &str, item: &Value) -> Value {
    match card {
        "deviceOutput" if item["aiid"].is_number() => {
            let ins: Vec<_> = item["in"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| json!({"piid":p["piid"],"value":sample(p)}))
                .collect();
            json!({"ins":ins})
        }
        "deviceOutput" => json!({"value":sample(item)}),
        "deviceInputSetVar" if item["eiid"].is_number() => {
            // 事件只需绑定一个可赋值参数，跳过不能保存到变量的 hex。
            let arg = item["arguments"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| {
                    p["dtype"]
                        .as_str()
                        .is_some_and(|d| d != "hex" && supported_format(d))
                })
                .map(|p| {
                    let mut dest = target(p);
                    dest["piid"] = p["piid"].clone();
                    dest
                });
            json!({"arguments":arg.into_iter().collect::<Vec<_>>()})
        }
        "deviceGetSetVar" | "deviceInputSetVar" => target(item),
        "deviceInput" if item["eiid"].is_number() => json!({"arguments":[]}),
        _ => {
            let dtype = match item["dtype"].as_str() {
                Some("bool") => "boolean",
                Some("float") => "float",
                Some("string") => "string",
                Some("hex") => "hex",
                _ => "int",
            };
            let (op, value) = if item["list"].is_array() {
                ("include", json!([sample(item)]))
            } else {
                (if dtype == "float" { ">" } else { "=" }, sample(item))
            };
            json!({"dtype":dtype,"operator":op,"v1":value})
        }
    }
}

/// Per-model capability checks only. Editor access, graph wiring, hub receipt
/// and physical effect must be evaluated separately on the actual device.
pub fn check_cards(urn: &str, model: &Value) -> CardChecks {
    let mut nodes = Vec::new();
    let mut cases = Vec::new();
    let mut device = json!({"urn":urn});
    for (field, key) in [
        ("properties", "piid"),
        ("actions", "aiid"),
        ("events", "eiid"),
    ] {
        device[field] = model[field].clone();
        for item in model[field].as_array().into_iter().flatten() {
            let (Some(siid), Some(iid), Ok(roles)) = (
                item["siid"].as_u64(),
                item[key].as_u64(),
                EditorModel::from_entry(key, item),
            ) else {
                continue;
            };
            // 不臆造 online、specV2Access 或 pushAvailable，只验证型号支持的卡片。
            for card in roles.cards(&device).2.unconfirmed {
                let mut p = props(card, item);
                p["did"] = json!("sample");
                p["siid"] = json!(siid);
                p[key] = json!(iid);
                let id = format!("c{}", nodes.len());
                nodes.push(json!({"id":id,"type":card,"cfg":{"urn":urn},"props":p,"inputs":{},"outputs":{}}));
                cases.push(((siid, key, iid), card, id));
            }
        }
    }

    // One model index for every probe. Keep graph-wide errors even if the
    // validator could not attribute them to a particular node.
    let devices = Map::from_iter([("sample".into(), device)]);
    let vars = Variables::from([(
        "Rsample".into(),
        HashMap::from([
            ("value".into(), "number".into()),
            ("text".into(), "string".into()),
        ]),
    )]);
    let mut errors = HashMap::<String, Vec<_>>::new();
    for issue in capabilities(&nodes, &devices)
        .into_iter()
        .chain(variable_issues(&nodes, &vars))
    {
        if !issue.warning {
            let codes = errors.entry(issue.node_id).or_default();
            if !codes.contains(&issue.kind) {
                codes.push(issue.kind);
            }
        }
    }
    let mut checks = CardChecks::new();
    for (address, card, id) in cases {
        let out = checks
            .entry(address)
            .or_insert_with(|| json!({"passed":[],"failed":{}}));
        if let Some(codes) = errors.get("(graph)").or_else(|| errors.get(&id)) {
            out["failed"][card] = json!(codes);
        } else {
            out["passed"].as_array_mut().unwrap().push(json!(card));
        }
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::normalize;

    #[test]
    fn checks_each_address_kind_independently_and_skips_excluded_entries() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/geek-evidence.json"
        ))
        .unwrap();
        let model = Value::Object(normalize(&fixture["spec"]).unwrap());
        let checks = check_cards("urn:test:camera", &model);
        assert_eq!(checks.len(), 5);
        assert!(checks.values().all(|v| v["failed"] == json!({})));
        assert_eq!(
            checks[&(10, "piid", 2)]["passed"],
            json!([
                "deviceInput",
                "deviceInputSetVar",
                "deviceGet",
                "deviceGetSetVar",
                "deviceOutput"
            ])
        );
        assert_eq!(
            checks[&(10, "piid", 1)]["passed"],
            json!(["deviceGet", "deviceGetSetVar"])
        );
        assert_eq!(
            checks[&(10, "eiid", 2)]["passed"],
            json!(["deviceInput", "deviceInputSetVar"])
        );
        assert_eq!(checks[&(10, "eiid", 3)]["passed"], json!(["deviceInput"]));
        assert_eq!(checks[&(10, "aiid", 2)]["passed"], json!(["deviceOutput"]));
    }

    #[test]
    fn selects_typed_comparisons_and_returns_only_statuses_for_synthetic_values() {
        let model = json!({
            "properties":[
                {"siid":2,"piid":1,"access":["notify","write"],"dtype":"uint8","list":[{"value":7}]},
                {"siid":2,"piid":2,"access":["read"],"dtype":"float","range":{"min":2.5,"max":12,"step":0.5}},
                {"siid":2,"piid":3,"access":["read","write"],"dtype":"hex"},
                {"siid":2,"piid":4,"access":["read","notify"],"dtype":"bool"}
            ],
            "actions":[{"type":"action","siid":2,"aiid":1,"in":[{"piid":1,"dtype":"uint8","list":[{"value":"invalid"}]}]}],
            "events":[{"siid":2,"eiid":1,"arguments":[{"piid":3,"dtype":"hex"},{"piid":4,"dtype":"bool"}]}]
        });
        let checks = check_cards("urn:fixture", &model);
        assert_eq!(checks.len(), 6);
        for (address, status) in &checks {
            if address.1 != "aiid" {
                assert_eq!(status["failed"], json!({}));
            }
        }
        assert_eq!(
            checks[&(2, "piid", 3)]["passed"],
            json!(["deviceGet", "deviceOutput"])
        );
        assert_eq!(
            checks[&(2, "eiid", 1)]["passed"],
            json!(["deviceInput", "deviceInputSetVar"])
        );
        assert_eq!(
            checks[&(2, "aiid", 1)],
            json!({"passed":[],"failed":{"deviceOutput":["action_input_type"]}})
        );
        assert_eq!(
            check_cards("", &model)[&(2, "piid", 3)]["failed"]["deviceGet"],
            json!(["spec_unavailable"])
        );
    }
}
