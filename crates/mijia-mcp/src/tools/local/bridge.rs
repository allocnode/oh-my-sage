//! One explicitly enrolled rule-local slot per binding. The graph may
//! request a preset, never supply a DID, method, or arbitrary command value.
use super::{Arc, Connected, Error, Operations, Result, Value, json};
use futures_util::{StreamExt, stream};
use mijia_rules::{ContentRevision, GraphId, VariableId, validation::validate_property_write};
use mijia_service::query;
use serde::Deserialize;
use std::{collections::HashSet, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    hub: String,
    graph: GraphId,
    hash: ContentRevision,
    variable: VariableId,
    did: String,
    urn: String,
    siid: u32,
    piid: Option<u32>,
    eiid: Option<u32>,
    // Absent for an incoming numeric / boolean report or event pulse.
    value: Option<Value>,
    feedback: Option<VariableId>,
}

const BAD: Error = Error::Invalid("local bridge binding");
impl Binding {
    pub fn validate_all(entries: &[Self], trusted: &str) -> Result<()> {
        if !(1..=24).contains(&entries.len()) {
            return Err(BAD);
        }
        let mut slots = HashSet::new();
        let mut writes = HashSet::new();
        let mut reads = HashSet::new();
        for b in entries {
            if b.hub != trusted
                || b.did.trim().is_empty()
                || b.urn.trim().is_empty()
                || b.siid == 0
                || b.piid.is_some() == b.eiid.is_some()
                || b.piid.or(b.eiid) == Some(0)
                || !slots.insert((&b.graph, &b.variable))
                || b.feedback
                    .as_ref()
                    .is_some_and(|f| !slots.insert((&b.graph, f)))
            {
                return Err(BAD);
            }
            let address = (&b.did, b.siid, b.piid);
            match &b.value {
                Some(v) if b.piid.is_some() && (v.is_boolean() || v.is_number()) => {
                    writes.insert(address);
                }
                None if b.feedback.is_none() => {
                    reads.insert(address);
                }
                _ => return Err(BAD),
            }
        }
        if !reads.is_disjoint(&writes) {
            return Err(BAD);
        }
        Ok(())
    }

