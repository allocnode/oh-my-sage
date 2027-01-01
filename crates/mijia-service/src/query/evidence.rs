//! Read-only comparison of public declarations, native editor eligibility
//! and saved cards. A graph match is never a runtime or physical receipt.
use crate::{
    Result,
    inventory::{Inventory, ScannedGraph, device_information, item_label, urn_parts},
};
use mijia_rules::{
    language::msg,
    validation::{CapabilityIndex, Definitions, EditorModel},
};
use serde_json::{Value, json};
use std::collections::HashMap;

type Address = (u64, &'static str, u64);

struct Declaration<'a> {
    address: Address,
    desc: String,
    visibility: &'static str,
    source: &'a Value,
    port: Option<&'a Value>,
    editor: std::result::Result<EditorModel, &'static str>,
}

fn declarations<'a>(
    source: &'a Value,
    normalized: &'a Value,
    services: &[u64],
) -> Vec<Declaration<'a>> {
    let index = CapabilityIndex::build(normalized);
    let mut result = Vec::new();
    for service in source["services"].as_array().into_iter().flatten() {
        let Some(siid) = service["iid"].as_u64() else {
            continue;
        };
        if !services.is_empty() && !services.contains(&siid) {
            continue;
        }
        let name = item_label(service, "service", msg("服务", "Service"));
        let metadata = device_information(service);
        let service_urn = urn_parts(&service["type"], "service");
        for (field, key, kind, label) in [
            ("properties", "piid", "property", msg("属性", "Property")),
            ("events", "eiid", "event", msg("事件", "Event")),
            ("actions", "aiid", "action", msg("动作", "Action")),
        ] {
            for item in service[field].as_array().into_iter().flatten() {
                let Some(id) = item["iid"].as_u64() else {
                    continue;
                };
                // Keep filtered declarations visible here only. Never restore
                // a missing input or an excluded service to the write model.
                let port = index.get(key, &service["iid"], &item["iid"]);
                let editor = if metadata {
                    Err("device_information")
                } else if let Some(entry) = port {
                    EditorModel::from_entry(key, entry)
                } else {
                    Err("missing_argument")
                };
                // “显示非标准功能”按服务和条目分组，在线状态与推送权限另算。
                let visibility = match (service_urn, urn_parts(&item["type"], kind)) {
                    _ if editor.is_err() => "excluded",
                    (Some(("miot-spec-v2", _)), Some(("miot-spec-v2", _))) => "standard",
                    (Some(_), Some(_)) => "nonstandard",
                    _ => "unknown",
                };
                result.push(Declaration {
                    address: (siid, key, id),
                    port,
                    desc: format!("{name}-{}", item_label(item, kind, label)),
                    visibility,
                    source: item,
                    editor,
                });
            }
        }
    }
    result
}

fn address(node: &Value) -> Option<Address> {
    let props = &node["props"];
    let key = match super::device_role(node)? {
        "trigger" if props["eiid"].is_number() => "eiid",
        "write" if props["aiid"].is_number() => "aiid",
        _ if !props["eiid"].is_number() && !props["aiid"].is_number() => "piid",
        _ => return None,
    };
    // Hub JSON sometimes uses 2.0 for 2. Never coerce strings or fractions.
    let number = |value: &Value| {
        value.as_u64().or_else(|| {
            let n = value.as_f64()?;
            (n.fract() == 0. && (0.0..=u32::MAX as f64).contains(&n)).then_some(n as u64)
        })
    };
    Some((number(&props["siid"])?, key, number(&props[key])?))
}

type Stored<'a> = HashMap<(&'a str, Address), Vec<(&'a Value, &'a Value)>>;

fn saved_cards(graphs: Option<&[ScannedGraph]>) -> (Stored<'_>, Value) {
    let mut stored = Stored::new();
    let mut skipped = vec![];
    let rows = graphs.unwrap_or_default();
    for row in rows {
        let graph = &row.summary["id"];
        let Some(nodes) = &row.nodes else {
            skipped.push(graph);
            continue;
        };
        for node in nodes.iter() {
            if let (Some(did), Some(target)) = (node["props"]["did"].as_str(), address(node)) {
                stored.entry((did, target)).or_default().push((graph, node));
            }
        }
    }
    let scan = json!({
        "complete": graphs.is_some() && skipped.is_empty(),
        "scanned": rows.len(),
        "skipped": skipped,
    });
    (stored, scan)
}

