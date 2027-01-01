//! Write-ahead isolation and bounded history for one trusted reader.
//! Commands and setting values are never replayed from this file.
use super::*;
use mijia_service::{Error, ports::Document};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Ledger {
    pub paused: BTreeSet<String>,
    pub blocked: BTreeSet<String>,
    pub holds: BTreeMap<String, u64>,
    pub cooldowns: BTreeMap<String, u64>,
    pub reset: BTreeMap<String, u64>,
    pub history: VecDeque<Value>,
}
impl Ledger {
    pub fn scope(dev: &str) -> String {
        format!("device/{dev}")
    }
    pub fn active_pause(&self, rule: &Rule, p: &Preset) -> bool {
        self.paused.contains(&format!("rule/{}", rule.id))
            || p.steps
                .iter()
                .any(|s| self.paused.contains(&Self::scope(&s.device)))
    }
    pub fn needs_review(&self, p: &Preset) -> bool {
        p.steps.iter().any(|s| self.blocked.contains(&s.device))
    }
    pub fn reset_after(&self, r: &Rule, p: &Preset) -> u64 {
        p.steps
            .iter()
            .map(|s| Self::scope(&s.device))
            .chain([format!("rule/{}", r.id)])
            .filter_map(|key| self.reset.get(&key).copied())
            .max()
            .unwrap_or(0)
    }
    pub fn append(&mut self, v: Value) {
        while self.history.len() >= 256 {
            self.history.pop_front();
        }
        self.history.push_back(v);
    }
}

impl Operations {
    fn ledger_key(&self) -> Result<String> {
        let reader = self
            .reader
            .as_deref()
            .ok_or(Error::Unavailable("missing VRF reader"))?;
        self.native_allowed(reader)?;
        let mut key = String::from("v1/");
        use std::fmt::Write;
        for b in reader.identity().0 {
            let _ = write!(key, "{b:02x}");
        }
        Ok(key)
    }
    pub(super) async fn load_ledger(&self) -> Result<Ledger> {
        let key = self.ledger_key()?;
        let mut doc = self.state.read(Document::Automation).await?;
        if !doc.is_object() {
            return Err(Error::Storage("invalid automation state"));
        }
        match doc.get_mut(&key) {
            None => Ok(Ledger::default()),
            Some(v) => serde_json::from_value(v.take())
                .map_err(|_| Error::Storage("invalid automation journal")),
        }
    }
    pub(super) async fn persist_ledger(&self, book: &Ledger) -> Result<()> {
        let key = self.ledger_key()?;
        let data = json!(book);
        self.state
            .update(
                Document::Automation,
                Box::new(move |v| {
                    if !v.is_object() {
                        return Err(Error::Storage("invalid automation state"));
                    }
                    v[key] = data;
                    Ok(Value::Null)
                }),
            )
            .await?;
        Ok(())
    }
    pub(super) fn current_policy(&self) -> Result<Arc<Policy>> {
        self.automation
            .policy
            .lock()
            .map_err(|_| Error::Unavailable("policy"))?
            .clone()
            .ok_or(Error::Unavailable("automation disabled"))
    }

    pub(in crate::tools) async fn automation_manage(&self, args: &Value) -> Result<Value> {
        let mut guard = self.automation.ledger.lock().await;
        let policy = self.current_policy()?;
        let mut scope = String::new();
        let mut devices = Vec::new();
        let reader = self
            .reader
            .as_deref()
            .ok_or(Error::Unavailable("native VRF required"))?;
        self.native_allowed(reader)?;
        const BAD: Error = Error::Invalid("exact automation rule or unit required");
        match (args["rule"].as_str(), args["device"].as_str()) {
            (Some(name), None) => {
                let p = policy
                    .rules
                    .iter()
                    .find(|r| r.id == name)
                    .and_then(|r| policy.preset(r))
                    .ok_or(BAD)?;
                devices.extend(p.steps.iter().map(|s| s.device.clone()));
                scope.push_str(&format!("rule/{name}"));
            }
            (None, Some(name)) => {
                let roster = reader.native_vrf().ok_or(BAD)?;
                let mut names = roster
                    .units
                    .into_iter()
                    .filter(|d| d.name == name || d.name.strip_suffix("空调") == Some(name));
                let unit = names.next().filter(|_| names.next().is_none()).ok_or(BAD)?;
                scope = Ledger::scope(&unit.name);
                devices.push(unit.name);
            }
            _ => return Err(BAD),
        }
        let mut next = guard
            .as_ref()
            .ok_or(Error::Unavailable("automation initializing"))?
            .clone();
        let now = self.clock.millis();
        let op = args["op"].as_str().ok_or(BAD)?;
        let changed = match op {
            "pause" => next.paused.insert(scope.clone()),
            "resume" => next.paused.remove(&scope),
            "acknowledge" => {
                let mut changed = false;
                for name in &devices {
                    if next.blocked.contains(name) {
                        let data = self
                            .device_control("mijia_climate", &json!({"device":name}))
                            .await?;
                        if indoor(&data, name).is_none_or(|v| v["fault"] != 0) {
                            return Err(Error::Unavailable("fresh local readback required"));
                        }
                        changed |= next.blocked.remove(name);
                    }
                }
                changed
            }
            _ => return Err(Error::Invalid("automation operation")),
        };
        if changed {
            next.reset.insert(scope.clone(), now);
            next.append(json!({"at":now,"scope":scope,"status":op}));
            self.persist_ledger(&next).await?;
            *guard = Some(next.clone());
        }
        Ok(
            json!({"op":op,"target":scope,"changed":changed,"paused":next.paused.contains(&scope),
             "blocked":devices.iter().any(|d|next.blocked.contains(d)),"complete":true,"redispatched":false}),
        )
    }
}
