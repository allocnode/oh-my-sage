//! Deterministic, isolated Geek Edition graph rehearsal.
mod assessment;
mod clock;
mod expressions;
mod joint;
mod net;

pub use joint::joint;

use crate::{language::msg, same_value};
use clock::Clock;
use expressions::{evaluate, output_value, predicate};
use net::Net;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Result<T> = std::result::Result<T, String>;
type Variables = BTreeMap<String, Value>;
type Address = (String, u64, u64);
type Tick = (u64, u8, usize);

const LIMIT_NODES: usize = 2048;
const LIMIT_EVENTS: usize = 4096;
const LIMIT_QUEUE: usize = 100_000;
const LIMIT_ACTIONS: usize = 2_048;
const LOG_LIMIT: usize = 4096;
const WORK: usize = 5_000_000;

fn short(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

fn unsigned(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|n| (0.0..=9_007_199_254_740_991.).contains(n) && n.fract() == 0.)
            .map(|n| n as u64)
    })
}

fn port(v: &Value) -> Option<u64> {
    unsigned(v).filter(|n| *n > 0 && *n <= u32::MAX as u64)
}

fn scalar(v: &Value) -> bool {
    v.is_boolean()
        || v.as_str().is_some_and(|s| s.len() <= 4096)
        || v.as_f64().is_some_and(f64::is_finite)
}

fn id(p: &Value) -> Option<String> {
    let (scope, id) = (short(&p["scope"])?, short(&p["id"])?);
    if scope.contains('/') || id.contains('/') {
        return None;
    }
    Some(format!("{scope}/{id}"))
}
fn address(p: &Value, key: &str) -> Option<Address> {
    Some((
        short(&p["did"])?.to_owned(),
        port(&p["siid"])?,
        port(&p[key])?,
    ))
}

