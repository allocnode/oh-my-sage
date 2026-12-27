use super::{Address, INVALID, OFFLINE, VIA, tls::Lease, wire};
use futures_util::{StreamExt, stream};
use mijia_service::{Error, Result};
use rand_core::{OsRng, RngCore};
use rumqttc::{
    Outgoing,
    v5::{
        AsyncClient, ConnectionError, Event, EventLoop, Incoming, MqttOptions,
        mqttbytes::{
            QoS,
            v5::{ConnectReturnCode, SubscribeReasonCode},
        },
    },
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{Notify, Semaphore, oneshot, watch},
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;

const SUB_TIMEOUT: Duration = Duration::from_secs(6);
const READ_TIMEOUT: Duration = Duration::from_millis(2500);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const SYNC: Duration = Duration::from_secs(60);
const QOS: QoS = QoS::ExactlyOnce;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Property,
    Signal,
}
impl Kind {
    fn topic(self, did: &str) -> String {
        let path = match self {
            Self::Property => "property",
            Self::Signal => "event",
        };
        format!("master/appMsg/notify/iot/{did}/{path}/#")
    }
}

struct Subscription {
    device: Option<(Kind, String)>,
    packet: Option<u16>,
    done: oneshot::Sender<bool>,
}

#[derive(Default)]
struct Feed {
    subscribed: BTreeSet<String>,
    serial: u64,
    queue: VecDeque<(u64, Value)>,
}

impl Feed {
    fn add(&mut self, item: Value) {
        self.serial += 1;
        if self.queue.len() >= 2048 {
            self.queue.pop_front();
        }
        self.queue.push_back((self.serial, item));
    }

    fn page(&self, epoch: &str, cursor: &str) -> Value {
        let start = cursor
            .split_once('.')
            .and_then(|(tag, n)| (tag == epoch).then_some(n))
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n <= self.serial);
        // A first snapshot is about current evidence. Returning the oldest
        // page would keep the caller 1536 notifications behind indefinitely.
        const PAGE: usize = 512;
        let mut last = start.unwrap_or_else(|| self.serial.saturating_sub(PAGE as u64));
        let gap = !cursor.is_empty()
            && (start.is_none()
                || self
                    .queue
                    .front()
                    .is_some_and(|(n, _)| *n > last.saturating_add(1)));
        let mut items = Vec::new();
        let count = (self.serial - last).min(self.queue.len() as u64) as usize;
        for (n, v) in self.queue.range(self.queue.len() - count..).take(PAGE) {
            items.push(v.clone());
            last = *n;
        }
        if items.is_empty() {
            last = self.serial;
        }
        json!({"items":items,"gap":gap,"subscriptions":self.subscribed.len(),"cursor":format!("{epoch}.{last}")})
    }
}

#[derive(Default)]
struct State {
    routes: wire::Routes,
    properties: Feed,
    signals: Feed,
    waiting: Option<Subscription>,
    pending: HashMap<u32, oneshot::Sender<Value>>,
    revision: u64,
    dirty: BTreeSet<String>,
    invalidate_all: bool,
}

impl State {
    fn feed(&mut self, kind: Kind) -> &mut Feed {
        match kind {
            Kind::Property => &mut self.properties,
            Kind::Signal => &mut self.signals,
        }
    }

    fn current(&self, did: &str) -> bool {
        !self.invalidate_all && !self.dirty.contains(did)
    }

    fn invalidate(&mut self, message: &Value) {
        self.revision = self.revision.wrapping_add(1);
        let Some(entries) = message["devList"].as_array().filter(|v| !v.is_empty()) else {
            self.invalidate_all = true;
            return;
        };
        for entry in entries {
            let Some(did) = entry.as_str().filter(|s| wire::did_ok(s)) else {
                self.invalidate_all = true;
                break;
            };
            if self.routes.contains_key(did) {
                self.dirty.insert(did.to_owned());
            }
        }
    }

