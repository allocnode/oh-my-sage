use super::{LIMIT_NODES, Result, short};
use crate::language::msg;
use crate::nodes::{self, Inputs, WireIndex};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Signals<'a> = BTreeMap<&'a str, Vec<(usize, &'a str)>>;

pub(super) struct Net<'a> {
    pub cards: &'a [Value],
    pub ids: BTreeMap<&'a str, usize>,
    pub signals: Vec<Signals<'a>>,
    pub inputs: Vec<Vec<usize>>,
    pub order: Vec<usize>,
    pub unknown: Vec<(usize, &'static str)>,
}

fn numbered(port: &str) -> bool {
    port.strip_prefix("input")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

fn holds(kind: &str, port: &str) -> bool {
    matches!(
        (kind, port),
        ("condition", "condition") | ("statusLast" | "logicNot", "input")
    ) || matches!(kind, "logicOr" | "logicAnd") && numbered(port)
}

fn is_state(n: &Value) -> bool {
    matches!(
        n["type"].as_str(),
        Some(
            "timeRange"
                | "logicOr"
                | "logicAnd"
                | "logicNot"
                | "register"
                | "varChange"
                | "counter"
                | "statusLast"
        )
    ) || (n["type"] == "deviceInput" && n["props"]["piid"].is_number())
}

impl<'a> Net<'a> {
    pub fn new(graph: &'a Value) -> Result<Self> {
        let cards = graph["nodes"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= LIMIT_NODES)
            .ok_or(msg(
                "规则的 nodes 必须是包含 1 到 2048 张卡片的数组",
                "expected a nonempty bounded graph.nodes array",
            ))?;
        let mut ids = BTreeMap::new();
        let mut unknown = Vec::new();
        for (i, n) in cards.iter().enumerate() {
            let id =
                short(&n["id"]).ok_or(msg("卡片 ID 缺失或无效", "missing or invalid card ID"))?;
            if ids.insert(id, i).is_some() {
                return Err(msg("卡片 ID 重复", "duplicate card ID").into());
            }
            let kind = short(&n["type"])
                .ok_or(msg("卡片类型缺失或无效", "missing or invalid card type"))?;
            if nodes::lookup(kind).is_none() {
                unknown.push((i, "unsupported_card"));
            }
            if n.get("inputs").is_some_and(|x| !x.is_object())
                || n.get("outputs").is_some_and(|x| !x.is_object())
            {
                return Err(msg(
                    "卡片的输入和输出必须为对象",
                    "expected input and output objects",
                )
                .into());
            }
        }
        let wires = WireIndex::new(cards);
        let mut signals = vec![BTreeMap::new(); cards.len()];
        let mut inputs = vec![Vec::new(); cards.len()];
        let mut occupied = BTreeSet::new();
        let mut dependent = vec![Vec::new(); cards.len()];
        let mut edges = 0;
        for (i, n) in cards.iter().enumerate() {
            let source = n["type"].as_str().and_then(nodes::lookup);
            for (out, values) in n["outputs"].as_object().into_iter().flatten() {
                if out.is_empty() || out.len() > 128 {
                    return Err(msg("输出端口无效", "invalid output port").into());
                }
                let values = values.as_array().ok_or(msg(
                    "输出必须是连线字符串数组",
                    "output must contain wire strings",
                ))?;
                if source.is_some_and(|c| {
                    !c.outputs.contains(&out.as_str())
                        && !(c.name == "modeSwitch"
                            && out
                                .strip_prefix("output")
                                .is_some_and(|p| p.parse::<usize>().is_ok()))
                }) && !values.is_empty()
                {
                    unknown.push((i, "unsupported_output"));
                    continue;
                }
                for raw in values {
                    edges += 1;
                    if edges > 16_384 {
                        return Err(msg("连线过多", "too many wires").into());
                    }
                    let wire = raw.as_str().ok_or(msg("连线目标无效", "invalid target"))?;
                    let dest = wires.destination(wire).ok_or(msg(
                        "无法唯一确定目标卡片 ID 或端口",
                        "ambiguous target ID or port",
                    ))?;
                    let k = *ids.get(dest).ok_or(msg(
                        "连线指向不存在的卡片",
                        "wire references a missing card",
                    ))?;
                    let target = &cards[k];
                    let Some(def) = target["type"].as_str().and_then(nodes::lookup) else {
                        continue;
                    };
                    let port = if dest == wire {
                        def.primary().ok_or(msg(
                            "连线需明确指定目标输入端口",
                            "wire needs an explicit input port",
                        ))?
                    } else {
                        &wire[dest.len() + 1..]
                    };
                    if !match def.inputs {
                        Inputs::Fixed(ports) => ports.contains(&port),
                        Inputs::Numbered => numbered(port),
                    } {
                        return Err(msg(
                            "目标卡片不支持该输入端口",
                            "unsupported input on target card",
                        )
                        .into());
                    }
                    if holds(def.name, port) {
                        if !occupied.insert((k, port)) {
                            return Err(msg(
                                "同一个状态输入连接了多个来源",
                                "ambiguous multiple drivers of one state input",
                            )
                            .into());
                        }
                        if !is_state(n) || out != "output" {
                            unknown.push((i, "event_cannot_supply_state"));
                        }
                        inputs[k].push(i);
                        dependent[i].push(k);
                    } else {
                        signals[i]
                            .entry(out.as_str())
                            .or_insert_with(Vec::new)
                            .push((k, port));
                    }
                }
            }
        }
        // Only combinational state edges must be acyclic. Feedback through
        // events, delays or register updates uses a bounded work queue.
        let mut left = inputs.iter().map(Vec::len).collect::<Vec<_>>();
        let mut ready = (0..cards.len())
            .filter(|&k| left[k] == 0)
            .collect::<VecDeque<_>>();
        let mut order = Vec::new();
        let mut seen = 0;
        while let Some(i) = ready.pop_front() {
            seen += 1;
            if matches!(
                cards[i]["type"].as_str(),
                Some("logicOr" | "logicAnd" | "logicNot" | "statusLast")
            ) {
                order.push(i)
            }
            for &k in &dependent[i] {
                left[k] -= 1;
                if left[k] == 0 {
                    ready.push_back(k)
                }
            }
        }
        if seen != cards.len() {
            return Err(msg(
                "状态输入形成循环，无法确定计算顺序",
                "state cycle has no deterministic evaluation order",
            )
            .into());
        }
        Ok(Self {
            cards,
            ids,
            signals,
            inputs,
            order,
            unknown,
        })
    }
}
