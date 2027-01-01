//! Necessary conditions on an instantaneous path. No inference across timers,
//! event joins, arbitrary expressions, holidays or an unknown card.
use super::{property, variable};
use crate::same_value;
use serde_json::Value;

const DAY: u32 = 86400;
const WEEK: u32 = 7 * DAY;

fn seconds(v: &Value) -> Option<u32> {
    let h = v["hour"].as_u64()?;
    let m = v["minute"].as_u64()?;
    let s = v.get("second").map_or(Some(0), Value::as_u64)?;
    (h < 24 && m < 60 && s < 60).then(|| (h * 3600 + m * 60 + s) as u32)
}

// One segment is [open, close). The opening weekday owns an overnight window.
fn week(p: &Value, alarm: bool, positive: bool) -> Option<Vec<(u32, u32)>> {
    let (start, end) = if alarm {
        if p["type"] != "periodicAlarm" {
            return None;
        }
        let t = seconds(p)?;
        (t, t + 1)
    } else {
        let from = seconds(&p["start"])?;
        let to = seconds(&p["end"])?;
        if from == to {
            return None;
        }
        (from, if to < from { DAY + to } else { to })
    };
    let mut days = [true; 7];
    if let Some(f) = p.get("filter") {
        if f.as_object()?.keys().any(|k| k != "day") {
            return None;
        }
        if let Some(d) = f.get("day") {
            let list = d.as_array()?;
            if list.is_empty() || list.len() > 7 {
                return None;
            }
            days.fill(false);
            for day in list {
                days[day.as_u64().filter(|v| *v < 7)? as usize] = true;
            }
        }
    }
    let mut windows = vec![];
    for (day, active) in days.iter().enumerate() {
        if !active {
            continue;
        }
        let offset = day as u32 * DAY;
        windows.push((offset + start, (offset + end).min(WEEK)));
        if offset + end > WEEK {
            windows.push((0, offset + end - WEEK));
        }
    }
    if positive {
        return Some(windows);
    }
    windows.sort_unstable();
    let mut excluded = vec![];
    let mut prev = 0;
    for (a, b) in windows {
        if prev < a {
            excluded.push((prev, a));
        }
        prev = b;
    }
    if prev < WEEK {
        excluded.push((prev, WEEK));
    }
    Some(excluded)
}

#[derive(Clone, Copy)]
struct Interval {
    low: f64,
    closed_low: bool,
    high: f64,
    closed_high: bool,
}
impl Interval {
    fn before(self, other: Self) -> bool {
        self.high < other.low || (self.high == other.low && !(self.closed_high && other.closed_low))
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite())
}

enum Domain<'a> {
    Time(Vec<(u32, u32)>),
    Range(Interval),
    Is(&'a Value, bool),
}
impl<'a> Domain<'a> {
    fn test(p: &'a Value, yes: bool) -> Option<Self> {
        let v = &p["v1"];
        let op = p["operator"].as_str()?;
        if matches!(op, "=" | "!=") && (v.is_string() || v.is_boolean() || number(v).is_some()) {
            return Some(Self::Is(v, yes == (op == "=")));
        }
        let x = number(v)?;
        let mut range = Interval {
            low: f64::NEG_INFINITY,
            closed_low: false,
            high: f64::INFINITY,
            closed_high: false,
        };
        match (op, yes) {
            (">", true) | ("<=", false) => range.low = x,
            (">=", true) | ("<", false) => {
                range.low = x;
                range.closed_low = true;
            }
            ("<", true) | (">=", false) => range.high = x,
            ("<=", true) | (">", false) => {
                range.high = x;
                range.closed_high = true;
            }
            ("between", true) => {
                let high = number(&p["v2"])?;
                if high < x {
                    return None;
                }
                range = Interval {
                    low: x,
                    closed_low: true,
                    high,
                    closed_high: true,
                };
            }
            _ => return None,
        }
        Some(Self::Range(range))
    }
    fn disjoint(&self, other: &Self) -> bool {
        use Domain::*;
        match (self, other) {
            (Time(a), Time(b)) => !a.iter().any(|(x, y)| b.iter().any(|(z, w)| x < w && z < y)),
            (Range(a), Range(b)) => a.before(*b) || b.before(*a),
            (Is(a, ea), Is(b, eb))
                if (a.is_number() && b.is_number())
                    || (a.is_boolean() && b.is_boolean())
                    || (a.is_string() && b.is_string()) =>
            {
                if same_value(a, b) {
                    ea != eb
                } else {
                    *ea && *eb
                }
            }
            (Is(a, true), Range(b)) | (Range(b), Is(a, true)) => number(a).is_some_and(|x| {
                let point = Interval {
                    low: x,
                    high: x,
                    closed_low: true,
                    closed_high: true,
                };
                point.before(*b) || b.before(point)
            }),
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct Guards<'a>(Vec<(String, Domain<'a>)>);

impl<'a> Guards<'a> {
    pub fn add(&mut self, rule: &str, n: &'a Value, yes: bool) {
        if self.0.len() >= 16 {
            return;
        }
        let p = &n["props"];
        let kind = n["type"].as_str().unwrap_or_default();
        if matches!(kind, "timeRange" | "alarmClock") {
            if let Some(w) = week(p, kind == "alarmClock", yes) {
                self.0.push(("week".into(), Domain::Time(w)));
            }
            return;
        }
        let key = match kind {
            "deviceInput" | "deviceGet" => property(p),
            "varChange" | "varGet" => variable(rule, p),
            _ => None,
        };
        if let (Some(k), Some(test)) = (key, Domain::test(p, yes)) {
            self.0.push((k, test))
        }
    }
    pub fn exclusive(&self, other: &Self) -> Option<&'static str> {
        for (a, x) in &self.0 {
            if other.0.iter().any(|(b, y)| a == b && x.disjoint(y)) {
                return Some(if a == "week" {
                    "不重叠的每周时段"
                } else {
                    "同一属性或变量的条件互斥"
                });
            }
        }
        None
    }
}
