//! A single scheduler for a set of independent card graphs. Only explicitly
//! scoped variables and device addresses cross rule boundaries.
use super::*;
use crate::nodes::WireIndex;

#[derive(Default)]
pub(super) struct Feedback {
    pub(super) reports: VecDeque<(usize, usize)>,
    pub(super) count: usize,
    repeats: BTreeMap<usize, (u64, usize)>,
}

impl Feedback {
    // A bounded chain may legitimately visit a writer multiple times (e.g.
    // a counter). Flag only repeated changes without virtual time advancing.
    pub(super) fn cycling(&mut self, node: usize, at: u64) -> bool {
        let stamp = self.repeats.entry(node).or_default();
        if stamp.0 != at {
            *stamp = (at, 0)
        }
        stamp.1 += 1;
        stamp.1 > 64
    }
}

impl Engine<'_> {
    pub(super) fn stop_joint(&mut self, i: usize, code: &'static str) {
        self.warn(i, code);
        self.jobs.clear();
        self.pulses.clear();
        self.pending.clear();
        if let Some(feedback) = &mut self.feedback {
            feedback.reports.clear();
        }
    }

    // Finish synchronous commands before accepting the simulated report. Writes
    // that produce the same value do not trigger a second notification. An
    // action (aiid) has no predictable property effect and is never replayed.
    pub(super) fn apply_feedback(&mut self) -> Result<()> {
        let feedback = self.feedback.as_mut().expect("joint rehearsal");
        let (node, k) = feedback.reports.pop_front().expect("queued report");
        let report = &self.actions[k];
        let key = address(report, "piid").expect("validated write");
        if self
            .devices
            .get(&key)
            .is_some_and(|v| same_value(v, &report["value"]))
        {
            return Ok(());
        }
        if feedback.cycling(node, self.at) {
            self.stop_joint(node, "feedback_cycle");
            return Ok(());
        }
        feedback.count += 1;
        let report = report.clone();
        self.log(node, "assumed_feedback", json!(k));
        self.change_property(&report, false)
    }
}

