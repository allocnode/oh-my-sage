//! Validate model samples once per URN. A route hint never becomes editor
//! permission, a historical log line never becomes a physical receipt.
use super::{Clock, Result, Tools, Value, WallClock, invalid, json};
use mijia_service::query::{CardChecks, check_cards};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod history;

#[derive(Default)]
pub(super) struct Checks {
    models: HashMap<String, CardChecks>,
    graphs: BTreeMap<String, BTreeSet<String>>,
    passed: usize,
    failed: usize,
    native: usize,
    inferred: usize,
    nonstandard: usize,
    untested: usize,
}

fn address(item: &Value) -> Option<(u64, &'static str, u64)> {
    let mut ids = ["piid", "eiid", "aiid"]
        .into_iter()
        .filter(|&key| item.get(key).is_some());
    let key = ids.next()?;
    if ids.next().is_some() {
        return None;
    }
    Some((item["siid"].as_u64()?, key, item[key].as_u64()?))
}

fn supports(item: &Value, card: &str) -> bool {
    let local = &item["local"];
    local["routeSource"] == "inferred_native_mips"
        && local["hubRead"] == true
        && (!card.starts_with("deviceInput")
            || (local["hubPush"] == true && local["subscriptionsVerified"] == true))
}

fn recommended(item: &Value, passed: &[Value], key: &str, inferred: bool) -> Vec<Value> {
    item[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|card| {
            passed.contains(card)
                && card
                    .as_str()
                    .is_some_and(|name| !inferred || supports(item, name))
        })
        .cloned()
        .collect()
}

impl Checks {
    pub(super) fn inspect(&mut self, record: &Value, row: &mut Value) -> Result<()> {
        let urn = record["urn"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        let model = self
            .models
            .entry(urn.to_owned())
            .or_insert_with(|| check_cards(urn, record));
        for item in row["evidence"]["items"]
            .as_array_mut()
            .ok_or_else(invalid)?
        {
            let id = address(item).ok_or_else(invalid)?;
            if item["visibility"] == "nonstandard" {
                self.nonstandard += 1;
            }
            if let Some(checks) = model.get(&id) {
                let passed = checks["passed"].as_array().ok_or_else(invalid)?;
                self.passed += passed.len();
                self.failed += checks["failed"].as_object().ok_or_else(invalid)?.len();
                let native = recommended(item, passed, "cards", false);
                let inferred = recommended(item, passed, "unconfirmedCards", true);
                self.native += native.len();
                self.inferred += inferred.len();
                item["validation"] = checks.clone();
                item["nativeCards"] = json!(native);
                item["inferredCards"] = json!(inferred);
            } else if ["cards", "unconfirmedCards"]
                .iter()
                .any(|&k| item[k].as_array().is_some_and(|v| !v.is_empty()))
            {
                self.untested += 1;
            }
            for saved in item["stored"].as_array().into_iter().flatten() {
                let graph = saved["graphId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?;
                let node = saved["nodeId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?;
                self.graphs
                    .entry(graph.to_owned())
                    .or_default()
                    .insert(node.to_owned());
            }
        }
        Ok(())
    }

    pub(super) async fn finish(
        self,
        client: &dyn Tools,
        report: &mut Value,
        shared: bool,
    ) -> Result<()> {
        let mut entries = HashMap::new();
        let mut missing = vec![];
        let mut capped = vec![];
        for (graph, nodes) in &self.graphs {
            if let Some((counts, limited)) = history::read(client, graph, nodes, shared).await {
                if limited {
                    capped.push(graph);
                }
                entries.insert(graph.as_str(), counts);
            } else {
                missing.push(graph);
            }
        }
        for device in report["devices"].as_array_mut().ok_or_else(invalid)? {
            let Some(items) = device
                .get_mut("evidence")
                .and_then(|e| e["items"].as_array_mut())
            else {
                continue;
            };
            for saved in items
                .iter_mut()
                .flat_map(|item| item["stored"].as_array_mut().into_iter().flatten())
            {
                if let Some(node) = entries
                    .get(saved["graphId"].as_str().ok_or_else(invalid)?)
                    .and_then(|m| m.get(saved["nodeId"].as_str()?))
                {
                    saved["activity"] = node.clone();
                }
            }
        }
        if !missing.is_empty() || !capped.is_empty() || self.failed > 0 || self.untested > 0 {
            report["complete"] = json!(false);
        }
        report["verification"] = json!({
            "models":self.models.len(),"passedSamples":self.passed,"failedSamples":self.failed,
            "untestedItems":self.untested,"nonstandardItems":self.nonstandard,
            "nativeCards":self.native,"inferredCards":self.inferred,
            "history":{"minutes":history::MINUTES,"graphs":self.graphs.len(),"unavailable":missing,"limited":capped}
        });
        report["checkedAt"] = json!(WallClock.millis());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_readable_property_does_not_grant_trigger_or_output() {
        let mut item = json!({"unconfirmedCards":["deviceInput","deviceGet","deviceOutput"],
            "local":{"read":"received","hubRead":true,"hubPush":false,"subscriptionsVerified":true,
                "routeSource":"inferred_native_mips"}});
        let passed = vec![json!("deviceGet"), json!("deviceInput")];
        assert_eq!(
            recommended(&item, &passed, "unconfirmedCards", true),
            vec![json!("deviceGet")]
        );
        item["local"]["routeSource"] = Value::Null;
        assert!(recommended(&item, &passed, "unconfirmedCards", true).is_empty());
        assert!(address(&json!({"siid":1,"piid":1,"eiid":1})).is_none());
    }
}