    async fn request(&self, session: &Connected) -> Result<u64> {
        query::request_timestamp(
            session.inventory.lease().hub.as_ref(),
            &self.graph,
            &self.variable,
        )
        .await
    }
    async fn check(&self, session: &Connected) -> Result<()> {
        let graph = query::graph(session.inventory.lease().hub.as_ref(), &self.graph).await?;
        if !graph.enabled() || graph.revisions()?.hash != self.hash {
            return Err(Error::Conflict("bridge rule disabled or edited"));
        }
        let devices = session.inventory.devices(&[]).await?;
        if devices.get(&self.did).is_none_or(|d| d["urn"] != self.urn) {
            return Err(BAD);
        }
        Ok(())
    }
    async fn dispatch(
        &self,
        ops: &Operations,
        session: &Arc<Connected>,
        stamp: u64,
        target: &Value,
        epoch: &str,
    ) -> Result<bool> {
        let piid = self.piid.ok_or(BAD)?;
        let model = session.inventory.definition(&self.urn).await?;
        if !validate_property_write(&model, self.siid.into(), piid.into(), target) {
            return Err(BAD);
        }
        let address = json!({"did":self.did,"siid":self.siid,"piid":piid});
        let _lock = ops.connections.writer().lock().await;
        let hub = ops.pinned(session)?;
        self.check(session).await?;
        if self.request(session).await? != stamp || !fresh(ops.clock.millis(), stamp) {
            return Err(BAD);
        }
        let receipt = hub
            .set(address.clone(), target.clone(), epoch.to_owned())
            .await?;
        if receipt["status"] != "accepted" {
            return Ok(false);
        }
        // A fresh independent read is required, even after an accepted write.
        let page = hub.fetch(json!({"op":"read","items":[address]})).await?;
        let row = &page["items"][0];
        Ok(row["source"] == "hub"
            && row["did"] == self.did
            && row["siid"] == self.siid
            && row["piid"] == piid
            && (row["value"] == *target
                || [target, &row["value"]].iter().all(|v| {
                    v.as_f64()
                        .is_some_and(|n| n.abs() <= 9_007_199_254_740_991.)
                }) && mijia_rules::same_value(&row["value"], target)))
    }
    async fn tick(
        &self,
        ops: &Operations,
        session: &Arc<Connected>,
        state: &mut Seen,
        feeds: &Feeds,
        request: Option<Result<u64>>,
    ) -> Result<()> {
        let hub = ops.pinned(session)?;
        let guard = |at| fresh(ops.clock.millis(), at) && hub.is_current(&feeds.epoch);
        if let Some(target) = &self.value {
            let stamp = request.ok_or(BAD)??;
            if !state.consume(stamp, ops.clock.millis()) {
                return Ok(());
            }
            let verified = self
                .dispatch(ops, session, stamp, target, &feeds.epoch)
                .await?;
            if let Some(feedback) = &self.feedback
                && self.request(session).await? == stamp
            {
                ops.pinned(session)?;
                session
                    .writer
                    .publish_sample(
                        &self.graph,
                        &self.hash,
                        &|| guard(stamp),
                        Some((&self.variable, stamp)),
                        feedback,
                        json!(if verified { 1 } else { -1 }),
                    )
                    .await?;
            }
        } else {
            let Some(value) = self
                .next_sample(session, feeds, state, ops.clock.millis())
                .await?
            else {
                return Ok(());
            };
            self.check(session).await?;
            ops.pinned(session)?;
            let live = || guard(state.since);
            let publish = |v| {
                session.writer.publish_sample(
                    &self.graph,
                    &self.hash,
                    &live,
                    None,
                    &self.variable,
                    v,
                )
            };
            if self.eiid.is_some() {
                // An existing positive request must cross zero to re-arm > 0.
                if self.request(session).await? != 0 {
                    publish(json!(0)).await?;
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if self.request(session).await? != 0 {
                        return Err(BAD);
                    }
                }
                if !fresh(ops.clock.millis(), value.as_u64().ok_or(BAD)?) {
                    return Err(BAD);
                }
            }
            publish(value).await?;
        }
        Ok(())
    }
    async fn next_sample(
        &self,
        session: &Connected,
        feeds: &Feeds,
        state: &mut Seen,
        now: u64,
    ) -> Result<Option<Value>> {
        if state.since == 0 {
            state.since = now;
            return Ok(None);
        }
        let (page, id) = if let Some(p) = self.piid {
            (&feeds.events, p)
        } else {
            (&feeds.signals, self.eiid.ok_or(BAD)?)
        };
        let Some(row) = page.get(&(self.did.clone(), self.siid.into(), id.into())) else {
            return Ok(None);
        };
        let at = row["observedAt"].as_u64().ok_or(BAD)?;
        if at <= state.since || !fresh(now, at) {
            return Ok(None);
        }
        state.since = at;
        let model = session.inventory.definition(&self.urn).await?;
        if let Some(e) = self.eiid {
            if !model["events"]
                .as_array()
                .is_some_and(|a| a.iter().any(|r| r["siid"] == self.siid && r["eiid"] == e))
            {
                return Err(BAD);
            }
            return Ok(Some(json!(at)));
        }
        if !mijia_rules::validation::validate_property(
            &model,
            self.siid.into(),
            id.into(),
            &row["value"],
            "notify",
        ) {
            return Err(BAD);
        }
        Ok(match &row["value"] {
            Value::Number(_) => Some(row["value"].clone()),
            Value::Bool(v) => Some(json!(u8::from(*v))),
            _ => None,
        })
    }
}

#[derive(Default)]
struct Seen {
    last: Option<u64>,

    since: u64,
    retry_after: u64,
}
fn fresh(now: u64, stamp: u64) -> bool {
    stamp > 0 && now.checked_sub(stamp).is_some_and(|age| age <= 30_000)
}
impl Seen {
    fn consume(&mut self, stamp: u64, now: u64) -> bool {
        if self.last.is_none() {
            self.last = Some(now.max(stamp));
            return false;
        }
        if !fresh(now, stamp) || self.last.is_some_and(|last| stamp <= last) {
            return false;
        }
        self.last = Some(stamp);
        true
    }
}

