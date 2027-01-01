//! Resolve legacy dotted IDs the same way as rule edits. Never infer a
//! disconnected branch or an exclusive guard from an ambiguous graph.
use super::{guard::Guards, property, variable};
use crate::nodes::{self, WireIndex};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

struct Edge<'a> {
    from: usize,
    output: &'a str,
    input: &'a str,
}

pub(super) struct Net<'a> {
    pub cards: &'a [Value],
    rule: &'a str,
    incoming: Vec<Vec<Edge<'a>>>,
    reachable: Vec<bool>,
    pub(super) reliable: bool,
}

fn kind(n: &Value) -> &str {
    n["type"].as_str().unwrap_or_default()
}
fn triggering(input: &str) -> bool {
    !matches!(input, "condition" | "stop" | "zero" | "setFalse")
}

pub(super) fn event_source(rule: &str, n: &Value) -> Option<String> {
    match kind(n) {
        "deviceInput" | "deviceInputSetVar" => property(&n["props"]),
        "varChange" => variable(rule, &n["props"]),
        _ => None,
    }
}

impl<'a> Net<'a> {
    pub fn new(rule: &'a str, cards: &'a [Value]) -> Self {
        let ids = cards
            .iter()
            .enumerate()
            .filter_map(|(i, n)| Some((n["id"].as_str()?, i)))
            .collect::<BTreeMap<_, _>>();
        let wires = WireIndex::new(cards);
        let mut reliable = ids.len() == cards.len();
        let mut incoming = (0..cards.len()).map(|_| Vec::new()).collect::<Vec<_>>();
        let mut downstream = vec![vec![]; cards.len()];
        let mut reachable = vec![false; cards.len()];
        let mut seeds = VecDeque::new();
        for (i, n) in cards.iter().enumerate() {
            let t = kind(n);
            if nodes::lookup(t).is_none() {
                reliable = false;
            }
            if matches!(
                t,
                "deviceInput"
                    | "deviceInputSetVar"
                    | "varChange"
                    | "alarmClock"
                    | "timeRange"
                    | "onLoad"
            ) {
                reachable[i] = true;
                seeds.push_back(i);
            }
            for (output, wire) in nodes::links(n) {
                let Some(dest) = wires.destination(wire) else {
                    reliable = false;
                    continue;
                };
                let Some(&to) = ids.get(dest) else {
                    reliable = false;
                    continue;
                };
                let input = if dest != wire {
                    &wire[dest.len() + 1..]
                } else {
                    let Some(port) = nodes::lookup(kind(&cards[to])).and_then(|c| c.primary())
                    else {
                        reliable = false;
                        continue;
                    };
                    port
                };
                incoming[to].push(Edge {
                    from: i,
                    output,
                    input,
                });
                if triggering(input) {
                    downstream[i].push(to);
                }
            }
        }
        while let Some(i) = seeds.pop_front() {
            for &dest in &downstream[i] {
                if !reachable[dest] {
                    reachable[dest] = true;
                    seeds.push_back(dest);
                }
            }
        }
        Self {
            rule,
            cards,
            incoming,
            reachable,
            reliable,
        }
    }
    pub fn dead(&self, i: usize) -> bool {
        self.reliable
            && !self.reachable[i]
            && matches!(
                kind(&self.cards[i]),
                "deviceOutput"
                    | "deviceGet"
                    | "deviceGetSetVar"
                    | "delay"
                    | "condition"
                    | "loop"
                    | "eventSequence"
                    | "modeSwitch"
                    | "onlyNTimes"
                    | "signalOr"
                    | "varGet"
                    | "varSetNumber"
                    | "varSetString"
            )
    }

    // Only follow unique immediate causal paths. A delay can outlive the
    // condition that armed it, and a join may accept alternative sources.
    pub fn guards(&self, mut at: usize) -> Guards<'a> {
        let mut guards = Guards::default();
        if !self.reliable {
            return guards;
        }
        let mut seen = BTreeSet::new();
        let mut states = Vec::new();
        while seen.len() < 64 && seen.insert(at) {
            let mut inputs = self.incoming[at].iter().filter(|e| triggering(e.input));
            let Some(e) = inputs.next() else { break };
            if inputs.next().is_some() {
                break;
            }
            at = e.from;
            let n = &self.cards[at];
            match kind(n) {
                "deviceGet" | "varGet" if matches!(e.output, "output" | "output2") => {
                    guards.add(self.rule, n, e.output == "output")
                }
                "condition" if matches!(e.output, "met" | "unmet") => {
                    let mut state = self.incoming[at].iter().filter(|x| x.input == "condition");
                    if let Some(test) = state.next()
                        && state.next().is_none()
                        && test.output == "output"
                    {
                        states.push((test.from, e.output == "met"));
                    }
                }
                "alarmClock" | "timeRange" | "deviceInput" | "varChange"
                    if e.output == "output" =>
                {
                    guards.add(self.rule, n, true);
                    break;
                }
                "onlyNTimes" | "modeSwitch" | "signalOr" => {}
                _ => break,
            }
        }
        seen.clear();
        while let Some((i, yes)) = states.pop() {
            if seen.len() >= 64 || !seen.insert(i) {
                continue;
            }
            let n = &self.cards[i];
            let ins = &self.incoming[i];
            match (kind(n), yes) {
                ("logicNot", _) if ins.len() == 1 && ins[0].output == "output" => {
                    states.push((ins[0].from, !yes))
                }
                ("logicAnd", true) | ("logicOr", false) if ins.len() <= 64 => {
                    for e in ins.iter().filter(|e| e.output == "output") {
                        states.push((e.from, yes))
                    }
                }
                ("deviceInput" | "timeRange" | "varChange", _) => guards.add(self.rule, n, yes),
                _ => {}
            }
        }
        guards
    }

    // Trace actual event dependencies per writer. A property sampled by
    // deviceGet or used only as a condition does not itself fire a rule.
    pub fn triggers(&self, i: usize, budget: &mut usize) -> Option<BTreeSet<String>> {
        let mut todo = vec![i];
        let mut visited = BTreeSet::new();
        let mut out = BTreeSet::new();
        while let Some(k) = todo.pop() {
            if !visited.insert(k) {
                continue;
            }
            *budget = budget.checked_sub(self.incoming[k].len() + 1)?;
            let n = &self.cards[k];
            if let Some(key) = event_source(self.rule, n) {
                out.insert(key);
            }
            todo.extend(
                self.incoming[k]
                    .iter()
                    .filter(|e| triggering(e.input))
                    .map(|e| e.from),
            );
        }
        Some(out)
    }
}
