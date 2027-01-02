//! Pure state transitions: a lost sample disarms level triggers. A consumed
//! marker/edge never becomes a deferred command after a hold or a failed write.
use super::config::*;
use mijia_service::control::Address;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) type Sensors = HashMap<Address, Value>;
pub(super) fn sensor_values(response: &Value, wanted: &[Address]) -> Sensors {
    if response["transport"] != "native_mips" {
        return Sensors::new();
    }
    let mut rows = Sensors::new();
    for row in response["items"].as_array().into_iter().flatten() {
        let addr = json!({"did":row["did"],"siid":row["siid"],"piid":row["piid"]});
        let Ok(port) = serde_json::from_value::<Address>(addr) else {
            continue;
        };
        if wanted.contains(&port)
            && row["source"] == "hub"
            && row["transport"] == "native_mips"
            && row.get("error").is_none()
            && row["stale"] != true
            && row["cached"] != true
            && rows.insert(port, row["value"].clone()).is_some()
        {
            return Sensors::new();
        }
    }
    rows
}

pub(super) fn indoor<'a>(report: &'a Value, name: &str) -> Option<&'a Value> {
    if report["transport"] != "native_miio" || report["localOnly"] != true {
        return None;
    }
    let mut matches = report["devices"]
        .as_array()?
        .iter()
        .filter(|row| row["name"] == name);
    let row = matches.next()?;
    (matches.next().is_none()
        && row["transport"] == "native_miio"
        && row["online"] == true
        && row.get("error").is_none()
        && row.get("errors").is_none())
    .then_some(row)
}

impl Condition {
    fn compare(&self, ac: &Value, sensors: &Sensors) -> Option<bool> {
        let left = if let Some(a) = &self.sensor {
            sensors.get(a)?
        } else {
            indoor(ac, self.device.as_deref()?)?.get(self.property.as_deref()?)?
        };
        if self.value.is_boolean() {
            return Some(left.as_bool()? == self.value.as_bool()?);
        }
        let mut n = left.as_f64()?;
        if let Some(name) = &self.subtract_room {
            n -= indoor(ac, name)?["roomTemperature"].as_f64()?;
        }
        let threshold = self.value.as_f64()?;
        if !n.is_finite() || !threshold.is_finite() {
            return None;
        }
        Some(match self.op {
            Comparison::Eq => n == threshold,
            Comparison::Ge => n >= threshold,
            Comparison::Gt => n > threshold,
            Comparison::Le => n <= threshold,
            Comparison::Lt => n < threshold,
        })
    }
}

