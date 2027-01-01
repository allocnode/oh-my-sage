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
    timed_queries: usize,
    hidden_native: usize,
    local_only: usize,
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
    card != "deviceOutput"
        && local["routeSource"] == "inferred_native_mips"
        && local["hubRead"] == true
        && (!card.starts_with("deviceInput")
            || (local["hubPush"] == true && local["subscriptionsVerified"] == true))
}

// Only a persistent state is suitable for periodic checks. Events can be
// lost between checks and must never be treated as readable properties.
fn timed_query(item: &Value, native: &[Value], inferred: &[Value]) -> bool {
    let has = |card: &str| native.iter().chain(inferred).any(|v| v == card);
    item["piid"].is_number()
        && has("deviceGet")
        && !has("deviceInput")
        && (item["access"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|r| r == "notify"))
            || item["local"]["hubPush"] == false
            || item["reasons"]
                .as_array()
                .is_some_and(|r| r.iter().any(|v| v == "no_push")))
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
    fn model_samples(&self) -> Value {
        let mut passed = 0;
        let mut failed = 0;
        for checks in self.models.values().flat_map(|model| model.values()) {
            passed += checks["passed"].as_array().map_or(0, Vec::len);
            failed += checks["failed"].as_object().map_or(0, serde_json::Map::len);
        }
        json!({"passed":passed,"failed":failed})
    }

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
                if item["visibility"] == "nonstandard" && !native.is_empty() {
                    self.hidden_native += 1;
                }
                if item["localControl"] == "authorized"
                    && !native.iter().any(|c| c == "deviceOutput")
                {
                    item["localControlCandidate"] = json!(true);
                    self.local_only += 1;
                }
                self.native += native.len();
                self.inferred += inferred.len();
                if timed_query(item, &native, &inferred) {
                    item["timedQueryCandidate"] = json!(true);
                    self.timed_queries += 1;
                }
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
        // The paired server can summarize all graphs with one log read.
        // Old servers return formatted text, which needs a graph filter.
        let activity = if !shared && self.graphs.len() > 1 {
            history::summary(client).await
        } else {
            None
        };
        for (graph, nodes) in &self.graphs {
            let result = if let Some(all) = &activity {
                history::project(all, graph, nodes)
            } else {
                history::read(client, graph, nodes, shared).await
            };
            if let Some((counts, limited)) = result {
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
            "modelSamples":self.model_samples(),
            "untestedItems":self.untested,"nonstandardItems":self.nonstandard,
            "nonstandardNativeItems":self.hidden_native, "localControlCandidates":self.local_only,
            "nativeCards":self.native,"inferredCards":self.inferred,
            "timedQueryCandidates":self.timed_queries,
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
    fn separate_device_coverage_from_distinct_model_checks() {
        let mut checks = Checks::default();
        checks.models.insert(
            "one".into(),
            HashMap::from([(
                (1, "piid", 2),
                json!({"passed":["deviceGet"],"failed":{"deviceInput":"x"}}),
            )]),
        );
        for _ in 0..2 {
            let mut row = json!({"evidence":{"items":[{"siid":1,"piid":2}]}});
            checks.inspect(&json!({"urn":"one"}), &mut row).unwrap();
        }
        assert_eq!((checks.passed, checks.failed), (2, 2));
        assert_eq!(checks.model_samples(), json!({"passed":1,"failed":1}));
    }
    #[test]
    fn prefer_a_verified_nonstandard_output_to_a_local_candidate() {
        let mut checks = Checks::default();
        checks.models.insert(
            "lamp".into(),
            HashMap::from([(
                (2, "piid", 1),
                json!({"passed":["deviceOutput"],"failed":{}}),
            )]),
        );
        let mut item = json!({"siid":2,"piid":1,"visibility":"nonstandard","localControl":"authorized","cards":["deviceOutput"]});
        let mut row = json!({"evidence":{"items":[item]}});
        checks.inspect(&json!({"urn":"lamp"}), &mut row).unwrap();
        assert_eq!((checks.hidden_native, checks.local_only), (1, 0));
        item["cards"] = json!([]);
        row["evidence"]["items"][0] = item;
        checks.inspect(&json!({"urn":"lamp"}), &mut row).unwrap();
        assert_eq!((checks.hidden_native, checks.local_only), (1, 1));
        assert_eq!(row["evidence"]["items"][0]["localControlCandidate"], true);
    }

    #[test]
    fn no_polling_for_events_or_an_unknown_push_route() {
        let query = vec![json!("deviceGet")];
        let mut p = json!({"piid":1,"access":["read","notify"]});
        assert!(!timed_query(&p, &query, &[]));
        p["local"] = json!({"hubPush":false});
        assert!(timed_query(&p, &[], &query));
        assert!(!timed_query(&p, &query, &[json!("deviceInput")]));
        assert!(!timed_query(
            &json!({"eiid":1,"local":{"hubPush":false}}),
            &query,
            &[]
        ));
    }
    #[test]
    fn a_readable_property_does_not_grant_trigger_or_output() {
        let mut item = json!({"unconfirmedCards":["deviceInput","deviceGet","deviceOutput"],
            "local":{"read":"received","hubRead":true,"hubPush":false,"subscriptionsVerified":true,
                "routeSource":"inferred_native_mips"}});
        let passed = vec![
            json!("deviceGet"),
            json!("deviceInput"),
            json!("deviceOutput"),
        ];
        assert_eq!(
            recommended(&item, &passed, "unconfirmedCards", true),
            vec![json!("deviceGet")]
        );
        item["local"]["routeSource"] = Value::Null;
        assert!(recommended(&item, &passed, "unconfirmedCards", true).is_empty());
        assert!(address(&json!({"siid":1,"piid":1,"eiid":1})).is_none());
    }
}