type Samples = std::collections::HashMap<(String, u64, u64), Value>;
struct Feeds {
    epoch: String,
    events: Samples,
    signals: Samples,
}
impl Operations {
    pub async fn run_bridge(self: Arc<Self>, bindings: Vec<Binding>) {
        let mut states: Vec<Seen> = (0..bindings.len()).map(|_| Seen::default()).collect();
        let mut generation = None;
        let mut signals = String::new();
        let mut events = String::new();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Ok(session) = self.connected() else {
                generation = None;
                continue;
            };
            let Ok(local) = self.pinned(&session) else {
                generation = None;
                continue;
            };
            // A MIPS reconnect changes the feed epoch. Never replay any
            // command observed during the outage.
            let Ok((s, e)) = tokio::try_join!(
                local.fetch(json!({"op":"signals","cursor":signals})),
                local.fetch(json!({"op":"events","cursor":events}))
            ) else {
                generation = None;
                continue;
            };
            let (Some(sc), Some(ec)) = (s["cursor"].as_str(), e["cursor"].as_str()) else {
                generation = None;
                continue;
            };
            let (Some((epoch, _)), Some((event_epoch, _))) =
                (sc.split_once('.'), ec.split_once('.'))
            else {
                generation = None;
                continue;
            };
            if epoch.strip_prefix('s') != Some(event_epoch) {
                generation = None;
                continue;
            }
            signals = sc.to_owned();
            events = ec.to_owned();
            if s["gap"] != false || e["gap"] != false {
                generation = None
            }
            let feeds = Feeds {
                epoch: epoch.to_owned(),
                events: super::index(&e, "piid"),
                signals: super::index(&s, "eiid"),
            };
            let current = (session.inventory.generation(), epoch.to_owned());
            if generation.as_ref() != Some(&current) {
                states.fill_with(Seen::default);
                generation = Some(current);
            }
            // Only initial timestamp reads are independent. Keep dispatch
            // order and recheck freshness and identity inside the writer lock.
            let now = self.clock.millis();
            let active: Vec<_> = (0..bindings.len())
                .filter(|&i| now >= states[i].retry_after)
                .collect();
            let reads = stream::iter(active)
                .map(|i| {
                    let (session, binding) = (&session, &bindings[i]);
                    async move {
                        let stamp = if binding.value.is_some() {
                            Some(binding.request(session).await)
                        } else {
                            None
                        };
                        (i, stamp)
                    }
                })
                .buffered(mijia_service::inventory::SCAN_LIMIT);
            tokio::pin!(reads);
            while let Some((i, stamp)) = reads.next().await {
                let (binding, state) = (&bindings[i], &mut states[i]);
                if binding
                    .tick(&self, &session, state, &feeds, stamp)
                    .await
                    .is_err()
                {
                    *state = Seen {
                        retry_after: self.clock.millis().saturating_add(60_000),
                        ..Default::default()
                    };
                    eprintln!("local bridge: skipped unverified binding");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_replays_after_a_gap_or_duplicate() {
        let mut seen = Seen::default();
        assert!(!seen.consume(10, 11));
        assert!(!seen.consume(10, 12));
        assert!(!seen.consume(12, 11));
        assert!(seen.consume(12, 13));
        assert!(!seen.consume(12, 13));
        assert!(!seen.consume(13, 50_000));
        assert!(!seen.consume(0, 50_000));
        assert!(seen.consume(49_999, 50_000));
    }
    #[test]
    fn rejects_mixed_addresses_duplicate_slots_and_self_feedback() {
        let mut b = json!({"hub":"1","did":"d","urn":"test","graph":"g","hash":"abcdef0123456789","variable":"req","siid":10,"piid":2,"value":1});
        let check = |v| {
            Binding::validate_all(&serde_json::from_value::<Vec<Binding>>(v).unwrap(), "1").is_ok()
        };
        assert!(check(json!([b])));
        assert!(!check(json!([b, b])));
        b["feedback"] = json!("req");
        assert!(!check(json!([b])));
        b["feedback"] = json!("done");
        b["eiid"] = json!(1);
        assert!(!check(json!([b])));
        b.as_object_mut().unwrap().shift_remove("eiid");
        let mut input = b.clone();
        input["variable"] = json!("input");
        input["feedback"] = Value::Null;
        input["value"] = Value::Null;
        assert!(!check(json!([b, input])));
    }
}
