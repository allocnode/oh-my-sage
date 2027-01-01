use super::*;
pub fn lint_automation(raw: &[u8]) -> Result<Value> {
    if raw.len() > 65536 {
        return Err(Error::Invalid("oversize automation policy"));
    }
    let mut policy: Policy =
        serde_json::from_slice(raw).map_err(|_| Error::Invalid("automation policy syntax"))?;
    let valid = policy.valid(&policy.hub_did) && policy.expand_comfort().is_some();
    Ok(
        json!({"valid":valid,"rules":policy.rules.len(),"presets":policy.presets.len(),"comfort":policy.comfort.len(),"mode":policy.mode}),
    )
}
impl Operations {
    pub(in crate::tools) async fn automation_inspect(&self, args: &Value) -> Result<Value> {
        let policy = self.current_policy()?;
        let targets: Vec<_> = policy
            .rules
            .iter()
            .filter(|r| {
                args["rule"].as_str().is_none_or(|q| q == r.id)
                    && args["device"].as_str().is_none_or(|d| {
                        policy.preset(r).is_some_and(|p| {
                            p.steps
                                .iter()
                                .any(|s| d == s.device || s.device.strip_suffix("空调") == Some(d))
                        })
                    })
            })
            .collect();
        let ids: BTreeSet<_> = targets.iter().map(|r| r.id.as_str()).collect();
        if ids.is_empty() && (args.get("rule").is_some() || args.get("device").is_some()) {
            return Err(Error::Invalid("unknown rule or device"));
        }
        match args["op"].as_str() {
            Some("simulate") => simulate(&policy, &args["snapshot"], &ids),
            Some("conflicts") => {
                let mut risks = vec![];
                for (i, a) in targets.iter().enumerate() {
                    let first = policy.preset(a).ok_or(Error::Invalid("preset"))?;
                    for b in targets.iter().skip(i + 1) {
                        let second = policy.preset(b).ok_or(Error::Invalid("preset"))?;
                        let mut direct = false;
                        let mut overlap = false;
                        for x in &first.steps {
                            for y in &second.steps {
                                if x.device == y.device && x.property == y.property {
                                    overlap = true;
                                    direct |= x.value != y.value;
                                }
                            }
                        }
                        if overlap {
                            risks.push(json!({"left":a.id,"right":b.id,"type":if direct{"opposed_values"}else{"shared_target"}}));
                        }
                    }
                }
                Ok(json!({"potential":true,"count":risks.len(),"conflicts":risks}))
            }
            Some("lint") => {
                let r = self
                    .reader
                    .as_deref()
                    .ok_or(Error::Unavailable("VRF reader missing"))?;
                let roster = r
                    .native_vrf()
                    .ok_or(Error::Unavailable("native VRF unavailable"))?;
                let mismatches = policy
                    .presets
                    .iter()
                    .filter(|p| {
                        p.steps.iter().any(|s| {
                            !roster.units.iter().any(|u| {
                                s.device == u.name
                                    && s.device_key
                                        .as_ref()
                                        .is_none_or(|k| *k == u.device_key(r.identity()))
                            })
                        })
                    })
                    .map(|p| &p.id)
                    .collect::<Vec<_>>();
                Ok(
                    json!({"valid":mismatches.is_empty(),"mismatchedPresets":mismatches,"mode":policy.mode,"rules":policy.rules.len()}),
                )
            }
            Some("explain") => {
                let book = self.automation.ledger.lock().await;
                let book = book.as_ref().ok_or(Error::Unavailable("worker starting"))?;
                let entries = book
                    .history
                    .iter()
                    .rev()
                    .filter(|event| event["rule"].as_str().is_some_and(|id| ids.contains(id)))
                    .take(args["limit"].as_u64().unwrap_or(40).clamp(1, 128) as usize)
                    .collect::<Vec<_>>();
                Ok(
                    json!({"events":entries,"count":entries.len(),"paused":book.paused,"reviewRequired":book.blocked,"at":self.clock.millis()}),
                )
            }
            _ => Err(Error::Invalid("automation inspection")),
        }
    }
}
fn simulate(p: &Policy, snapshot: &Value, ids: &BTreeSet<&str>) -> Result<Value> {
    const BAD: Error = Error::Invalid("synthetic automation frame");
    let frames = snapshot["frames"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(snapshot));
    if !(1..=1000).contains(&frames.len()) {
        return Err(BAD);
    }
    let mut runtime = Runtime::new(p);
    let mut book = Ledger::default();
    let mut events = VecDeque::new();
    let mut total = 0;
    let mut last = 0;
    for input in frames {
        let at = input["at"].as_u64().filter(|t| *t > last).ok_or(BAD)?;
        last = at;
        let mut devices = vec![];
        for d in input["ac"]
            .as_array()
            .filter(|a| a.len() <= 16)
            .ok_or(BAD)?
        {
            let name = d["name"].as_str().ok_or(BAD)?;
            let key = p
                .presets
                .iter()
                .flat_map(|p| &p.steps)
                .find(|s| s.device == name)
                .and_then(|s| s.device_key.as_deref())
                .unwrap_or("test");
            let mut row = json!({"name":name,"transport":"native_miio","deviceKey":key,"online":d["online"]!=false,"allowed":["power","mode","temperature","fan"]});
            for prop in [
                "power",
                "mode",
                "temperature",
                "fan",
                "fault",
                "roomTemperature",
            ] {
                if !d[prop].is_boolean() && !d[prop].is_number() {
                    return Err(BAD);
                }
                row[prop] = d[prop].clone();
            }
            devices.push(row);
        }
        let mut sensors = Sensors::new();
        for s in input["sensors"].as_array().into_iter().flatten() {
            let addr =
                serde_json::from_value(json!({"did":s["did"],"siid":s["siid"],"piid":s["piid"]}))
                    .map_err(|_| BAD)?;
            if sensors.insert(addr, s["value"].clone()).is_some() {
                return Err(BAD);
            }
        }
        let frame = Frame {
            ac: json!({"devices":devices,"transport":"native_miio","localOnly":true}),
            start: at,
            session: None,
            disabled_graphs: BTreeSet::new(),
            sensors,
            markers: p
                .rules
                .iter()
                .map(|r| Some(input["markers"][&r.id].as_u64().unwrap_or(0)))
                .collect(),
            parameters: p
                .rules
                .iter()
                .map(|r| input["parameters"][&r.id].clone())
                .collect(),
            reused: false,
        };
        for j in runtime.plan(p, &frame, at, &mut book, &BTreeMap::new()) {
            let r = &p.rules[j.idx];
            if j.ready() {
                book.cooldowns
                    .insert(r.id.clone(), at.saturating_add(r.cooldown_seconds * 1000));
            }
            if ids.contains(r.id.as_str()) {
                total += 1;
                if events.len() >= 128 {
                    events.pop_front();
                }
                events.push_back(json!({"at":at,"rule":r.id,"status":j.status,"steps":if j.ready(){j.steps.len()}else{0}}));
            }
        }
        runtime.previous = frame.ac;
    }
    Ok(
        json!({"simulated":true,"execute":false,"frames":frames.len(),"evaluations":total,"recent":events}),
    )
}
