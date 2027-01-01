//! Iterative strongly connected components on property/variable addresses.
//! Two unrelated branches in the same rule do not make a feedback edge.
use super::report;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Cycles<'a> {
    edges: BTreeMap<String, BTreeMap<String, (&'a str, &'a Value)>>,
}

impl<'a> Cycles<'a> {
    pub fn add(&mut self, source: String, target: &str, rule: &'a str, node: &'a Value) {
        self.edges
            .entry(source)
            .or_default()
            .entry(target.into())
            .or_insert((rule, node));
    }
    pub fn inspect(&self, rules: &Value, out: &mut Vec<Value>) {
        let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for root in self.edges.keys() {
            let mut stack = vec![(root, false)];
            while let Some((v, leaving)) = stack.pop() {
                if leaving {
                    order.push(v.as_str());
                    continue;
                }
                if !seen.insert(v) {
                    continue;
                }
                stack.push((v, true));
                if let Some(next) = self.edges.get(v) {
                    for u in next.keys() {
                        reverse.entry(u).or_default().push(v);
                        stack.push((u, false));
                    }
                }
            }
        }
        let mut used = BTreeSet::new();
        for root in order.into_iter().rev() {
            if !used.insert(root) {
                continue;
            }
            let mut members = BTreeSet::new();
            let mut pending = vec![root];
            while let Some(v) = pending.pop() {
                members.insert(v);
                for &u in reverse.get(v).into_iter().flatten() {
                    if used.insert(u) {
                        pending.push(u);
                    }
                }
            }
            if members.len() == 1 && !self.edges.get(root).is_some_and(|t| t.contains_key(root)) {
                continue;
            }
            let mut ids = BTreeSet::new();
            let mut steps = vec![];
            let mut count = 0;
            for from in &members {
                for (to, (id, node)) in self.edges.get(*from).into_iter().flatten() {
                    if members.contains(to.as_str()) {
                        ids.insert(*id);
                        count += 1;
                        if steps.len() < 64 {
                            steps.push(json!({"from":from,"to":to,"ruleId":id,"node":node}));
                        }
                    }
                }
            }
            let mut row = report(rules, &ids);
            row["steps"] = json!(steps);
            row["edgeCount"] = json!(count);
            row["stepsTruncated"] = json!(count > steps.len());
            super::alert(
                out,
                "potential_feedback",
                90,
                "设备属性或变量变化沿连线触发写入，依赖关系形成回路。请核对条件、原值过滤和延时。",
                row,
            );
        }
    }
}