fn report(device: &Value, entries: &[Declaration<'_>], stored: &Stored<'_>) -> Value {
    let did = device["did"].as_str().unwrap_or_default();
    let mut eligible = 0;
    let mut unknown = 0;
    let mut saved = 0;
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let (siid, key, id) = entry.address;
        let (editor, reasons, cards) = match &entry.editor {
            Ok(roles) => roles.cards(device),
            Err(reason) => ("unavailable", vec![*reason], Default::default()),
        };
        let hits: Vec<_> = stored
            .get(&(did, entry.address))
            .into_iter()
            .flatten()
            .filter(|(_, node)| node["cfg"].get("urn").is_none_or(|u| *u == device["urn"]))
            .map(|(graph, node)| json!({"graphId":graph, "nodeId":node["id"], "type":node["type"]}))
            .collect();
        eligible += usize::from(editor == "available");
        unknown += usize::from(editor == "unknown");
        saved += usize::from(!hits.is_empty());
        let mut item = json!({
            "siid":siid, (key):id, "desc":entry.desc, "editor":editor, "visibility":entry.visibility,
            "reasons":reasons, "cards":cards.available, "stored":hits, "spec":entry.source
        });
        if key != "eiid"
            && entry.editor.is_ok()
            && let Some(port) = entry.port
            && let Some(model) = device["model"].as_str()
            && let Some(limits) = crate::control::policy_limits(model, port)
        {
            item["controlLimits"] = limits;
        }
        if !cards.unconfirmed.is_empty() {
            item["unconfirmedCards"] = json!(cards.unconfirmed);
        }
        items.push(item);
    }
    json!({
        "summary":{
            "declared":items.len(), "eligible":eligible, "unknown":unknown,
            "unavailable":items.len() - eligible - unknown, "stored":saved
        },
        "items":items
    })
}

/// This opt-in query performs a single rule scan per batch. Ordinary device
/// detail requests never fetch graphs or build the evidence projections.
pub async fn device_evidence(
    inventory: &Inventory,
    ids: &[String],
    services: &[u64],
    full: bool,
) -> Result<Value> {
    let mut sources = Definitions::new();
    let (catalog, scan) = tokio::join!(
        inventory.catalog_with_sources(ids, Some(&mut sources)),
        inventory.scan(false),
    );
    let (mut devices, models) = catalog?;
    let services = services.to_vec();
    crate::compute(move || {
        let (stored, status) = saved_cards(scan.as_deref().ok());
        let projections: HashMap<_, _> = sources
            .iter()
            .map(|(urn, raw)| (urn.as_str(), declarations(raw, &models[urn], &services)))
            .collect();
        for device in &mut devices {
            if device["found"] == true {
                let entries = device["urn"]
                    .as_str()
                    .and_then(|u| projections.get(u))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                device["evidence"] = report(device, entries, &stored);
            }
        }
        let mut result = super::describe_devices(devices, &models, &services, full);
        result["evidenceScan"] = status;
        Ok(result)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::normalize;
    use std::sync::Arc;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../tests/fixtures/geek-evidence.json"
        ))
        .unwrap()
    }

    #[test]
    fn visibility_uses_both_namespaces_even_when_offline() {
        for row in fixture()["visibilityCases"].as_array().unwrap() {
            let raw = json!({"services":[{"iid":2, "type":row["service"], "properties":[
                {"iid":1, "type":row["property"], "format":"bool", "access":["read"]}
            ]}]});
            let model = Value::Object(normalize(&raw).unwrap());
            let entries = declarations(&raw, &model, &[]);
            let result = report(&json!({"online":false}), &entries, &Stored::new());
            let item = &result["items"][0];
            assert_eq!(item["visibility"], row["expected"]);
            assert_eq!(item["editor"], "unavailable");
            assert_eq!(item["cards"], json!([]));
        }
    }

    #[test]
    fn matches_shared_evidence_fixture_without_granting_editor_permissions() {
        let fixture = fixture();
        let raw = &fixture["spec"];
        let model = Value::Object(normalize(raw).unwrap());
        let entries = declarations(raw, &model, &[]);
        let rows: Vec<_> = fixture["graphs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|graph| ScannedGraph {
                summary: json!({"id":graph["id"]}),
                nodes: graph["nodes"].as_array().cloned().map(Arc::new),
            })
            .collect();
        let (stored, scan) = saved_cards(Some(&rows));
        assert_eq!(scan, fixture["evidenceScan"]);
        assert_eq!(
            report(&fixture["device"], &entries, &stored),
            fixture["expected"]
        );
        assert_eq!(model["properties"].as_array().unwrap().len(), 4);
        let inspect = |flags: Value| report(&flags, &entries, &stored);
        let missing = inspect(json!({"online":true}));
        let item = &missing["items"][2];
        assert_eq!(item["editor"], "unknown");
        assert_eq!(item["cards"], json!([]));
        assert_eq!(
            item["unconfirmedCards"],
            fixture["expected"]["items"][2]["cards"]
        );
        assert!(missing["items"][0].get("unconfirmedCards").is_none());
        let push_unknown = inspect(json!({"online":true,"specV2Access":true}));
        let mixed = &push_unknown["items"][2];
        assert_eq!(mixed["editor"], "available");
        assert_eq!(
            mixed["cards"],
            json!(["deviceGet", "deviceGetSetVar", "deviceOutput"])
        );
        assert_eq!(
            mixed["unconfirmedCards"],
            json!(["deviceInput", "deviceInputSetVar"])
        );
        let no_push = inspect(json!({"online":true,"pushAvailable":false}));
        assert_eq!(no_push["items"][2]["unconfirmedCards"], mixed["cards"]);
        assert!(no_push["items"][5].get("unconfirmedCards").is_none());
        for flags in [
            json!({"online":false}),
            json!({"specV2Access":false}),
            json!({"online":true,"specV2Access":true,"pushAvailable":false}),
        ] {
            assert!(
                inspect(flags)["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|i| i.get("unconfirmedCards").is_none())
            );
        }
        assert_eq!(
            saved_cards(None).1,
            json!({"complete":false,"scanned":0,"skipped":[]})
        );
    }
}
