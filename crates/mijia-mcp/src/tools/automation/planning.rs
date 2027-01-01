//! Plan a complete observation frame before issuing any control.
//! Competing requests are resolved by physical target, independent of file order.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

impl Policy {
    pub fn preset(&self, r: &Rule) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == r.preset)
    }
    pub fn mixed(&self) -> bool {
        self.rules
            .iter()
            .any(|r| r.trigger.is_none() || !r.conditions.is_empty())
    }
}
impl Preset {
    pub fn targets(&self) -> BTreeSet<String> {
        self.steps.iter().map(|s| s.device.clone()).collect()
    }
    fn variable_plan(&self, params: &Parameters, input: &Value) -> Option<Preset> {
        let mut steps = vec![];
        // Power must be last. An explicit stop never changes the next startup settings.
        for key in ["mode", "temperature", "fan", "power"] {
            if !params.variables().any(|(p, _)| p == key) {
                continue;
            }
            let n = input[key].as_i64()?;
            if n == -1 {
                continue;
            }
            let mut s = self.steps.iter().find(|s| s.property == key)?.clone();
            s.value = match (key, n) {
                ("temperature", 16..=32) | ("fan" | "mode", 0..=3) => json!(n),
                ("power", 0 | 1) if n == 1 || steps.is_empty() => json!(n == 1),
                _ => return None,
            };
            steps.push(s);
        }
        (!steps.is_empty()).then(|| Self {
            id: self.id.clone(),
            steps,
        })
    }
    fn stop(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .all(|s| s.property == "power" && s.value == false)
    }
}
impl Comfort {
    fn plan(
        &self,
        record: &mut Record,
        frame: &Frame,
        base: &Preset,
        now: u64,
    ) -> std::result::Result<Preset, &'static str> {
        let data = || {
            let row = indoor(&frame.ac, &self.device)?;
            let t = frame
                .sensors
                .get(&self.sensor)?
                .as_f64()
                .filter(|t| (-50.0..=100.).contains(t))?;
            Some((row["power"].as_bool()?, row["mode"].as_u64()?, t))
        };
        let Some((power, mode, room)) = data() else {
            record.baseline = None;
            record.band_extra = 0.;
            record.power = None;
            return Err("no_fresh_data");
        };
        let (previous, at) = record.power.get_or_insert((power, now));
        if *previous != power || *at > now {
            *previous = power;
            *at = now
        }
        if !within(now, frame.start, MAX_SAMPLE_MS) {
            record.power = None;
            return Err("expired");
        }
        if power && mode != u64::from(self.mode) {
            return Err("different_mode");
        }
        let night = self.night.as_ref().filter(|n| n.active(now));
        let target = night.map_or(self.target, |n| n.target);
        if self.adaptive {
            if let Some((v, t)) = record.baseline
                && (180000..=600000).contains(&now.saturating_sub(t))
            {
                record.band_extra = (((room - v).abs() - 0.3) * 0.5).clamp(0., 1.);
                record.baseline = Some((room, now));
            } else if record
                .baseline
                .is_none_or(|(_, t)| t > now || now - t > 600000)
            {
                record.baseline = Some((room, now));
                record.band_extra = 0.;
            }
        }
        if !power && let Some(p) = &self.occupancy {
            match frame.sensors.get(p) {
                Some(v) if v == true || v == 1 => (),
                Some(v) if v == false || v == 0 => return Err("vacant_start_blocked"),
                _ => return Err("no_fresh_presence"),
            }
        }
        if !power && self.coordinate {
            if frame.ac["complete"] != true {
                return Err("coordination_incomplete");
            }
            for other in frame.ac["devices"]
                .as_array()
                .ok_or("coordination_incomplete")?
            {
                if other["online"] != true || !other["power"].is_boolean() {
                    return Err("coordination_incomplete");
                }
                if other["power"] == true && other["mode"] != self.mode {
                    return Err("opposing_vrf_mode");
                }
            }
        }
        let band = (self.hysteresis + record.band_extra).min(5.);
        let offset = (room - f64::from(target)) * if self.mode == 0 { 1. } else { -1. };
        if if power { offset > -band } else { offset < band } {
            return Err("deadband");
        }
        let minimum = if power {
            self.min_on_seconds
        } else {
            self.min_off_seconds
        };
        if now - *at < minimum * 1000 {
            return Err("minimum_cycle");
        }
        let mut steps = base.steps.clone();
        if !power && let Some(n) = night {
            for s in &mut steps {
                if s.property == "temperature" {
                    s.value = json!(n.target)
                }
            }
            if let Some(fan) = n.fan {
                let mut s = steps.last().cloned().ok_or("invalid_policy")?;
                s.property = "fan".into();
                s.value = json!(fan);
                steps.insert(steps.len() - 1, s);
            }
        }
        if power {
            steps.retain(|s| s.property == "power");
            steps.first_mut().ok_or("invalid_policy")?.value = json!(false)
        }
        Ok(Preset {
            id: base.id.clone(),
            steps,
        })
    }
}
pub(super) struct Proposal {
    pub idx: usize,
    pub stamp: Option<u64>,
    pub status: &'static str,
    pub targets: BTreeSet<String>,
    pub steps: Vec<Value>,
    pub stop: bool,
    pub manual: u64,
}
impl Proposal {
    pub fn rank(&self) -> (u64, bool) {
        (self.stamp.unwrap_or(0), self.stop)
    }
    pub fn ready(&self) -> bool {
        self.status == "ready"
    }
}
pub(super) fn arbitrate(jobs: &mut [Proposal]) {
    // Count filtered or refused *new* pulses too. An older request must not
    // spring to life after the resident's later request failed validation.
    let mut highest = BTreeMap::new();
    for job in jobs.iter().filter(|j| j.ready() || j.stamp.is_some()) {
        for name in &job.targets {
            let slot = highest.entry(name.clone()).or_insert(((0, false), 0usize));
            if slot.0 < job.rank() {
                *slot = (job.rank(), 1)
            } else if slot.0 == job.rank() {
                slot.1 += 1
            }
        }
    }
    for job in jobs.iter_mut().filter(|j| j.ready()) {
        for name in &job.targets {
            let (rank, count) = highest[name];
            if rank > job.rank() {
                job.status = "superseded";
                break;
            }
            if count > 1 {
                job.status = "conflict";
                break;
            }
        }
    }
    jobs.sort_by_key(|j| (!j.stop, j.stamp.unwrap_or(u64::MAX), j.idx));
}
impl Runtime {
    pub fn plan(
        &mut self,
        policy: &Policy,
        frame: &Frame,
        now: u64,
        book: &mut Ledger,
        manual: &BTreeMap<String, u64>,
    ) -> Vec<Proposal> {
        let mut jobs = Vec::new();
        for (i, r) in policy.rules.iter().enumerate() {
            let Some(base) = policy.preset(r) else {
                continue;
            };
            let rec = &mut self.rules[i];
            let targets = base.targets();
            let stamp = targets
                .iter()
                .filter_map(|d| manual.get(d))
                .copied()
                .max()
                .unwrap_or(0);
            for d in &targets {
                if let Some(&at) = manual.get(d).filter(|&&t| t > 0) {
                    let end = at.saturating_add(policy.manual_seconds * 1000);
                    if end > now {
                        let entry = book.holds.entry(d.clone()).or_default();
                        *entry = (*entry).max(end);
                    }
                }
                if changed(d, &frame.ac, &self.previous) {
                    book.holds
                        .insert(d.clone(), now.saturating_add(policy.manual_seconds * 1000));
                }
            }
            rec.hold_until = targets
                .iter()
                .filter_map(|d| book.holds.get(d))
                .copied()
                .max()
                .unwrap_or(0);
            let hold = now < rec.hold_until;
            let paused = book.active_pause(r, base);
            let reset = book.reset_after(r, base);
            if reset > rec.last_reset || paused || book.needs_review(base) {
                rec.gate.reset();
                rec.power = None;
                rec.baseline = None;
                rec.band_extra = 0.;
                rec.last_reset = reset;
            }
            let mut job = Proposal {
                idx: i,
                stamp: None,
                status: "ready",
                targets,
                steps: vec![],
                stop: false,
                manual: stamp,
            };
            if paused || book.needs_review(base) {
                job.status = if paused { "paused" } else { "review_required" };
                jobs.push(job);
                continue;
            }
            let cooldown = book.cooldowns.get(&r.id).copied().unwrap_or(0);
            rec.gate.cooldown_until = cooldown;
            let dynamic;
            let mut invalid = false;
            let preset = if let Some(ci) = r.thermostat {
                if rec
                    .last_sample
                    .is_some_and(|at| !within(now, at, policy.poll_seconds * 1000 + MAX_SAMPLE_MS))
                {
                    rec.baseline = None;
                    rec.band_extra = 0.;
                    rec.power = None
                }
                rec.last_sample = Some(now);
                match policy.comfort[ci].plan(rec, frame, base, now) {
                    Ok(plan) => {
                        dynamic = plan;
                        &dynamic
                    }
                    Err(reason) => {
                        job.status = reason;
                        jobs.push(job);
                        continue;
                    }
                }
            } else if let Some(params) = r.trigger.as_ref().and_then(|t| t.parameters.as_ref()) {
                match base.variable_plan(params, &frame.parameters[i]) {
                    Some(plan) => {
                        dynamic = plan;
                        &dynamic
                    }
                    None => {
                        invalid = true;
                        base
                    }
                }
            } else {
                base
            };
            let plan = prepared(preset, &frame.ac);
            job.stop = !invalid && preset.stop();
            let explicit_stop = job.stop && r.trigger.is_some();
            let condition = if plan.is_some() && within(now, frame.start, MAX_SAMPLE_MS) {
                conditions(r, &frame.ac, &frame.sensors)
            } else {
                None
            };
            let decision = if r.thermostat.is_some() {
                if condition != Some(true) {
                    Decision::Wait("no_fresh_data")
                } else if hold {
                    Decision::Wait("manual_hold")
                } else if now < cooldown {
                    Decision::Wait("cooldown")
                } else {
                    Decision::Fire
                }
            } else {
                if explicit_stop {
                    rec.gate.cooldown_until = 0
                }
                let result = rec.gate.evaluate(
                    r,
                    now,
                    policy.poll_seconds * 1000 + MAX_SAMPLE_MS,
                    frame.markers[i],
                    condition,
                    hold && !explicit_stop,
                );
                job.stamp = rec.gate.fresh_pulse;
                result
            };
            if let Decision::Wait(reason) = decision {
                job.status = reason
            }
            if invalid && (job.stamp.is_some() || job.ready()) {
                job.status = "invalid_parameters"
            }
            if job.ready() {
                job.steps = plan.unwrap_or_default();
                if job.steps.is_empty() {
                    job.status = "no_fresh_data"
                }
            }
            jobs.push(job);
        }
        arbitrate(&mut jobs);
        // Serialize opted-in starts. Simultaneous non-thermostat requests take precedence.
        let mut starting = jobs.iter().any(|job| {
            job.ready()
                && !job.stop
                && policy.rules[job.idx]
                    .thermostat
                    .is_none_or(|ci| !policy.comfort[ci].coordinate)
        });
        for job in &mut jobs {
            if job.ready()
                && !job.stop
                && policy.rules[job.idx]
                    .thermostat
                    .is_some_and(|ci| policy.comfort[ci].coordinate)
            {
                if starting {
                    job.status = "coordinated_wait";
                    job.steps.clear();
                }
                starting = true;
            }
        }
        jobs
    }
}