    fn update(&mut self, revision: u64, routes: wire::Routes) -> bool {
        if revision != self.revision {
            return false;
        }
        self.routes = routes;
        self.invalidate_all = false;
        self.dirty.clear();
        // Already received notifications are valid at their observedAt even
        // when an accessory goes offline before the next consumer poll.
        true
    }

    fn acknowledge(&mut self, ack: rumqttc::v5::mqttbytes::v5::SubAck) -> Result<()> {
        let waiting = self.waiting.take().ok_or(OFFLINE)?;
        if waiting.packet != Some(ack.pkid) {
            return Err(OFFLINE);
        }
        let granted = matches!(
            ack.return_codes.as_slice(),
            [SubscribeReasonCode::Success(_)]
        );
        // A PUBLISH can be buffered in the same TLS record as the SUBACK.
        // Commit the subscription here, before handing off to the waiter.
        if granted && let Some((kind, did)) = waiting.device {
            self.feed(kind).subscribed.insert(did);
        }
        let _ = waiting.done.send(granted);
        Ok(())
    }
}

pub(super) struct Session {
    lease: Lease,
    client: AsyncClient,
    state: Mutex<State>,
    epoch: String,
    client_did: String,
    mid: AtomicU32,
    refresh: Notify,
    stop: CancellationToken,
    reads: Semaphore,
}

// Remove cancelled or timed-out transactions immediately. An ambiguous write
// also retires the socket and all packets still sitting in its outgoing queue.
struct InFlight<'a> {
    session: &'a Session,
    id: u32,
    mutation: bool,
}
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.session.state.lock()
            && state.pending.remove(&self.id).is_some()
            && self.mutation
        {
            self.session.stop.cancel();
        }
    }
}

impl Session {
    fn new(
        client: AsyncClient,
        client_did: String,
        lease: Lease,
        stop: CancellationToken,
    ) -> Result<Self> {
        let mut seed = [0u8; 12];
        OsRng.try_fill_bytes(&mut seed).map_err(|_| OFFLINE)?;
        Ok(Self {
            lease,
            client,
            client_did,
            stop,
            epoch: hex::encode(&seed[4..]),
            mid: AtomicU32::new(u32::from_le_bytes(
                seed[..4].try_into().expect("fixed seed"),
            )),
            state: Mutex::default(),
            refresh: Notify::new(),
            reads: Semaphore::new(6),
        })
    }

    pub(super) fn is_live(&self) -> bool {
        !self.stop.is_cancelled() && self.lease.valid()
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        if !self.is_live() {
            return Err(OFFLINE);
        }
        self.state.lock().map_err(|_| OFFLINE)
    }

    fn route(&self, did: &str) -> bool {
        self.lock()
            .is_ok_and(|state| state.current(did) && state.routes.get(did).is_some_and(|r| r.read))
    }

    pub(super) fn bound_model(&self, did: &str, model: &str) -> bool {
        self.lock().is_ok_and(|state| {
            state.current(did)
                && state
                    .routes
                    .get(did)
                    .is_some_and(|r| r.read && r.model.as_deref() == Some(model))
        })
    }

    fn next(&self) -> u32 {
        self.mid.fetch_add(1, Ordering::Relaxed)
    }

