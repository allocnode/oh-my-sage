//! The native route has its own trusted child inventory. This path does not
//! consult the Geek Edition, cloud model directory or Home Assistant.
use super::{
    Address, Error, HashSet, Reader, Result, Unit, Value, execute, json, normalize, port, read,
};
use crate::ports::HubIdentity;
use sha2::{Digest, Sha256};
use tokio::time::{Duration, Instant};

const BAD: Error = Error::Invalid("VRF device/property/value");
const MISMATCH: Error = Error::Protocol("native VRF roster mismatch");

#[derive(Clone, PartialEq, Eq)]
pub struct VrfRoster {
    pub parent: String,
    pub units: Vec<VrfUnit>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct VrfUnit {
    pub did: String,
    pub name: String,
    pub room: String,
}

impl VrfUnit {
    /// Stable reference for saved plans and history. Names are not identities.
    pub fn device_key(&self, hub: HubIdentity) -> String {
        let digest = Sha256::new()
            .chain_update(b"mijia/vrf/v1\0")
            .chain_update(hub.0)
            .chain_update(self.did.as_bytes())
            .finalize();
        format!("{digest:x}")[..32].to_owned()
    }
}

impl VrfRoster {
    fn resolve(&self, value: &Value) -> Result<&VrfUnit> {
        let token = value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(BAD)?;
        let mut found = self
            .units
            .iter()
            .filter(|u| u.name == token || u.name.strip_suffix("空调") == Some(token));
        let unit = found.next().ok_or(Error::Invalid("unknown VRF unit"))?;
        if found.next().is_some() {
            return Err(Error::Invalid("ambiguous VRF unit"));
        }
        Ok(unit)
    }

    pub(super) fn verify(
        &self,
        hub: HubIdentity,
        parent: &str,
        rows: &mut [Unit],
        targeted: bool,
    ) -> Result<()> {
        if parent != self.parent || (!targeted && rows.len() != self.units.len()) {
            return Err(MISMATCH);
        }
        for unit in rows {
            let u = self
                .units
                .iter()
                .find(|u| u.did == unit.did)
                .ok_or(MISMATCH)?;
            if unit.state["transport"] != "native_miio"
                || unit.state["name"] != u.name
                || unit.state["roomName"] != u.room
            {
                return Err(MISMATCH);
            }
            unit.state["deviceKey"] = json!(u.device_key(hub));
        }
        Ok(())
    }
}

struct Step<'a> {
    device: &'a VrfUnit,
    key: &'a str,
    address: Address,
    target: Value,
    expected: Option<Value>,
}

impl<'a> Step<'a> {
    fn parse(roster: &'a VrfRoster, hub: HubIdentity, v: &'a Value) -> Result<Self> {
        let device = roster.resolve(&v["device"])?;
        if let Some(pin) = v.get("deviceKey")
            && pin != &device.device_key(hub)
        {
            return Err(Error::Conflict("VRF device binding changed"));
        }
        let key = v["property"].as_str().ok_or(BAD)?;
        let address = port(&device.did, key).ok_or(BAD)?;
        let target = normalize(key, &v["value"]).ok_or(BAD)?;
        let expected = v
            .get("before")
            .map(|v| normalize(key, v).ok_or(BAD))
            .transpose()?;
        Ok(Self {
            device,
            key,
            address,
            target,
            expected,
        })
    }

    fn may_change_cycle(&self) -> bool {
        self.key == "mode" || (self.key == "power" && self.target == true)
    }

    fn preflight(&self, row: &Unit, reader: &dyn Reader) -> Value {
        let state = &row.state;
        let before = &state[self.key];
        let mut change = json!({"transport":state["transport"],"device":state["name"],
            "deviceKey":state["deviceKey"],"property":self.key,"value":self.target,"before":before});
        let reason = if !reader.allows(&self.address) {
            Some("not_authorized")
        } else if before.is_null() {
            Some("unconfirmed_local_property")
        } else if self.expected.as_ref().is_some_and(|v| v != before) {
            Some("property_changed")
        } else {
            None
        };
        if let Some(reason) = reason {
            change["reason"] = json!(reason);
            change["status"] = json!("denied");
        } else {
            change["status"] = json!("preview");
            change["unchanged"] = json!(before == &self.target);
        }
        change
    }
}

const FIELDS: [&str; 5] = ["device", "property", "value", "deviceKey", "before"];

