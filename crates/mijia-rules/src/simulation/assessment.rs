use super::*;

pub(super) fn outstanding(engine: &Engine<'_>) -> Vec<Value> {
    let mut deadlines = vec![];
    for (idx, s) in engine.states.iter().enumerate() {
        let card = &engine.net.cards[idx];
        let time = s.pending.map(|p| p.0).or_else(|| {
            let started = s.sequence?;
            let due = started.saturating_add(unsigned(&card["props"]["timeout"])?);
            (due > engine.clock.until).then_some(due)
        });
        if let Some(due) = time {
            deadlines.push(json!({"node":card["id"],"type":card["type"],"dueMs":due,"remainingMs":due.saturating_sub(engine.clock.until)}))
        }
    }
    deadlines
}

pub(super) fn coverage(engine: &Engine<'_>) -> Value {
    let mut branches = vec![];
    let mut missed = vec![];
    let mut total = 0;
    let mut nodes = vec![];
    let mut unseen = vec![];
    for (i, c) in engine.net.cards.iter().enumerate() {
        if c["type"] == "nop" {
            continue;
        }
        if engine.touched.contains(&i) {
            nodes.push(&c["id"])
        } else {
            unseen.push(&c["id"])
        }
        let fixed: &[&str] = match c["type"].as_str() {
            Some("condition") => &["met", "unmet"],
            Some("deviceGet" | "varGet") => &["output", "output2"],
            _ => &[],
        };
        let mut ports = BTreeSet::from_iter(fixed.iter().copied());
        ports.extend(engine.net.signals[i].keys().copied());
        if c["type"] == "modeSwitch" {
            ports.extend(
                c["outputs"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys().map(String::as_str)),
            );
        }
        for p in ports {
            total += 1;
            let entry = json!([c["id"], p]);
            if engine.fired.contains(&(i, p.into())) {
                branches.push(entry)
            } else {
                missed.push(entry)
            }
        }
    }
    json!({"nodes":nodes,"unvisited":unseen,"covered":branches,"uncovered":missed,"branches":total,
        "note":msg("卡片访问包含状态更新，分支覆盖按发出信号的输出端口计数。","Card visits include state updates. Branch coverage counts emitted output ports.")})
}

pub(super) fn differences(a: &Value, b: &Value) -> Vec<Value> {
    let keys = |v: &Value| {
        v.as_object()
            .into_iter()
            .flat_map(|m| m.keys().cloned())
            .collect::<Vec<_>>()
    };
    keys(a)
        .into_iter()
        .chain(keys(b))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| !same_value(&a[k], &b[k]))
        .map(|k| json!({"variable":k,"before":a[&k],"after":b[&k]}))
        .collect()
}

// Match partial intents, preserving type, with inclusive time bounds. A test
// without explicit expectations is exploratory and can never claim success.
pub(super) fn assertions(run: &Value, spec: Option<&Value>) -> Result<Value> {
    let Some(spec) = spec else {
        return Ok(json!({"count":0,"passed":null,"results":[]}));
    };
    let tests = spec
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 128)
        .ok_or(msg("预期结果列表无效", "invalid assertions"))?;
    let mut rows = vec![];
    let intents = run["actions"].as_array().unwrap();
    for (i, t) in tests.iter().enumerate() {
        let fields = t
            .as_object()
            .ok_or(msg("每项预期结果必须是对象", "expected assertion object"))?;
        let observed;
        let matched = if let Some(a) = t.get("action") {
            let criteria = a
                .as_object()
                .filter(|m| {
                    m.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "did" | "siid" | "piid" | "aiid" | "value" | "ins" | "node" | "at"
                        )
                    })
                })
                .ok_or(msg("动作匹配条件无效", "invalid action matcher"))?;
            if !fields
                .keys()
                .all(|k| matches!(k.as_str(), "action" | "count" | "fromMs" | "toMs"))
            {
                return Err(msg("预期结果包含未知字段", "unknown assertion field").into());
            }
            let from = t
                .get("fromMs")
                .map_or(Some(0), unsigned)
                .ok_or(msg("fromMs 无效", "invalid fromMs"))?;
            let to = t
                .get("toMs")
                .map_or_else(|| unsigned(&run["untilMs"]), unsigned)
                .ok_or(msg("toMs 无效", "invalid toMs"))?;
            if to < from || Some(to) > unsigned(&run["untilMs"]) {
                return Err(msg(
                    "检查时段超出预演范围",
                    "assertion outside observation window",
                )
                .into());
            }
            let count =
                unsigned(&t["count"]).ok_or(msg("请填写预计动作次数", "expected intent count"))?;
            let n = intents
                .iter()
                .filter(|row| {
                    unsigned(&row["at"]).is_some_and(|at| (from..=to).contains(&at))
                        && criteria
                            .iter()
                            .all(|(k, v)| row.get(k).is_some_and(|x| same_value(x, v)))
                })
                .count();
            observed = json!(n);
            n as u64 == count
        } else if let Some(k) = t.get("variable").and_then(short) {
            if fields.len() != 2 || !scalar(&t["value"]) {
                return Err(msg("请提供预期的最终变量值", "expected final variable value").into());
            }
            observed = run["variables"][k].clone();
            same_value(&observed, &t["value"])
        } else if let Some(branch) = t.get("branch").and_then(Value::as_array) {
            if fields.len() != 1 || branch.len() != 2 || !branch.iter().all(Value::is_string) {
                return Err(
                    msg("分支请写为 [卡片 ID, 端口]", "expected branch [node,port]").into(),
                );
            }
            observed = json!(
                run["coverage"]["covered"]
                    .as_array()
                    .unwrap()
                    .contains(&t["branch"])
            );
            observed == true
        } else {
            return Err(msg("预期结果无效", "invalid assertion").into());
        };
        rows.push(json!({"index":i,"matched":matched,"observed":observed}));
    }
    let passed =
        if run["complete"] == true && run["windowSufficient"] == true && run["disabled"] != true {
            json!(rows.iter().all(|r| r["matched"] == true))
        } else {
            Value::Null
        };
    Ok(json!({"count":rows.len(),"passed":passed,"results":rows}))
}