struct Plan {
    cards: Vec<Value>,
    rules: Vec<Value>,
    // Each internal id is a dense card index. Never split user-supplied ids.
    nodes: Vec<(usize, String)>,
    ids: BTreeMap<(usize, String), String>,
    rules_by_id: BTreeMap<String, usize>,
}
impl Plan {
    fn compile(graphs: &[Value]) -> Result<Self> {
        let mut plan = Self {
            cards: vec![],
            rules: vec![],
            nodes: vec![],
            ids: BTreeMap::new(),
            rules_by_id: BTreeMap::new(),
        };
        for (index, graph) in graphs.iter().enumerate() {
            let graph = graph.get("graph").unwrap_or(graph);
            let id = short(&graph["id"]).ok_or(msg("缺少规则名称或编号", "missing graph id"))?;
            if plan.rules_by_id.insert(id.into(), index).is_some() {
                return Err(msg("请勿重复选择同一条规则", "duplicate rule").into());
            }
            let name = short(&graph["cfg"]["userData"]["name"]).unwrap_or(id);
            let disabled = graph["cfg"]["enable"] == false;
            plan.rules
                .push(json!({"id":id,"name":name,"disabled":disabled,"actionCount":0}));
            if disabled {
                continue;
            }
            let cards = graph["nodes"]
                .as_array()
                .filter(|a| !a.is_empty() && a.len() + plan.nodes.len() <= LIMIT_NODES)
                .ok_or(msg(
                    "规则缺少卡片，或所选规则合计超过 2048 张卡片",
                    "empty rule or too many cards",
                ))?;
            let wires = WireIndex::new(cards);
            for card in cards {
                let node = short(&card["id"]).ok_or(msg("缺少卡片编号", "missing card id"))?;
                let key = (index, node.to_owned());
                if plan
                    .ids
                    .insert(key.clone(), plan.nodes.len().to_string())
                    .is_some()
                {
                    return Err(msg("卡片编号重复", "duplicate node id").into());
                }
                plan.nodes.push(key);
            }
            for original in cards {
                let mut card = original.clone();
                card["id"] = json!(plan.resolve(index, &original["id"])?);
                for connections in card
                    .get_mut("outputs")
                    .and_then(Value::as_object_mut)
                    .into_iter()
                    .flat_map(|x| x.values_mut())
                {
                    for target in connections.as_array_mut().into_iter().flatten() {
                        let invalid =
                            msg("找不到规则内的连线目标", "invalid wire target within rule");
                        let wire = target.as_str().ok_or(invalid)?;
                        let old = wires.destination(wire).ok_or(invalid)?;
                        let new = plan.ids.get(&(index, old.to_owned())).ok_or(invalid)?;
                        *target = json!(format!("{new}{}", &wire[old.len()..]));
                    }
                }
                plan.cards.push(card);
            }
        }
        Ok(plan)
    }
    fn resolve(&self, index: usize, node: &Value) -> Result<&str> {
        let id = short(node).ok_or(msg("缺少卡片编号", "missing node id"))?;
        self.ids
            .get(&(index, id.into()))
            .map(String::as_str)
            .ok_or_else(|| msg("没有找到规则中的卡片", "unknown card in rule").into())
    }
    fn rule(&self, id: &str) -> Result<usize> {
        self.rules_by_id
            .get(id)
            .copied()
            .ok_or_else(|| msg("没有找到指定规则", "unknown rule").into())
    }
    fn scenario(&self, s: &mut Value) -> Result<()> {
        let invalid = msg("预演场景无效", "invalid joint scenario");
        let s = s.as_object_mut().ok_or(invalid)?;
        if let Some(events) = s.get_mut("events") {
            let events = events.as_array_mut().ok_or(invalid)?;
            for event in events.iter_mut() {
                let index = match event.get("ruleId") {
                    Some(id) if event.get("node").is_some() => {
                        self.rule(short(id).ok_or(invalid)?)?
                    }
                    Some(_) => return Err(invalid.into()),
                    None => 0,
                };
                if let Some(node) = event.get("node") {
                    if self.rules[index]["disabled"] == true {
                        *event = Value::Null;
                    } else {
                        event["node"] = json!(self.resolve(index, node)?);
                    }
                } else if !event.is_object() {
                    return Err(invalid.into());
                }
            }
            events.retain(|v| !v.is_null());
        }
        let extra = s.remove("ruleRegisters");
        if extra.is_some() || s.get("initial").and_then(|v| v.get("registers")).is_some() {
            let initial = s
                .entry("initial")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or(invalid)?;
            let mut regs = serde_json::Map::new();
            let mut append = |index: usize, values: &Value| -> Result<()> {
                if self.rules[index]["disabled"] == true {
                    return Ok(());
                }
                for (id, val) in values.as_object().ok_or(invalid)? {
                    let key = self.resolve(index, &json!(id))?;
                    if regs.insert(key.to_owned(), val.clone()).is_some() {
                        return Err(invalid.into());
                    }
                }
                Ok(())
            };
            if let Some(v) = initial.remove("registers") {
                append(0, &v)?;
            }
            if let Some(extra) = extra {
                for (id, values) in extra.as_object().ok_or(invalid)? {
                    append(self.rule(id)?, values)?;
                }
            }
            initial.insert("registers".into(), Value::Object(regs));
        }
        Ok(())
    }
    fn label(&mut self, report: &mut Value) -> Result<()> {
        for field in ["actions", "timeline", "warnings", "timers"] {
            for row in report[field].as_array_mut().into_iter().flatten() {
                let (index, id) = row["node"]
                    .as_str()
                    .and_then(|v| v.parse::<usize>().ok())
                    .and_then(|i| self.nodes.get(i))
                    .ok_or(msg(
                        "无法识别预演结果中的卡片",
                        "unrecognized card in rehearsal output",
                    ))?;
                let meta = &mut self.rules[*index];
                row["node"] = json!(id);
                row["ruleId"] = meta["id"].clone();
                row["ruleName"] = meta["name"].clone();
                if field == "actions" {
                    meta["actionCount"] = json!(meta["actionCount"].as_u64().unwrap() + 1);
                }
            }
        }
        // Single-rule coverage refers to private dense card ids.
        report.as_object_mut().unwrap().remove("coverage");
        report["rules"] = Value::Array(std::mem::take(&mut self.rules));
        Ok(())
    }
}

/// Rehearse selected graphs on one virtual clock. The first rule owns plain
/// node events and register seeds. Feedback is hypothetical, never evidence
/// that a physical device accepted a command.
pub fn joint(graphs: Vec<Value>, mut scenario: Value) -> Result<Value> {
    if !(2..=64).contains(&graphs.len()) {
        return Err(msg("请选择 2 至 64 条规则", "select 2 to 64 rules").into());
    }
    let graphs = Value::Array(graphs);
    bounded(&graphs, 8 * 1024 * 1024)?;
    bounded(&scenario, 2 * 1024 * 1024)?;
    let mut plan = Plan::compile(graphs.as_array().unwrap())?;
    plan.scenario(&mut scenario)?;
    let disabled = plan.cards.is_empty();
    if disabled {
        plan.cards.push(json!({"type":"nop","id":"0"}));
    }
    let graph = json!({"nodes":std::mem::take(&mut plan.cards)});
    let mut engine = Engine::new(&graph, &scenario)?;
    engine.feedback = Some(Feedback::default());
    let mut report = engine.run(disabled)?;
    if disabled {
        report["cards"] = json!(0)
    }
    plan.label(&mut report)?;
    if let Some(expect) = scenario.get("expect") {
        if expect.as_array().is_some_and(|list| {
            list.iter()
                .any(|v| v.get("branch").is_some() || v["action"].get("node").is_some())
        }) {
            return Err(msg(
                "联合预演请按设备或变量指定预期结果",
                "joint assertions require a device or variable",
            )
            .into());
        }
        report["assertions"] = assessment::assertions(&report, Some(expect))?;
    }
    Ok(report)
}
