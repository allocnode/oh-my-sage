//! Local diagnostics over an already-fetched set of full rule graphs.
mod cycles;
mod guard;
mod net;

use crate::same_value;
use cycles::Cycles;
use guard::Guards;
use net::Net;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn part(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && !s.contains('/') && s.len() <= 256)
}
fn property(p: &Value) -> Option<String> {
    let did = part(&p["did"])?;
    let siid = p["siid"].as_u64()?;
    let piid = p["piid"].as_u64()?;
    Some(format!("device/{}/{siid}/{piid}", json!(did)))
}
fn variable(rule: &str, p: &Value) -> Option<String> {
    let id = part(&p["id"])?;
    let scope = match p.get("scope") {
        Some(v) => part(v)?,
        None => rule,
    };
    Some(format!("variable/{scope}/{id}"))
}
fn name<'a>(rules: &'a Value, id: &'a str) -> &'a str {
    rules[id]["name"].as_str().unwrap_or(id)
}
fn report(rules: &Value, ids: &BTreeSet<&str>) -> Value {
    let names = ids.iter().map(|id| name(rules, id)).collect::<Vec<_>>();
    json!({"rules":names,"ruleIds":ids})
}
fn alert(out: &mut Vec<Value>, kind: &str, rank: u32, reason: &str, mut row: Value) {
    row["rank"] = json!(rank);
    row["severity"] = json!(match rank {
        80.. => "high",
        40.. => "medium",
        _ => "low",
    });
    row["type"] = json!(kind);
    row["reason"] = json!(reason);
    out.push(row);
}

fn targets(rule: &str, n: &Value) -> Vec<String> {
    let p = &n["props"];
    let key = match n["type"].as_str() {
        Some("deviceOutput") => property(p),
        Some("deviceInputSetVar") if p["arguments"].is_array() => {
            return p["arguments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| variable(rule, a))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        Some("deviceInputSetVar" | "deviceGetSetVar" | "varSetNumber" | "varSetString") => {
            variable(rule, p)
        }
        _ => None,
    };
    key.into_iter().collect()
}

fn constant(n: &Value) -> Option<Value> {
    let p = &n["props"];
    let literal = if matches!(n["type"].as_str(), Some("varSetNumber" | "varSetString")) {
        let [item] = p["elements"].as_array()?.as_slice() else {
            return None;
        };
        if item["type"] != "const" {
            return None;
        }
        let v = &item["value"];
        if n["type"] == "varSetNumber"
            && let Some(raw) = v.as_str()
        {
            return raw
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .map(|x| json!(x));
        }
        v
    } else {
        &p["value"]
    };
    (literal.is_boolean() || literal.is_number() || literal.is_string()).then(|| literal.clone())
}

struct Writer<'a> {
    rule: &'a str,
    node: &'a Value,
    constant: Option<Value>,
    guards: Guards<'a>,
}
impl Writer<'_> {
    fn detail(&self, rules: &Value) -> Value {
        // Do not copy text constants (potential messages or private names)
        // from an exported graph into a diagnostic.
        json!({"rule":name(rules,self.rule),"ruleId":self.rule,"node":self.node,
            "constant":self.constant.as_ref().filter(|c| !c.is_string())})
    }
}

#[derive(Default)]
struct Findings {
    alerts: Vec<Value>,
    excluded: Vec<Value>,
    partial: bool,
}