fn steps<'a>(roster: &'a VrfRoster, hub: HubIdentity, args: &'a Value) -> Result<Vec<Step<'a>>> {
    if args.as_object().is_none_or(|map| {
        map.keys()
            .any(|k| !matches!(k.as_str(), "execute" | "steps") && !FIELDS.contains(&k.as_str()))
    }) || args.get("execute").is_some_and(|v| !v.is_boolean())
    {
        return Err(BAD);
    }
    if let Some(raw) = args.get("steps") {
        if FIELDS.iter().any(|k| args.get(*k).is_some()) {
            return Err(BAD);
        }
        let list = raw
            .as_array()
            .filter(|v| (1..=32).contains(&v.len()))
            .ok_or(BAD)?;
        let mut unique = HashSet::new();
        let mut steps = Vec::new();
        for v in list {
            if v.as_object()
                .is_none_or(|m| m.keys().any(|k| !FIELDS.contains(&k.as_str())))
            {
                return Err(BAD);
            }
            let step = Step::parse(roster, hub, v)?;
            if !unique.insert(step.address.clone()) {
                return Err(Error::Invalid("repeated VRF property"));
            }
            steps.push(step);
        }
        Ok(steps)
    } else if FIELDS[1..].iter().any(|k| args.get(*k).is_some()) || args["execute"] == true {
        Ok(vec![Step::parse(roster, hub, args)?])
    } else {
        Ok(vec![])
    }
}

// A single outdoor unit may not support heating and cooling simultaneously.
// Check intermediate states too. Shutting down equipment must still work.
type Cycle = (Option<bool>, Option<u64>);

fn cycles(units: &[Unit]) -> Vec<Cycle> {
    units
        .iter()
        .map(|u| (u.state["power"].as_bool(), u.state["mode"].as_u64()))
        .collect()
}

fn conflicting(states: &[Cycle]) -> Option<bool> {
    let active = |m| states.contains(&(Some(true), Some(m)));
    if active(1) && (active(0) || active(3)) {
        return Some(true);
    }
    states
        .iter()
        .all(|&(power, mode)| power == Some(false) || power == Some(true) && mode.is_some())
        .then_some(false)
}

type Plan = Vec<(usize, Value)>;