fn bounded(root: &Value, limit: usize) -> Result<()> {
    let mut stack = vec![(root, 0)];
    let mut bytes = 0;
    let mut seen = 0;
    while let Some((v, depth)) = stack.pop() {
        if depth > 48 || seen >= 250_000 || bytes > limit {
            return Err(msg("预演输入超过上限", "simulation input exceeds limits").into());
        }
        seen += 1;
        match v {
            Value::Object(fields) => {
                if fields.len() > 16_384 {
                    return Err(msg("对象过大", "oversized object").into());
                }
                for (name, x) in fields {
                    bytes += name.len();
                    stack.push((x, depth + 1));
                }
            }
            Value::Array(items) => {
                if items.len() > 16_384 {
                    return Err(msg("数组过大", "oversized array").into());
                }
                stack.extend(items.iter().map(|x| (x, depth + 1)));
            }
            Value::String(s) => bytes += s.len(),
            Value::Number(n) => bytes += n.to_string().len(),
            _ => {}
        }
    }
    if bytes > limit {
        return Err(msg("预演输入超过上限", "simulation input exceeds limits").into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Source {
    Event(usize),
    Alarm(usize),
    Range(usize),
    Timer(usize),
}

#[derive(Default)]
struct State {
    level: Option<bool>,
    counting: u64,
    pending: Option<Tick>,
    sequence: Option<u64>,
    held: Option<bool>,
}

struct Engine<'a> {
    net: Net<'a>,
    clock: Clock<'a>,
    events: &'a [Value],
    enable: bool,
    at: u64,
    serial: usize,
    jobs: BTreeMap<Tick, Source>,
    pulses: VecDeque<(usize, &'a str)>,
    states: Vec<State>,
    offline: BTreeSet<String>,
    vars: Variables,
    pending: BTreeMap<String, Option<Value>>,
    devices: BTreeMap<Address, Value>,
    warnings: BTreeSet<(usize, &'static str)>,
    timeline: Vec<Value>,
    actions: Vec<Value>,
    feedback: Option<joint::Feedback>,
    log_count: usize,
    action_bytes: usize,
    budget: usize,
    touched: BTreeSet<usize>,
    pending_count: usize,
    fired: BTreeSet<(usize, String)>,
}

impl<'a> Engine<'a> {
    fn new(graph: &'a Value, scenario: &'a Value) -> Result<Self> {
        if !scenario.is_object() {
            return Err(msg("预演场景必须为 JSON 对象", "expected a scenario object").into());
        }
        for field in scenario.as_object().unwrap().keys() {
            if !matches!(
                field.as_str(),
                "events"
                    | "initial"
                    | "untilMs"
                    | "start"
                    | "startMs"
                    | "date"
                    | "weekday"
                    | "calendar"
                    | "expect"
                    | "onLoad"
            ) {
                return Err(msg("预演场景包含未知字段", "unknown scenario field").into());
            }
        }
        bounded(graph, 8 * 1024 * 1024)?;
        bounded(scenario, 2 * 1024 * 1024)?;
        let net = Net::new(graph)?;
        let clock = Clock::parse(scenario)?;
        let enable = scenario
            .get("onLoad")
            .map_or(Some(true), Value::as_bool)
            .ok_or(msg("onLoad 必须是布尔值", "expected onLoad boolean"))?;
        let events = match scenario.get("events") {
            Some(x) => x
                .as_array()
                .filter(|v| v.len() <= LIMIT_EVENTS)
                .ok_or(msg(
                    "events 必须是最多包含 4096 个事件的数组",
                    "expected at most 4096 events",
                ))?
                .as_slice(),
            None => &[],
        };
        let initial = &scenario["initial"];
        if scenario.get("initial").is_some()
            && initial.as_object().is_none_or(|o| {
                o.keys()
                    .any(|k| !matches!(k.as_str(), "variables" | "properties" | "registers"))
            })
        {
            return Err(msg("初始状态无效", "invalid initial state").into());
        }
        let mut vars = Variables::new();
        if let Some(v) = initial.get("variables") {
            for (key, x) in v.as_object().ok_or(msg(
                "initial.variables 必须为对象",
                "initial.variables must be a map",
            ))? {
                if key.len() > 513
                    || key
                        .split_once('/')
                        .is_none_or(|(s, t)| s.is_empty() || t.is_empty() || t.contains('/'))
                    || !scalar(x)
                {
                    return Err(msg(
                        "请用 scope/id 指定变量名，值为数字、布尔值或文本",
                        "expected scope/id and scalar variable",
                    )
                    .into());
                }
                vars.insert(key.clone(), x.clone());
            }
        }
        let mut devices = BTreeMap::new();
        if let Some(v) = initial.get("properties") {
            for p in v.as_array().ok_or(msg(
                "initial.properties 必须为数组",
                "initial.properties must be an array",
            ))? {
                let key =
                    address(p, "piid").ok_or(msg("初始属性无效", "invalid initial property"))?;
                if !scalar(&p["value"]) || devices.insert(key, p["value"].clone()).is_some() {
                    return Err(msg(
                        "初始属性重复或无效",
                        "duplicate or invalid initial property",
                    )
                    .into());
                }
            }
        }
        let mut states = Vec::with_capacity(net.cards.len());
        for node in net.cards {
            let level = match node["type"].as_str() {
                Some("register" | "counter") => Some(false),
                _ => None,
            };
            states.push(State {
                level,
                ..Default::default()
            });
        }
        if let Some(v) = initial.get("registers") {
            for (name, state) in v.as_object().ok_or(msg(
                "initial.registers 必须为对象",
                "initial.registers must be a map",
            ))? {
                let i = *net
                    .ids
                    .get(name.as_str())
                    .ok_or(msg("找不到寄存器", "unknown register"))?;
                if net.cards[i]["type"] != "register" || !state.is_boolean() {
                    return Err(msg(
                        "请指定寄存器 ID 和布尔值",
                        "expected register ID and boolean value",
                    )
                    .into());
                }
                states[i].level = state.as_bool()
            }
        }
        let warnings = net.unknown.iter().copied().collect();
        let mut engine = Self {
            net,
            clock,
            events,
            enable,
            at: 0,
            serial: 0,
            jobs: BTreeMap::new(),
            pulses: VecDeque::new(),
            states,
            offline: BTreeSet::new(),
            vars,
            pending: BTreeMap::new(),
            devices,
            warnings,
            timeline: vec![],
            actions: vec![],
            feedback: None,
            log_count: 0,
            action_bytes: 0,
            budget: WORK,
            touched: BTreeSet::new(),
            pending_count: 0,
            fired: BTreeSet::new(),
        };
        let mut last = 0;
        for (i, event) in events.iter().enumerate() {
            let t = unsigned(&event["at"])
                .filter(|&t| t >= last && t <= engine.clock.until)
                .ok_or(msg(
                    "事件须按时间顺序排列，且不得晚于 untilMs",
                    "events must be ordered within untilMs",
                ))?;
            engine.schedule(t, 2, Source::Event(i))?;
            last = t;
        }
        Ok(engine)
    }

    fn charge(&mut self, units: usize) -> Result<()> {
        self.budget = self.budget.checked_sub(units).ok_or(msg(
            "预演计算量超过上限，请检查反馈回路",
            "simulation work limit reached, check for feedback",
        ))?;
        Ok(())
    }
    fn schedule(&mut self, t: u64, priority: u8, source: Source) -> Result<Tick> {
        if self.serial >= LIMIT_QUEUE {
            return Err(msg("定时事件过多", "too many scheduled events").into());
        }
        self.serial += 1;
        let key = (t, priority, self.serial);
        self.jobs.insert(key, source);
        Ok(key)
    }
    fn cancel(&mut self, i: usize) {
        if let Some(old) = self.states[i].pending.take() {
            self.jobs.remove(&old);
        }
    }
    fn arm(&mut self, i: usize, field: &str) -> Result<()> {
        let card = &self.net.cards[i];
        // The shared graph validator permits zero only for a single delay.
        // Schedule it on this tick, after incoming signals have settled.
        let Some(timeout) = unsigned(&card["props"][field])
            .filter(|&v| (v > 0 || card["type"] == "delay") && v <= u32::MAX as u64)
        else {
            self.warn(i, "invalid_timer");
            return Ok(());
        };
        self.cancel(i);
        let tick = self.schedule(self.at + timeout, 3, Source::Timer(i))?;
        self.states[i].pending = Some(tick);
        self.log(i, "armed", json!(tick.0));
        Ok(())
    }
    fn log(&mut self, i: usize, event: &str, detail: Value) {
        self.log_count += 1;
        self.touched.insert(i);
        if self.timeline.len() < LOG_LIMIT {
            let node = &self.net.cards[i];
            self.timeline.push(json!({"at":self.at,"time":self.clock.label(self.at),"node":node["id"],"type":node["type"],"event":event,"detail":detail}))
        }
    }
    fn warn(&mut self, i: usize, code: &'static str) {
        // Deduplicate warnings independently of the timeline limit.
        if self.warnings.insert((i, code)) {
            self.log(i, "unknown", json!(code))
        }
    }
    fn emit(&mut self, i: usize, out: &str) -> Result<()> {
        self.fired.insert((i, out.into()));
        self.log(i, "emit", json!(out));
        if let Some(edges) = self.net.signals[i].get(out) {
            if self.pulses.len() + edges.len() > LIMIT_QUEUE {
                return Err(msg("待处理信号过多", "too many pending signals").into());
            }
            self.budget = self
                .budget
                .checked_sub(edges.len() + 1)
                .ok_or(msg("处理信号超过上限", "signal work limit exceeded"))?;
            self.pulses.extend(edges)
        }
        Ok(())
    }

    // Settle boolean levels before the corresponding pulses reach a condition.
    // A missing input is never treated as a false condition.
    fn logic(&self, i: usize) -> Option<bool> {
        let n = &self.net.cards[i];
        let inputs = &self.net.inputs[i];
        if inputs.is_empty() {
            return None;
        }
        if n["type"] == "logicNot" {
            return Some(!self.states[inputs[0]].level?);
        }
        let all = n["type"] == "logicAnd";
        let declared = n["inputs"].as_object().map_or(0, |o| o.len());
        let mut known = inputs.len() >= declared.max(2);
        for &source in inputs {
            match self.states[source].level {
                Some(level) if level != all => return Some(!all),
                None => known = false,
                _ => {}
            }
        }
        known.then_some(all)
    }

    fn level(&mut self, i: usize, next: Option<bool>, pulse: bool) -> Result<()> {
        let prev = self.states[i].level;
        if prev != next {
            self.states[i].level = next;
            self.log(i, "state", json!(next));
            if pulse && next == Some(true) {
                self.emit(i, "output")?;
            }
        }
        Ok(())
    }

    fn settle(&mut self, pulse: bool) -> Result<()> {
        self.charge(self.net.order.len() + 1)?;
        for slot in 0..self.net.order.len() {
            let i = self.net.order[slot];
            self.charge(self.net.inputs[i].len())?;
            if self.net.cards[i]["type"] == "statusLast" {
                let seen = self.net.inputs[i]
                    .first()
                    .and_then(|&k| self.states[k].level);
                if seen != self.states[i].held {
                    self.states[i].held = seen;
                    self.cancel(i);
                    self.level(i, seen.map(|_| false), false)?;
                    if seen == Some(true) {
                        self.arm(i, "timeout")?
                    }
                }
            } else {
                let next = self.logic(i);
                self.level(i, next, pulse)?;
            }
        }
        Ok(())
    }
    fn bootstrap(&mut self) -> Result<()> {
        let mut preload = Vec::new();
        for (i, card) in self.net.cards.iter().enumerate() {
            let p = &card["props"];
            let load = self.enable && p["preload"] == true;
            match card["type"].as_str() {
                Some("timeRange") => {
                    if let Some(events) = self.clock.boundaries(p) {
                        for t in events {
                            self.schedule(t, 0, Source::Range(i))?;
                        }
                    }
                    let level = self.clock.range(p, 0);
                    if level.is_none() {
                        self.warn(i, "unknown_time_filter")
                    }
                    self.level(i, level, false)?;
                }
                Some("alarmClock") => {
                    let (times, known) = self.clock.alarms(p);
                    if !known {
                        self.warn(i, "unknown_alarm_or_calendar")
                    }
                    for at in times {
                        self.schedule(at, 1, Source::Alarm(i))?;
                    }
                }
                Some("varChange") => {
                    let state = id(p)
                        .and_then(|key| self.vars.get(&key))
                        .and_then(|v| predicate(p, v));
                    self.level(i, state, false)?;
                    if load {
                        if state.is_none() {
                            self.warn(i, "missing_preload")
                        }
                        if state == Some(true) {
                            preload.push(i)
                        }
                    }
                }
                Some("deviceInput" | "deviceInputSetVar") if p.get("piid").is_some() => {
                    let v = address(p, "piid").and_then(|key| self.devices.get(&key));
                    if card["type"] == "deviceInput" {
                        let state = v.and_then(|value| predicate(p, value));
                        self.level(i, state, false)?;
                        if load {
                            if state.is_none() {
                                self.warn(i, "missing_preload")
                            }
                            if state == Some(true) {
                                preload.push(i)
                            }
                        }
                    } else if load {
                        if let Some(value) = v.cloned() {
                            if self.assign(i, p, value)? {
                                preload.push(i)
                            }
                        } else {
                            self.warn(i, "missing_preload")
                        }
                    }
                }
                Some("onLoad") if self.enable => preload.push(i),
                _ => {}
            }
        }
        self.settle(false)?;
        for i in preload {
            self.emit(i, "output")?;
        }
        self.drain()
    }

    fn assign(&mut self, i: usize, p: &Value, value: Value) -> Result<bool> {
        let Some(key) = id(p) else {
            self.warn(i, "unknown_variable");
            return Ok(false);
        };
        if !scalar(&value) {
            self.warn(i, "invalid_variable_value");
            return Ok(false);
        }
        let value = if let Some(b) = value.as_bool() {
            json!(u8::from(b))
        } else {
            value
        };
        let modified = self.vars.get(&key).is_none_or(|v| !same_value(v, &value));
        if modified {
            if self
                .feedback
                .as_mut()
                .is_some_and(|f| f.cycling(i, self.at))
            {
                self.stop_joint(i, "feedback_cycle");
                return Ok(false);
            }
            let prev = self.vars.insert(key.clone(), value);
            self.pending.entry(key).or_insert(prev);
        }
        self.log(
            i,
            if modified {
                "variable_write"
            } else {
                "variable_unchanged"
            },
            Value::Null,
        );
        Ok(true)
    }

    fn flush_variables(&mut self) -> Result<()> {
        // Writes take immediate effect for varGet. Emit a single notification
        // for the final change per variable once synchronous pulses finish.
        let changes = std::mem::take(&mut self.pending);
        self.charge(self.net.cards.len())?;
        for (i, node) in self.net.cards.iter().enumerate() {
            if node["type"] != "varChange" {
                continue;
            }
            let p = &node["props"];
            let Some(key) = id(p) else {
                self.warn(i, "unknown_variable");
                continue;
            };
            if let Some(old) = changes.get(&key) {
                let actual = &self.vars[&key];
                if old.as_ref().is_some_and(|v| same_value(v, actual)) {
                    continue;
                }
                let state = predicate(p, actual);
                if state.is_none() {
                    self.warn(i, "unknown_variable_condition")
                }
                self.level(i, state, true)?;
            }
        }
        self.settle(true)
    }

    fn change_property(&mut self, event: &Value, validate_only: bool) -> Result<()> {
        let key = address(event, "piid").ok_or(msg("属性地址无效", "invalid property address"))?;
        let value = &event["value"];
        if !scalar(value) && !value.is_null() {
            return Err(msg("属性值无效", "invalid property value").into());
        }
        if event.get("value").is_none() {
            return Err(msg("属性事件缺少属性值", "property event needs a value").into());
        }
        let report_only = event
            .get("baseline")
            .map_or(Some(false), Value::as_bool)
            .ok_or(msg("baseline 必须为布尔值", "baseline must be boolean"))?;
        if validate_only || self.devices.get(&key).is_some_and(|v| same_value(v, value)) {
            return Ok(());
        }
        if value.is_null() {
            self.devices.remove(&key);
        } else {
            self.devices.insert(key.clone(), value.clone());
        }
        self.charge(self.net.cards.len())?;
        for (i, n) in self.net.cards.iter().enumerate() {
            let p = &n["props"];
            if !matches!(
                n["type"].as_str(),
                Some("deviceInput" | "deviceInputSetVar")
            ) || address(p, "piid").as_ref() != Some(&key)
            {
                continue;
            }
            if n["type"] == "deviceInputSetVar" {
                if !report_only && self.assign(i, p, value.clone())? {
                    self.emit(i, "output")?
                }
            } else {
                let level = predicate(p, value);
                if level.is_none() {
                    self.warn(i, "unknown_property_condition")
                }
                self.level(i, level, !report_only)?;
            }
        }
        self.settle(!report_only)
    }

    fn device_event(&mut self, event: &Value, validate_only: bool) -> Result<()> {
        let address_key =
            address(event, "eiid").ok_or(msg("设备事件地址无效", "invalid event address"))?;
        let mut values = BTreeMap::new();
        if let Some(args) = event.get("arguments") {
            for arg in args
                .as_array()
                .ok_or(msg("事件参数必须是数组", "expected event arguments array"))?
            {
                let piid = port(&arg["piid"])
                    .ok_or(msg("设备事件参数 ID 无效", "invalid event argument ID"))?;
                if !scalar(&arg["value"]) || values.insert(piid, &arg["value"]).is_some() {
                    return Err(
                        msg("事件参数无效或重复", "invalid or duplicate event argument").into(),
                    );
                }
            }
        }
        if validate_only {
            return Ok(());
        }
        self.charge(self.net.cards.len())?;
        for (i, n) in self.net.cards.iter().enumerate() {
            let p = &n["props"];
            if !matches!(
                n["type"].as_str(),
                Some("deviceInput" | "deviceInputSetVar")
            ) || address(p, "eiid").as_ref() != Some(&address_key)
            {
                continue;
            }
            let Some(args) = p
                .get("arguments")
                .map_or(Some(&[][..]), |x| x.as_array().map(Vec::as_slice))
            else {
                self.warn(i, "invalid_event_filter");
                continue;
            };
            self.charge(args.len())?;
            if args.len() > 64 {
                self.warn(i, "too_many_event_filters");
                continue;
            }
            let mut assigned = Vec::new();
            let mut accepted = true;
            for a in args {
                let Some(v) = port(&a["piid"]).and_then(|f| values.get(&f).copied()) else {
                    self.warn(i, "event_argument_missing");
                    accepted = false;
                    break;
                };
                if n["type"] == "deviceInputSetVar" {
                    if id(a).is_none() {
                        self.warn(i, "unknown_variable");
                        accepted = false;
                        break;
                    }
                    assigned.push((a, v));
                } else {
                    match predicate(a, v) {
                        Some(true) => {}
                        Some(false) => {
                            accepted = false;
                            break;
                        }
                        None => {
                            self.warn(i, "unknown_event_condition");
                            accepted = false;
                            break;
                        }
                    }
                }
            }
            if !accepted {
                continue;
            }
            for (a, v) in assigned {
                self.assign(i, a, v.clone())?;
            }
            self.emit(i, "output")?
        }
        Ok(())
    }

    fn input(&mut self, event: &Value, validate_only: bool) -> Result<()> {
        if let Some(v) = event.get("online") {
            if event
                .as_object()
                .unwrap()
                .keys()
                .any(|k| !matches!(k.as_str(), "at" | "online" | "did"))
            {
                return Err(msg("连接状态事件包含冲突字段", "ambiguous connectivity event").into());
            }
            let did = short(&event["did"]).ok_or(msg(
                "请指定设备 did，或用 * 表示中枢",
                "missing did or * for hub",
            ))?;
            let online = v
                .as_bool()
                .ok_or(msg("online 必须为布尔值", "online must be boolean"))?;
            if validate_only {
                return Ok(());
            }
            if online {
                self.offline.remove(did);
            } else {
                self.offline.insert(did.into());
                self.devices.retain(|(d, _, _), _| d != did && did != "*");
                self.charge(self.net.cards.len())?;
                for (i, n) in self.net.cards.iter().enumerate() {
                    if n["type"] == "deviceInput"
                        && n["props"]["piid"].is_number()
                        && (did == "*" || n["props"]["did"] == did)
                    {
                        self.level(i, None, false)?;
                    }
                }
                self.settle(false)?;
            }
            return Ok(());
        }
        if ["node", "id", "piid", "eiid"]
            .iter()
            .filter(|&&k| event.get(k).is_some())
            .count()
            != 1
        {
            return Err(msg(
                "每项输入只允许指定一个卡片、变量、属性或事件",
                "event must specify exactly one node, variable, property or event",
            )
            .into());
        }
        // Skipped events still need a valid address, payload and source.
        let validate_only = validate_only
            || short(&event["did"])
                .is_some_and(|did| self.offline.contains(did) || self.offline.contains("*"));
        if let Some(v) = event.get("node") {
            let name = v.as_str().ok_or(msg(
                "请提供事件来源卡片 ID",
                "expected event source card ID",
            ))?;
            let Some(&i) = self.net.ids.get(name) else {
                return Err(msg("找不到来源卡片 ID", "unknown source card ID").into());
            };
            let node = &self.net.cards[i];
            if !matches!(
                node["type"].as_str(),
                Some("deviceInput" | "varChange" | "alarmClock" | "onLoad")
            ) {
                return Err(msg(
                    "仅能向触发源卡片直接注入信号",
                    "direct injection requires a source card",
                )
                .into());
            }
            if validate_only {
                return Ok(());
            }
            if let Some(d) = short(&node["props"]["did"])
                && (self.offline.contains(d) || self.offline.contains("*"))
            {
                self.log(i, "ignored_offline", Value::Null);
                return Ok(());
            }
            self.log(i, "injected", Value::Null);
            return self.emit(i, "output");
        }
        if event.get("id").is_some() {
            let key = id(event).ok_or(msg("变量地址无效", "invalid variable address"))?;
            let v = &event["value"];
            if !scalar(v) {
                return Err(msg("变量值无效", "invalid variable value").into());
            }
            if validate_only {
                return Ok(());
            }
            let old = self.vars.insert(key.clone(), v.clone());
            self.pending.insert(key, old);
            return Ok(());
        }
        if event.get("eiid").is_some() {
            self.device_event(event, validate_only)
        } else {
            self.change_property(event, validate_only)
        }
    }

    fn output(&mut self, i: usize, p: &Value) -> Result<bool> {
        if self.actions.len() >= LIMIT_ACTIONS {
            return Err(msg("预计动作数量超过上限", "action limit exceeded").into());
        }
        let mut row =
            json!({"at":self.at,"time":self.clock.label(self.at),"node":self.net.cards[i]["id"]});
        let (did, siid) = match (short(&p["did"]), port(&p["siid"])) {
            (Some(did), Some(siid)) => (did, siid),
            _ => {
                self.warn(i, "invalid_action_address");
                return Ok(false);
            }
        };
        if self.offline.contains(did) || self.offline.contains("*") {
            self.log(i, "blocked_offline", json!(did));
            self.warn(i, "device_offline");
            return Ok(false);
        }
        row["did"] = json!(did);
        row["siid"] = json!(siid);
        match (port(&p["piid"]), port(&p["aiid"])) {
            (Some(k), None) => {
                let Some(v) = output_value(p, &self.vars) else {
                    self.warn(i, "invalid_output_value");
                    return Ok(false);
                };
                row["piid"] = json!(k);
                row["value"] = v;
            }
            (None, Some(k)) => {
                row["aiid"] = json!(k);
                let Some(ins) = p
                    .get("ins")
                    .map_or(Some(&[][..]), |v| v.as_array().map(Vec::as_slice))
                    .filter(|a| a.len() <= 64)
                else {
                    self.warn(i, "invalid_action_arguments");
                    return Ok(false);
                };
                let mut keys = BTreeSet::new();
                let mut args = Vec::new();
                for a in ins {
                    let Some(key) = port(&a["piid"]).filter(|key| keys.insert(*key)) else {
                        self.warn(i, "invalid_action_argument");
                        return Ok(false);
                    };
                    let Some(v) = output_value(a, &self.vars) else {
                        self.warn(i, "invalid_action_argument");
                        return Ok(false);
                    };
                    args.push(json!({"piid":key,"value":v}))
                }
                row["ins"] = json!(args);
            }
            _ => {
                self.warn(i, "invalid_action_address");
                return Ok(false);
            }
        }
        self.action_bytes += row.to_string().len();
        if self.action_bytes > 2 * 1024 * 1024 {
            return Err(msg("预计动作参数体积超过上限", "action payload limit exceeded").into());
        }
        if let Some(feedback) = &mut self.feedback
            && row.get("piid").is_some()
        {
            feedback.reports.push_back((i, self.actions.len()));
        }
        self.log(i, "intent", json!(self.actions.len()));
        self.actions.push(row);
        Ok(true)
    }
    fn pulse(&mut self, i: usize, input: &str) -> Result<()> {
        let n = &self.net.cards[i];
        let kind = n["type"].as_str().unwrap_or_default();
        let p = &n["props"];
        self.charge(p.get("v1").and_then(Value::as_array).map_or(1, Vec::len))?;
        self.log(i, "receive", json!(input));
        match kind {
            "delay" => return self.arm(i, "timeout"),
            "loop" => {
                if input == "stop" {
                    self.cancel(i);
                    self.log(i, "stopped", Value::Null)
                } else if self.states[i].pending.is_none() {
                    // A start emits immediately. Arm first so a stop pulse
                    // downstream can cancel the following interval.
                    self.arm(i, "interval")?;
                    if self.states[i].pending.is_some() {
                        self.emit(i, "output")?;
                    }
                }
                return Ok(());
            }
            "eventSequence" => {
                let Some(timeout) = unsigned(&p["timeout"]).filter(|&t| t > 0) else {
                    self.warn(i, "invalid_timer");
                    return Ok(());
                };
                if input == "input1" {
                    self.states[i].sequence = Some(self.at);
                    return Ok(());
                }
                if !self.states[i]
                    .sequence
                    .take()
                    .is_some_and(|then| self.at - then <= timeout)
                {
                    return Ok(());
                }
            }
            "modeSwitch" => {
                let Some(nports) = n["outputs"].as_object().map(|o| o.len()).filter(|k| *k > 0)
                else {
                    self.warn(i, "no_modes");
                    return Ok(());
                };
                let index = self.states[i].counting;
                self.states[i].counting = (index + 1) % nports as u64;
                let key = format!("output{index}");
                if n["outputs"].get(&key).is_none() {
                    self.warn(i, "unknown_mode");
                    return Ok(());
                }
                return self.emit(i, &key);
            }
            "onlyNTimes" | "counter" => {
                let Some(limit) = unsigned(&p["n"]).filter(|v| *v > 0) else {
                    self.warn(i, "invalid_count");
                    return Ok(());
                };
                let count = if input == "zero" {
                    0
                } else {
                    self.states[i].counting + 1
                };
                self.states[i].counting = count;
                if kind == "counter" {
                    self.level(i, Some(count >= limit), true)?;
                    return self.settle(true);
                }
                if count == 0 || count > limit {
                    return Ok(());
                }
            }
            "register" => {
                self.level(i, Some(input == "setTrue"), true)?;
                return self.settle(true);
            }
            "signalOr" => {}
            "condition" => {
                let test = self.net.inputs[i]
                    .first()
                    .and_then(|&source| self.states[source].level);
                if let Some(pass) = test {
                    return self.emit(i, if pass { "met" } else { "unmet" });
                }
                self.warn(i, "unknown_condition");
                return Ok(());
            }
            "deviceGet" | "varGet" => {
                let v = if kind == "deviceGet" {
                    address(p, "piid").and_then(|key| self.devices.get(&key))
                } else {
                    id(p).and_then(|key| self.vars.get(&key))
                };
                if let Some(ok) = v.and_then(|v| predicate(p, v)) {
                    return self.emit(i, if ok { "output" } else { "output2" });
                }
                self.warn(i, "missing_or_invalid_sample");
                return Ok(());
            }
            "deviceGetSetVar" | "varSetNumber" | "varSetString" => {
                let v = if kind == "deviceGetSetVar" {
                    address(p, "piid")
                        .and_then(|key| self.devices.get(&key))
                        .cloned()
                } else {
                    evaluate(p, kind == "varSetString", &self.vars, &self.clock, self.at)
                };
                let Some(v) = v else {
                    self.warn(i, "unknown_assignment");
                    return Ok(());
                };
                if !self.assign(i, p, v)? {
                    return Ok(());
                }
            }
            "deviceOutput" => {
                if !self.output(i, p)? {
                    return Ok(());
                }
            }
            _ => {
                self.warn(i, "unsupported_event_destination");
                return Ok(());
            }
        }
        self.emit(i, "output")
    }

    fn drain(&mut self) -> Result<()> {
        let mut count = 0;
        while !self.pulses.is_empty()
            || !self.pending.is_empty()
            || self
                .feedback
                .as_ref()
                .is_some_and(|f| !f.reports.is_empty())
        {
            if self.feedback.is_some() && (count >= 10_000 || self.actions.len() >= LIMIT_ACTIONS) {
                let node = self
                    .pulses
                    .front()
                    .map(|(i, _)| *i)
                    .or_else(|| self.feedback.as_ref()?.reports.front().map(|(i, _)| *i))
                    .unwrap_or(0);
                self.stop_joint(node, "feedback_limit");
                return Ok(());
            }
            count += 1;
            if count > 10_000 {
                return Err(msg(
                    "同一时刻的同步操作过多，请检查循环",
                    "too many synchronous steps at one instant, check for a cycle",
                )
                .into());
            }
            if let Some((i, input)) = self.pulses.pop_front() {
                self.pulse(i, input)?
            } else if !self.pending.is_empty() {
                self.flush_variables()?
            } else {
                self.apply_feedback()?
            }
        }
        Ok(())
    }

    fn run(mut self, disabled: bool) -> Result<Value> {
        if disabled {
            for event in self.events {
                self.input(event, true)?;
            }
            self.jobs.clear();
        } else {
            self.bootstrap()?
        }
        while let Some(((at, _, _), job)) = self.jobs.pop_first() {
            if at > self.clock.until {
                self.pending_count = self.jobs.len() + 1;
                break;
            }
            self.at = at;
            self.charge(1)?;
            match job {
                Source::Event(k) => self.input(&self.events[k], false)?,
                Source::Range(i) => {
                    let state = self.clock.range(&self.net.cards[i]["props"], at);
                    if state.is_none() {
                        self.warn(i, "unknown_time_filter")
                    }
                    self.level(i, state, false)?;
                    // Times meeting at the same boundary change together. Avoid
                    // phantom logic edges between adjacent night/day intervals.
                    if self
                        .jobs
                        .first_key_value()
                        .is_none_or(|(&(next, pri, _), _)| next != at || pri != 0)
                    {
                        self.settle(true)?;
                    }
                }
                Source::Alarm(i) => self.emit(i, "output")?,
                Source::Timer(i) => {
                    self.states[i].pending = None;
                    match self.net.cards[i]["type"].as_str() {
                        Some("loop") => {
                            self.arm(i, "interval")?;
                            self.emit(i, "output")?
                        }
                        Some("statusLast") => {
                            self.level(i, Some(true), true)?;
                            self.settle(true)?;
                        }
                        _ => self.emit(i, "output")?,
                    }
                }
            }
            self.drain()?;
        }
        let warnings = self
            .warnings
            .iter()
            .map(|&(i, code)| json!({"node":self.net.cards[i]["id"],"code":code}))
            .collect::<Vec<_>>();
        let coverage = assessment::coverage(&self);
        let timers = assessment::outstanding(&self);
        let mut report = json!({
            "timers":timers,"windowSufficient":timers.is_empty(),
            "coverage":coverage,"variables":self.vars,
            "simulated":true,"execute":false,"disabled":disabled,"untilMs":self.clock.until,
            "complete":warnings.is_empty(),"warnings":warnings,
            "cards":self.net.cards.len(),"visited":self.touched.len(),
            "actions":self.actions,"actionCount":self.actions.len(),
            "timeline":self.timeline,"timelineCount":self.log_count,"timelineTruncated":self.log_count>LOG_LIMIT,
            "pendingAfterWindow":self.pending_count,
        });
        if let Some(feedback) = self.feedback {
            report["assumedFeedback"] = json!(true);
            report["feedbackCount"] = json!(feedback.count);
        }
        Ok(report)
    }
}

/// Simulate a single graph against a supplied scenario. No real devices,
/// account, system clock, filesystem, network or live state participate.
pub fn simulate(graph: &Value, scenario: &Value) -> Result<Value> {
    let graph = graph.get("graph").unwrap_or(graph);
    let disabled = graph["cfg"]["enable"] == false;
    let mut out = Engine::new(graph, scenario)?.run(disabled)?;
    out["rule"] = graph["id"].clone();
    out["hash"] = revision(graph);
    out["assertions"] = assessment::assertions(&out, scenario.get("expect"))?;
    Ok(out)
}

fn revision(graph: &Value) -> Value {
    graph["nodes"]
        .as_array()
        .and_then(|n| crate::revision::Revisions::of(n).ok())
        .map(|v| json!(v.hash))
        .unwrap_or_default()
}

fn fingerprint(action: &Value) -> String {
    let mut v = action.clone();
    fn normalize(v: &mut Value) {
        if let Some(n) = v.as_f64()
            && n.fract() == 0.
            && n.abs() <= 9_007_199_254_740_991.
        {
            *v = json!(n as i64);
        }
    }
    if let Some(val) = v.get_mut("value") {
        normalize(val);
    }
    if let Some(parameters) = v.get_mut("ins").and_then(Value::as_array_mut) {
        for p in parameters {
            normalize(&mut p["value"]);
        }
    }
    if let Some(map) = v.as_object_mut() {
        map.shift_remove("node");
        map.shift_remove("time");
    }
    v.to_string()
}

fn extra(a: &[Value], b: &[Value]) -> Vec<Value> {
    let mut counts = BTreeMap::new();
    for action in b {
        *counts.entry(fingerprint(action)).or_insert(0u32) += 1;
    }
    let mut out = Vec::new();
    for action in a {
        let key = fingerprint(action);
        if let Some(count) = counts.get_mut(&key).filter(|n| **n > 0) {
            *count -= 1
        } else {
            out.push(action.clone())
        }
    }
    out
}

/// Compare action intents including their time, ordering and multiplicity.
/// Renaming only a card does not change the action comparison.
pub fn compare(before: &Value, after: &Value, scenario: &Value) -> Result<Value> {
    let left = simulate(before, scenario)?;
    let right = simulate(after, scenario)?;
    let a = left["actions"].as_array().expect("generated action list");
    let b = right["actions"].as_array().expect("generated action list");
    let added = extra(b, a);
    let removed = extra(a, b);
    let intents = a.iter().map(fingerprint).ne(b.iter().map(fingerprint));
    let variable_changes = assessment::differences(&left["variables"], &right["variables"]);
    let changed = intents || !variable_changes.is_empty() || left["disabled"] != right["disabled"];
    let sufficient = left["windowSufficient"] == true && right["windowSufficient"] == true;
    let complete = left["complete"] == true && right["complete"] == true && sufficient;
    Ok(json!({
        "simulated":true,"execute":false,"complete":complete,"changed":changed,
        "equivalent":if complete {json!(!changed)}else{Value::Null},
        "windowSufficient":sufficient,"variableChanges":variable_changes,
        "intentsChanged":intents,
        "orderOnly":intents && added.is_empty() && removed.is_empty()&&variable_changes.is_empty()&&left["disabled"]==right["disabled"],
        "before":left,"after":right,"added":added,"removed":removed
    }))
}