#[derive(Default)]
pub(super) struct Gate {
    sampled: Option<u64>,
    since: Option<u64>,
    armed: bool,
    marker: Option<u64>,
    pub cooldown_until: u64,
    pub fresh_pulse: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Decision {
    Wait(&'static str),
    Fire,
}

impl Gate {
    pub fn reset(&mut self) {
        self.since = None;
        self.armed = false;
        self.sampled = None;
        self.marker = None;
    }
    pub fn evaluate(
        &mut self,
        rule: &Rule,
        now: u64,
        max_gap: u64,
        stamp: Option<u64>,
        condition: Option<bool>,
        hold: bool,
    ) -> Decision {
        use Decision::*;
        self.fresh_pulse = None;
        if self
            .sampled
            .is_some_and(|last| now < last || now - last > max_gap)
        {
            self.reset();
        }
        let first = self.sampled.replace(now).is_none();
        // Use the first observed clock as a high water mark even if the
        // graph contains zero. Never act on a value from a previous run.
        let pulse = if let Some(age) = rule.pulse_age() {
            let Some(t) = stamp.filter(|t| *t <= now) else {
                self.reset();
                return Wait("trigger_unavailable");
            };
            let high = self.marker.unwrap_or(now);
            self.marker = Some(t.max(high));
            if t > high && now - t <= age * 1000 {
                self.fresh_pulse = Some(t);
            }
            self.fresh_pulse.is_some()
        } else {
            false
        };
        let Some(matched) = condition else {
            // Lose the level evidence but preserve the consumed high-water mark.
            // A new independently verified request can therefore work immediately
            // after a single missing read, without replaying the old request.
            self.armed = false;
            self.since = None;
            return Wait("no_fresh_data");
        };
        if !matched {
            self.since = None;
            self.armed = true;
            return Wait("condition_false");
        }
        let since = *self.since.get_or_insert(now);
        if now - since < rule.duration_seconds * 1000 {
            return Wait("observing");
        }
        if rule.pulse_age().is_some() {
            if !pulse {
                return Wait("waiting_marker");
            }
        } else if first || !std::mem::take(&mut self.armed) {
            return Wait("waiting_edge");
        }
        if hold {
            return Wait("manual_hold");
        }
        if now < self.cooldown_until {
            return Wait("cooldown");
        }
        self.cooldown_until = now.saturating_add(rule.cooldown_seconds * 1000);
        Fire
    }
}

pub(super) fn conditions(rule: &Rule, ac: &Value, sensors: &Sensors) -> Option<bool> {
    let mut result = true;
    for c in &rule.conditions {
        result &= c.compare(ac, sensors)?;
    }
    Some(result)
}

pub(super) fn prepared(preset: &Preset, ac: &Value) -> Option<Vec<Value>> {
    preset
        .steps
        .iter()
        .map(|s| {
            let row = indoor(ac, &s.device)?;
            if row["fault"] != 0
                || s.device_key
                    .as_ref()
                    .is_some_and(|v| row["deviceKey"] != *v)
                || !row["allowed"].as_array()?.iter().any(|v| v == &s.property)
            {
                return None;
            }
            let mut command = json!(s);
            command["before"] = row.get(s.property.as_str())?.clone();
            command["deviceKey"] = row.get("deviceKey")?.clone();
            Some(command)
        })
        .collect()
}

pub(super) fn changed(name: &str, current: &Value, previous: &Value) -> bool {
    let (Some(a), Some(b)) = (indoor(current, name), indoor(previous, name)) else {
        return false;
    };
    ["power", "temperature", "mode", "fan", "deviceKey"]
        .iter()
        .any(|k| a[*k] != b[*k])
}

/// A cursor and its event IDs must agree. A new connection or a missing
/// segment disarms all signal-based rules, even for a very recent timestamp.
pub(super) fn continuous(data: &Value, previous: &str) -> bool {
    let Some((epoch, number)) = previous.split_once('.') else {
        return false;
    };
    let Ok(mut n) = number.parse::<u64>() else {
        return false;
    };
    if !epoch.starts_with('s')
        || epoch.len() < 2
        || data["gap"] != false
        || data["transport"] != "native_mips"
    {
        return false;
    }
    let Some(items) = data["items"].as_array().filter(|v| v.len() < 512) else {
        return false;
    };
    for item in items {
        let Some(next) = n.checked_add(1) else {
            return false;
        };
        n = next;
        if item["eventId"] != format!("{epoch}.{n}")
            || item["source"] != "hub_signal"
            || item["transport"] != "native_mips"
        {
            return false;
        }
    }
    data["cursor"] == format!("{epoch}.{n}")
}
pub(super) fn signal_marker(data: &Value, signal: &Signal) -> Option<u64> {
    if data["transport"] != "native_mips"
        || data["gap"] != false
        || data["items"].as_array()?.len() >= 512
    {
        return None;
    }
    let mut newest = 0;
    for item in data["items"].as_array()? {
        if item["did"] == signal.did
            && item["siid"] == signal.siid
            && item["eiid"] == signal.eiid
            && item["source"] == "hub_signal"
            && item["transport"] == "native_mips"
        {
            newest = newest.max(item["observedAt"].as_u64()?);
        }
    }
    Some(newest)
}