    fn notify(&self, topic: &str, body: &[u8]) -> Result<()> {
        let Some(suffix) = topic
            .strip_prefix(&self.client_did)
            .and_then(|s| s.strip_prefix('/'))
        else {
            return Ok(());
        };
        let Some((id, v)) = wire::decode(body) else {
            return Ok(());
        };
        let mut state = self.lock()?;
        if suffix == "reply" {
            if let Some(id) = id
                && let Some(tx) = state.pending.remove(&id)
            {
                let _ = tx.send(v);
            }
        } else if suffix == "appMsg/devListChange" {
            state.invalidate(&v);
            self.refresh.notify_one();
        } else {
            let (kind, mut item) = if let Some(prop) = wire::event(suffix, &v) {
                (Kind::Property, prop)
            } else if let Some(signal) = wire::signal(suffix, &v) {
                (Kind::Signal, signal)
            } else {
                return Ok(());
            };
            let did = item["did"].as_str().ok_or(INVALID)?;
            if !state.current(did)
                || !state.routes.get(did).is_some_and(|r| r.push)
                || !state.feed(kind).subscribed.contains(did)
            {
                return Ok(());
            }
            item["observedAt"] = json!(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| OFFLINE)?
                    .as_millis()
            );
            item["transport"] = json!(VIA);
            if kind == Kind::Signal {
                item["eventId"] = json!(format!(
                    "{}.{}",
                    self.signal_epoch(),
                    state.signals.serial + 1
                ));
            }
            state.feed(kind).add(item);
        }
        Ok(())
    }

    async fn pump(&self, mut eventloop: EventLoop) -> Result<()> {
        // poll() is continuously driven, never interrupted by individual
        // request deadlines. A connection error always drops this loop.
        loop {
            match eventloop.poll().await.map_err(|e| {
                Error::Unavailable(match e {
                    ConnectionError::Tls(_) => "tls_error",
                    ConnectionError::ConnectionRefused(_) => "broker_refused",
                    ConnectionError::Timeout(_) => "timeout",
                    ConnectionError::Io(_) => "io_error",
                    _ => "protocol_error",
                })
            })? {
                Event::Incoming(Incoming::ConnAck(ack))
                    if ack.session_present || ack.code != ConnectReturnCode::Success =>
                {
                    return Err(OFFLINE);
                }
                Event::Incoming(Incoming::Disconnect(_)) => return Err(OFFLINE),
                Event::Incoming(Incoming::Publish(msg)) if !msg.retain => {
                    if let Ok(topic) = std::str::from_utf8(&msg.topic)
                        && !(msg.dup && topic.contains("/event/"))
                    {
                        self.notify(topic, &msg.payload)?;
                    }
                }
                Event::Outgoing(Outgoing::Subscribe(id)) => {
                    let mut state = self.lock()?;
                    state.waiting.as_mut().ok_or(OFFLINE)?.packet = Some(id);
                }
                Event::Incoming(Incoming::SubAck(ack)) => {
                    self.lock()?.acknowledge(ack)?;
                }
                _ => {}
            }
        }
    }

    async fn subscribe(&self, topic: String, device: Option<(Kind, String)>) -> Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.lock()?.waiting = Some(Subscription {
            device,
            packet: None,
            done: tx,
        });
        self.client.try_subscribe(topic, QOS).map_err(|_| OFFLINE)?;
        timeout(SUB_TIMEOUT, rx)
            .await
            .map_err(|_| Error::Unavailable("subscription_error"))?
            .map_err(|_| OFFLINE)
    }

    async fn rpc(&self, topic: &'static str, request: &Value, budget: Duration) -> Result<Value> {
        let id = self.next();
        let bytes = wire::encode(id, &format!("{}/reply", self.client_did), request)?;
        let (tx, rx) = oneshot::channel();
        let mutation = topic == wire::RPC;
        {
            let mut s = self.lock()?;
            if s.pending.len() >= 32 || s.pending.contains_key(&id) {
                return Err(Error::Busy("MIPS pending requests"));
            }
            if topic != wire::ROSTER
                && !request["did"]
                    .as_str()
                    .is_some_and(|did| s.current(did) && s.routes.get(did).is_some_and(|r| r.read))
            {
                return Err(Error::NotSent("MIPS route unavailable"));
            }
            self.client
                .try_publish(topic, QOS, false, bytes)
                .map_err(|_| Error::NotSent("MIPS queue"))?;
            s.pending.insert(id, tx);
        }
        let _ticket = InFlight {
            session: self,
            id,
            mutation,
        };
        tokio::select! {
            biased;
            _=self.stop.cancelled()=>Err(OFFLINE),
            response=timeout(budget,rx)=>response.map_err(|_|Error::Timeout("MIPS response"))?.map_err(|_|OFFLINE)
        }
    }

    async fn synchronize(
        self: &Arc<Self>,
        current: &watch::Sender<Option<Arc<Session>>>,
        status: &watch::Sender<&'static str>,
    ) -> Result<()> {
        if !self
            .subscribe(format!("{}/#", self.client_did), None)
            .await?
            || !self.subscribe(wire::CHANGES.into(), None).await?
        {
            return Err(Error::Unavailable("subscription_error"));
        }
        status.send_replace("syncing");
        loop {
            let revision = self.lock()?.revision;
            let list = self
                .rpc(wire::ROSTER, &json!({}), Duration::from_secs(5))
                .await
                .map_err(|_| Error::Unavailable("roster_error"))?;
            let routes = wire::roster(&list).ok_or(Error::Unavailable("roster_error"))?;
            let desired = routes
                .iter()
                .filter(|(_, r)| r.push)
                .map(|(d, _)| d.clone())
                .collect::<BTreeSet<_>>();
            {
                let mut state = self.lock()?;
                // A list response to a request predating a change cannot
                // re-authorize a stale route. Fetch a new snapshot instead.
                if !state.update(revision, routes) {
                    continue;
                }
            }
            // Each topic has its own SUBACK. An event grant must never be
            // inferred from the property registration, or vice versa.
            for kind in [Kind::Property, Kind::Signal] {
                let old = self.lock()?.feed(kind).subscribed.clone();
                for did in old.difference(&desired) {
                    self.lock()?.feed(kind).subscribed.remove(did);
                    self.client
                        .try_unsubscribe(kind.topic(did))
                        .map_err(|_| OFFLINE)?;
                }
                for did in desired.difference(&old) {
                    self.subscribe(kind.topic(did), Some((kind, did.clone())))
                        .await?;
                }
            }
            if self.lock()?.revision != revision {
                continue;
            }
            if !self.is_live() {
                return Err(OFFLINE);
            }
            status.send_replace("ready");
            current.send_replace(Some(self.clone()));
            tokio::select! { _=sleep(SYNC)=>{},_=self.refresh.notified()=>{} }
        }
    }

    pub(super) fn routes(&self) -> Result<Value> {
        let state = self.lock()?;
        let rows = state
            .routes
            .iter()
            .map(|(did, r)| {
                let mut row=json!({
                    "did":did,"hubRead":r.read && state.current(did),"hubPush":r.push && state.current(did),
                    "transport":VIA
                });
                if state.current(did) {
                    if let Some(ref model) = r.model { row["model"]=json!(model); }
                    if let Some(online) = r.online { row["online"]=json!(online); }
                }
                row
            })
            .collect::<Vec<_>>();
        let wanted: BTreeSet<_> = state
            .routes
            .iter()
            .filter(|(_, route)| route.push)
            .map(|(d, _)| d.clone())
            .collect();
        let verified = !state.invalidate_all
            && state.dirty.is_empty()
            && state.properties.subscribed == wanted
            && state.signals.subscribed == wanted;
        Ok(json!({"devices":rows,"connected":!state.invalidate_all,
            "subscriptions":state.properties.subscribed.len(),
            "signalSubscriptions":state.signals.subscribed.len(),
            "expectedSubscriptions":wanted.len(), "subscriptionsVerified":verified}))
    }

    pub(super) fn signal_epoch(&self) -> String {
        format!("s{}", self.epoch)
    }

    pub(super) fn page(&self, cursor: &str, signals: bool) -> Result<Value> {
        let state = self.lock()?;
        if signals {
            return Ok(state.signals.page(&self.signal_epoch(), cursor));
        }
        Ok(state.properties.page(&self.epoch, cursor))
    }

    async fn read_one(&self, request: &Value) -> std::result::Result<Value, &'static str> {
        let did = request["did"].as_str().ok_or("not_readable")?;
        if !self.route(did) {
            return Err("no_local_route");
        }
        let _permit = self.reads.acquire().await.map_err(|_| "unavailable")?;
        let r = self
            .rpc(wire::READ, request, READ_TIMEOUT)
            .await
            .map_err(|e| {
                if matches!(e, Error::Timeout(_)) {
                    "timeout"
                } else {
                    "unavailable"
                }
            })?;
        if !self.route(did) {
            return Err("no_local_route");
        }
        wire::read_value(&r, request).ok_or("no_value")
    }

    pub(super) async fn read(&self, query: Value) -> Result<Value> {
        let requests = query["items"]
            .as_array()
            .filter(|a| (1..=32).contains(&a.len()))
            .ok_or(INVALID)?;
        let mut seen = std::collections::HashSet::new();
        for r in requests {
            let a: Address = serde_json::from_value(r.clone()).map_err(|_| INVALID)?;
            if !matches!(&a, Address::Property { .. }) || !super::valid_mips(&a) || !seen.insert(a)
            {
                return Err(INVALID);
            }
        }
        let end = Instant::now() + Duration::from_secs(11);
        let items = stream::iter(requests.clone())
            .map(|r| async move {
                let mut row = r.clone();
                row["transport"] = json!(VIA);
                if Instant::now() >= end {
                    row["error"] = json!("budget_exhausted");
                    return row;
                }
                match timeout_at(end, self.read_one(&r)).await {
                    Ok(Ok(value)) => {
                        row["source"] = json!("hub");
                        row["value"] = value;
                    }
                    Ok(Err(reason)) => row["error"] = json!(reason),
                    Err(_) => row["error"] = json!("budget_exhausted"),
                }
                row
            })
            .buffered(6)
            .collect::<Vec<_>>()
            .await;
        Ok(json!({"items":items}))
    }

    pub(super) async fn set(&self, address: Address, value: Value, epoch: &str) -> Result<Value> {
        // The command must use the very same MQTT generation that armed the
        // bridge. No new client lookup between this check and dispatch.
        if self.signal_epoch() != epoch {
            return Err(Error::NotSent("MIPS session changed"));
        }
        let mut request = json!(address);
        request["value"] = value;
        self.dispatch(address, request).await
    }

    // Both paths use the same live connection, address validation, request ID
    // correlation and no-replay policy. Only a typed command may invoke an action.
    pub(super) async fn dispatch(&self, address: Address, request: Value) -> Result<Value> {
        let (Address::Property { did, .. } | Address::Action { did, .. }) = &address;
        if !self.route(did) {
            return Err(Error::NotSent("MIPS unavailable"));
        }
        let id = self.next();
        let request = wire::command(request, id);
        let mut outcome = match self.rpc(wire::RPC, &request, CONTROL_TIMEOUT).await {
            Ok(reply) if self.route(did) => wire::receipt(&reply, &address, id),
            Err(e @ Error::NotSent(_)) => return Err(e),
            _ => json!({"status":"uncertain"}),
        };
        outcome["transport"] = json!(VIA);
        Ok(outcome)
    }
}