impl Findings {
    fn shared(&mut self, rules: &Value, target: &str, rows: &[Writer<'_>], budget: &mut usize) {
        if rows.len() < 2 || rows.iter().all(|w| w.rule == rows[0].rule) {
            return;
        }
        let mut eligible = BTreeSet::new();
        let mut opposing = false;
        let mut evidence = BTreeSet::new();
        let mut skipped = 0;
        for (i, a) in rows.iter().enumerate() {
            for (j, b) in rows[..i].iter().enumerate() {
                if *budget == 0 {
                    self.partial = true;
                    return;
                }
                *budget -= 1;
                if a.rule == b.rule {
                    continue;
                }
                if let Some(reason) = a.guards.exclusive(&b.guards) {
                    skipped += 1;
                    evidence.insert(reason);
                    continue;
                }
                eligible.insert(i);
                eligible.insert(j);
                if let (Some(x), Some(y)) = (&a.constant, &b.constant) {
                    opposing |= !same_value(x, y);
                }
            }
        }
        if skipped > 0 {
            self.excluded
                .push(json!({"target":target,"pairs":skipped,"reason":evidence}));
        }
        if eligible.is_empty() {
            return;
        }
        let writers = eligible
            .iter()
            .map(|&i| rows[i].detail(rules))
            .collect::<Vec<_>>();
        let ids = eligible.iter().map(|&i| rows[i].rule).collect();
        let mut row = report(rules, &ids);
        row["target"] = json!(target);
        row["writers"] = Value::Array(writers);
        row["exclusivePairs"] = json!(skipped);
        if opposing {
            alert(
                &mut self.alerts,
                "different_values",
                85,
                "不同规则写入不同常量，未发现足以排除重叠的条件。",
                row,
            )
        } else {
            alert(
                &mut self.alerts,
                "shared_target",
                35,
                "不同规则写入同一目标，常量相同或取值依赖运行状态。",
                row,
            )
        }
    }
}

/// Inspect full gateway graphs without running them. Always derive revision
/// hashes from the same graph as the cards, including unsaved edits.
pub fn analyze(graphs: &[Value]) -> Value {
    let mut rules = serde_json::Map::new();
    let mut incomplete = false;
    let mut seen = BTreeSet::new();
    for raw in graphs {
        let Ok(graph) = crate::model::Graph::try_from(raw.clone()) else {
            incomplete = true;
            continue;
        };
        let id = graph.id().to_owned();
        if !seen.insert(id.clone()) {
            incomplete = true;
            rules.remove(&id);
            continue;
        }
        if !graph.enabled() {
            continue;
        }
        let hash = graph.revisions().map(|r| r.hash).ok();
        incomplete |= hash.is_none();
        let mut row = json!({"name":graph.name(),"hash":hash});
        row["graph"] = graph.into_raw();
        rules.insert(id, row);
    }
    let enabled = rules.len();
    let mut report = inspect(&Value::Object(rules));
    report["enabled"] = json!(enabled);
    if incomplete {
        report["incomplete"] = json!(true);
    }
    report
}

fn inspect(rules: &Value) -> Value {
    let mut result = Findings::default();
    let mut revisions: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut clocks: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let mut writers: BTreeMap<String, Vec<Writer<'_>>> = BTreeMap::new();
    let mut cycles = Cycles::default();
    let mut listeners: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let mut dependencies = Vec::new();
    let mut budget = 500_000usize;
    for (id, r) in rules.as_object().into_iter().flatten() {
        if r["graph"]["cfg"]["enable"] != true {
            continue;
        }
        if let Some(hash) = r["hash"].as_str().filter(|v| !v.is_empty()) {
            revisions.entry(hash).or_default().insert(id);
        }
        let Some(cards) = r["graph"]["nodes"].as_array() else {
            result.partial = true;
            continue;
        };
        let net = Net::new(id, cards);
        result.partial |= !net.reliable;
        for (i, n) in cards.iter().enumerate() {
            let p = &n["props"];
            let kind = n["type"].as_str();
            let card = || json!({"rules":[name(rules,id)],"ruleIds":[id],"node":n["id"]});
            if matches!(
                kind,
                Some("deviceGet" | "varGet" | "varChange" | "deviceInput")
            ) && p["operator"] == "between"
                && p["v1"]
                    .as_f64()
                    .zip(p["v2"].as_f64())
                    .is_some_and(|(lo, hi)| lo > hi)
            {
                alert(
                    &mut result.alerts,
                    "inverted_range",
                    100,
                    "区间下限大于上限。",
                    card(),
                )
            }
            if net.dead(i) {
                alert(
                    &mut result.alerts,
                    "unreachable",
                    75,
                    "从触发源沿连线无法到达这张卡片的触发端。",
                    card(),
                );
                continue;
            }
            if let Some(source) = net::event_source(id, n) {
                listeners.entry(source).or_default().insert(id);
            }
            if kind == Some("alarmClock") {
                if let Ok(clock) = crate::revision::canonical(p) {
                    clocks.entry(clock).or_default().insert(id);
                } else {
                    result.partial = true;
                }
            }
            for address in targets(id, n) {
                if let Some(sources) = net.triggers(i, &mut budget) {
                    for source in sources {
                        cycles.add(source, &address, id, &n["id"]);
                    }
                } else {
                    result.partial = true;
                }
                writers.entry(address).or_default().push(Writer {
                    rule: id,
                    node: &n["id"],
                    constant: constant(n),
                    guards: net.guards(i),
                });
            }
        }
    }
    let mut pairs = 200_000usize;
    for (target, rows) in writers {
        result.shared(rules, &target, &rows, &mut pairs);
        // One dependency per pair and signal, not per combination of cards.
        let Some(readers) = listeners.get(&target) else {
            continue;
        };
        let sources = rows.iter().map(|r| r.rule).collect::<BTreeSet<_>>();
        'sources: for from in sources {
            for &to in readers {
                if from == to {
                    continue;
                }
                if dependencies.len() >= 2048 {
                    result.partial = true;
                    break 'sources;
                }
                dependencies.push(json!({"fromRuleId":from,"fromRule":name(rules,from),
                    "toRuleId":to,"toRule":name(rules,to),"target":target}));
            }
        }
    }
    cycles.inspect(rules, &mut result.alerts);
    for ids in revisions.values().filter(|s| s.len() > 1) {
        alert(
            &mut result.alerts,
            "same_revision",
            65,
            "规则内容版本相同，请检查是否重复启用。",
            report(rules, ids),
        );
    }
    for ids in clocks.values().filter(|s| s.len() > 1) {
        alert(
            &mut result.alerts,
            "same_clock",
            20,
            "多条规则使用相同的定时条件。",
            report(rules, ids),
        );
    }
    result
        .alerts
        .sort_by_key(|v| std::cmp::Reverse(v["rank"].as_u64()));
    json!({"count":result.alerts.len(),"alerts":result.alerts,"staticOnly":true,
        "incomplete":result.partial,"dependencies":dependencies,"mutuallyExclusive":result.excluded,
        "note":"仅静态检查已启用的规则。互斥只说明同一时刻的必要条件不重叠。实际执行还取决于状态、事件顺序和设备上报。"})
}
#[cfg(test)]
mod tests;