fn preview(units: &[Unit], steps: &[Step<'_>], reader: &dyn Reader) -> Result<(Plan, bool)> {
    let mut states = cycles(units);
    let mut conflict = false;
    let mut changes = Vec::new();
    for step in steps {
        let idx = units
            .iter()
            .position(|u| u.did == step.device.did)
            .ok_or(MISMATCH)?;
        let mut change = step.preflight(&units[idx], reader);
        match step.key {
            "power" => states[idx].0 = step.target.as_bool(),
            "mode" => states[idx].1 = step.target.as_u64(),
            _ => {}
        }
        if step.may_change_cycle()
            && states[idx].0 != Some(false)
            && change["unchanged"] != true
            && change["status"] != "denied"
        {
            let reason = match conflicting(&states) {
                Some(true) => {
                    conflict = true;
                    Some("heating_cooling_conflict")
                }
                None => Some("unconfirmed_system_mode"),
                Some(false) => None,
            };
            if let Some(reason) = reason {
                change["status"] = json!("denied");
                change["reason"] = json!(reason);
            }
        }
        changes.push((idx, change));
    }
    Ok((changes, conflict || conflicting(&states) == Some(true)))
}

/// Execute a native plan under the caller's common control lock. Never retry a
/// write. A failed preflight anywhere prevents even the first dispatch.
pub async fn native(reader: &dyn Reader, args: &Value) -> Result<Value> {
    let started = Instant::now();
    let roster = reader
        .native_vrf()
        .ok_or(Error::Unavailable("no native VRF binding"))?;
    let hub = reader.identity();
    let steps = steps(&roster, hub, args)?;
    let execute_now = args["execute"] == true;
    let query = args.get("device").map(|v| roster.resolve(v)).transpose()?;
    let targets: HashSet<_> = steps
        .iter()
        .map(|s| s.device.did.as_str())
        .chain(query.map(|u| u.did.as_str()))
        .collect();
    let targeted = targets.len() == 1 && !steps.iter().any(Step::may_change_cycle);
    let did = if targeted {
        targets.iter().next().copied()
    } else {
        None
    };
    let mut units = read(reader, &roster.parent, did).await?;
    let bound = || reader.identity() == hub && reader.native_vrf().as_ref() == Some(&roster);
    if !bound() {
        return Err(MISMATCH);
    }
    let (plan, mut conflict) = preview(&units, &steps, reader)?;
    let mut complete = plan.iter().all(|(_, c)| c["status"] == "preview");
    let mut changes: Vec<Value> = Vec::new();
    for ((idx, mut change), step) in plan.into_iter().zip(steps) {
        // Prior writes may also change mode or power. Revalidate each cycle
        // transition with current readings, preserving the original plan's
        // before values and never retrying an earlier write.
        if execute_now
            && complete
            && !changes.is_empty()
            && step.may_change_cycle()
            && change["unchanged"] != true
        {
            match read(reader, &roster.parent, None).await {
                Ok(mut fresh) if bound() => {
                    fresh.sort_by_key(|row| units.iter().position(|old| old.did == row.did));
                    for prior in &mut changes {
                        let actual = fresh
                            .iter()
                            .find(|u| u.state["deviceKey"] == prior["deviceKey"]);
                        complete &= still_applied(prior, actual);
                    }
                    units = fresh;
                    let (check, blocked) = preview(&units, std::slice::from_ref(&step), reader)?;
                    conflict |= blocked;
                    if check[0].1["status"] == "denied" {
                        change["status"] = json!("denied");
                        change["reason"] = check[0].1["reason"].clone();
                        complete = false;
                    }
                }
                _ => {
                    change["status"] = json!("denied");
                    change["reason"] = json!("unconfirmed_system_mode");
                    complete = false;
                }
            }
        }
        let unit = &mut units[idx];
        if change["status"] != "denied" && !complete {
            change["status"] = json!("skipped");
            change["reason"] = json!("plan_stopped");
        } else if complete && execute_now {
            let status = if !bound() || !reader.allows(&step.address) {
                "denied"
            } else if change["before"] != unit.state[step.key] {
                change["reason"] = json!("property_changed");
                "denied"
            } else if change["unchanged"] == true {
                change["actual"] = change["before"].clone();
                change["readbackTransport"] = json!("native_miio");
                "unchanged"
            } else if started.elapsed() >= Duration::from_secs(80) {
                change["reason"] = json!("budget_exhausted");
                "skipped"
            } else {
                execute(
                    reader,
                    &roster.parent,
                    unit,
                    step.key,
                    step.address,
                    &mut change,
                )
                .await
            };
            change["status"] = json!(status);
            complete = matches!(status, "verified" | "unchanged");
            if status == "verified" {
                // A mode or power write can reset an earlier target.
                for earlier in &mut changes {
                    if earlier["deviceKey"] == unit.state["deviceKey"] {
                        complete &= still_applied(earlier, Some(unit));
                    }
                }
            }
        }
        changes.push(change);
    }
    if execute_now
        && complete
        && changes.len() > 1
        && changes.iter().any(|v| v["status"] == "verified")
    {
        // Once the bus has settled, verify the entire combination together.
        // An inconclusive final read never causes another dispatch.
        let target = if targeted {
            targets.iter().next().copied()
        } else {
            None
        };
        let result = read(reader, &roster.parent, target)
            .await
            .ok()
            .filter(|_| bound());
        for change in &mut changes {
            let unit = result.as_ref().and_then(|rows| {
                rows.iter()
                    .find(|u| u.state["deviceKey"] == change["deviceKey"])
            });
            complete &= still_applied(change, unit);
        }
        if let Some(rows) = result {
            units = rows;
        }
    }
    let observed_conflict = if targeted
        || changes
            .iter()
            .any(|c| c["status"] == "uncertain" || c["reason"] == "unconfirmed_system_mode")
    {
        None
    } else {
        conflicting(&cycles(&units))
    };
    units.retain(|u| targets.is_empty() || targets.contains(u.did.as_str()));
    if changes.is_empty() {
        complete = units.iter().all(|u| u.state.get("errors").is_none());
    }
    let mut report = json!({"localOnly":true,"route":"vrf_lan","transport":"native_miio","execute":execute_now,
        "count":units.len(),"complete":complete});
    report["devices"] = Value::Array(units.into_iter().map(|u| u.state).collect());
    if !targeted {
        report["modeConflict"] = json!(conflict);
        report["observedModeConflict"] = json!(observed_conflict);
    }
    if args.get("steps").is_some() {
        report["changes"] = Value::Array(changes);
    } else if let Some(change) = changes.pop() {
        report["change"] = change;
    }
    Ok(report)
}

fn still_applied(change: &mut Value, unit: Option<&Unit>) -> bool {
    let actual = unit.and_then(|u| u.state.get(change["property"].as_str()?));
    if actual == Some(&change["value"]) {
        return true;
    }
    change["status"] = json!(if actual.is_some() {
        "mismatch"
    } else {
        "uncertain"
    });
    change["reason"] = json!("combined_readback_failed");
    change["finalActual"] = json!(actual);
    false
}

#[cfg(test)]
mod tests;