pub(super) async fn supervise(
    options: MqttOptions,
    current: watch::Sender<Option<Arc<Session>>>,
    status: watch::Sender<&'static str>,
    lease: Lease,
    stop: CancellationToken,
) {
    let mut delay = 1;
    loop {
        if stop.is_cancelled() || !lease.valid() {
            break;
        }
        status.send_replace("connecting");
        let (client, eventloop) = AsyncClient::new(options.clone(), 128);
        let Ok(s) = Session::new(
            client,
            options.client_id(),
            lease.clone(),
            stop.child_token(),
        )
        .map(Arc::new) else {
            break;
        };
        let result = tokio::select! {
            biased;
            _ = s.stop.cancelled() => Err(OFFLINE),
            _ = lease.expired() => Err(OFFLINE),
            outcome = s.pump(eventloop) => outcome,
            outcome = s.synchronize(&current,&status) => outcome,
        };
        s.stop.cancel();
        status.send_replace(match result {
            Err(Error::Unavailable(
                stage @ ("tls_error" | "broker_refused" | "timeout" | "io_error" | "protocol_error"
                | "roster_error" | "subscription_error"),
            )) => stage,
            _ => "reconnecting",
        });
        if current.send_replace(None).is_some() {
            delay = 1;
        }
        tokio::select! {
            _=stop.cancelled()=>break,
            _=sleep(Duration::from_secs(delay))=>{},
        }
        delay = (delay * 2).min(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rumqttc::v5::mqttbytes::v5::SubAck;

    #[test]
    fn signal_history_is_bounded_and_marks_gaps_and_epoch_changes() {
        let mut feed = Feed::default();
        for n in 1..=2049 {
            feed.add(json!(n));
        }
        assert_eq!(feed.queue.len(), 2048);
        let recent = feed.page("s123", "");
        assert_eq!(recent["cursor"], "s123.2049");
        assert_eq!(recent["items"][0], 1538);
        assert_eq!(recent["items"][511], 2049);
        assert_eq!(recent["gap"], false);
        let page = feed.page("s123", "s123.0");
        assert_eq!(page["gap"], true);
        assert_eq!(page["items"][0], 2);
        assert_eq!(page["items"].as_array().unwrap().len(), 512);
        assert_eq!(page["cursor"], "s123.513");
        let next = feed.page("s123", "s123.513");
        assert_eq!(next["gap"], false);
        assert_eq!(next["items"][0], 514);
        assert_eq!(feed.page("s123", "123.513")["gap"], true);
        assert_eq!(feed.page("s123", "s124.513")["gap"], true);
        assert_eq!(feed.page("s123", "s123.2049")["items"], json!([]));
    }

    #[test]
    fn unrelated_ack_cannot_grant_event_subscription() {
        let (done, _) = oneshot::channel();
        let mut state = State {
            waiting: Some(Subscription {
                packet: Some(12),
                done,
                device: Some((Kind::Signal, "foo".into())),
            }),
            ..State::default()
        };
        assert!(
            state
                .acknowledge(SubAck {
                    pkid: 13,
                    return_codes: vec![SubscribeReasonCode::Success(QOS)],
                    properties: None
                })
                .is_err()
        );
        assert!(state.signals.subscribed.is_empty());
    }

    #[test]
    fn subscription_commits_before_waiter_and_only_on_matching_ack() {
        for grant in [true, false] {
            let mut state = State::default();
            let (done, mut waiter) = oneshot::channel();
            state.waiting = Some(Subscription {
                packet: Some(17),
                done,
                device: Some((Kind::Signal, "sensor".into())),
            });
            state
                .acknowledge(SubAck {
                    pkid: 17,
                    return_codes: vec![if grant {
                        SubscribeReasonCode::Success(QOS)
                    } else {
                        SubscribeReasonCode::NotAuthorized
                    }],
                    properties: None,
                })
                .unwrap();
            assert_eq!(state.signals.subscribed.contains("sensor"), grant);
            assert!(state.properties.subscribed.is_empty());
            assert_eq!(waiter.try_recv(), Ok(grant));
        }
    }

    #[test]
    fn device_change_invalidates_only_affected_routes_and_outdated_rosters() {
        let route = wire::Route {
            model: Some("fixture".into()),
            online: Some(true),
            read: true,
            push: true,
        };
        let mut state = State::default();
        assert!(state.update(
            0,
            wire::Routes::from([
                ("a".to_owned(), route.clone()),
                ("b".to_owned(), route.clone())
            ])
        ));
        state
            .properties
            .queue
            .push_back((1, json!({"did":"a","source":"hub_event"})));
        state.invalidate(&json!({"devList":["a"]}));
        assert!(!state.current("a"));
        assert!(state.current("b"));
        assert!(!state.update(0, wire::Routes::new()));
        assert_eq!(state.routes.len(), 2);
        assert!(state.update(1, wire::Routes::from([("b".to_owned(), route)])));
        assert_eq!(state.properties.queue.len(), 1);
        assert!(!state.routes.contains_key("a"));
        state.invalidate(&json!({"devList":[{}]}));
        assert!(!state.current("b"));
    }
}
