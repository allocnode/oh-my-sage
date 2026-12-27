//! Direct LAN access to a provisioned 090615.gateway.ktvrf parent.
//! The token, private host, unit labels and exact grants belong to the NAS.
//! No client-supplied network addresses, synthetic child IDs or cloud fallback.
mod miio;
mod reads;
use reads::{Flight, ReadStats, Reads};

use miio::Peer;
use mijia_service::{
    Error, Result,
    control::{
        Address, Command,
        climate::{VrfRoster, VrfUnit},
    },
    ports::{HubIdentity, Operation},
    telemetry::Reader,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, net::Ipv4Addr, time::Duration};
use tokio::{
    sync::Mutex,
    time::{Instant, timeout, timeout_at},
};
use zeroize::Zeroizing;

const INVALID: Error = Error::Invalid("private VRF configuration");
const UNSENT: Error = Error::NotSent("VRF target or local route not verified");
const MODEL: &str = "090615.aircondition.ktf";
const PORTS: [(u32, u32); 6] = [(2, 1), (2, 2), (2, 3), (2, 4), (3, 2), (4, 2)];
const BUDGET: Duration = Duration::from_secs(11);
const TRANSPORT: &str = "native_miio";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config<'a> {
    hub_did: &'a str,
    parent: String,
    host: Ipv4Addr,
    token: &'a str,
    units: Vec<Unit>,
    #[serde(default)]
    controls: Vec<Address>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unit {
    did: String,
    name: String,
    #[serde(rename = "roomName")]
    room: String,
}

pub struct Vrf {
    identity: HubIdentity,
    peer: Peer,
    parent: String,
    units: Vec<Unit>,
    grants: HashSet<Address>,
    // The physical parent is a single serial bus shared by all its children.
    serial: Mutex<()>,
    reads: Reads,
    stats: ReadStats,
}

fn numeric(s: &str) -> bool {
    (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn label(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= 128 && !s.chars().any(char::is_control)
}

fn writable(s: u32, p: u32) -> bool {
    matches!((s, p), (2, 1 | 2 | 4) | (3, 2))
}

fn valid(port: (u32, u32), value: &Value) -> bool {
    match port {
        (2, 1) => value.is_boolean(),
        (2, 2) | (3, 2) => value.as_u64().is_some_and(|n| n <= 3),
        (2, 3) => value.as_u64().is_some_and(|n| n <= 255),
        (2, 4) => value
            .as_f64()
            .is_some_and(|n| n.fract() == 0. && (16.0..=32.0).contains(&n)),
        (4, 2) => value.as_i64().is_some_and(|n| (-50..=100).contains(&n)),
        _ => false,
    }
}

impl Vrf {
    /// This constructor only validates private configuration. It never sends
    /// packets during setup, and stores no clear-text hex string.
    pub fn new(raw: &[u8], trusted: &str) -> Result<Self> {
        let cfg: Config<'_> = serde_json::from_slice(raw).map_err(|_| INVALID)?;
        let parent = cfg.parent.parse::<u32>().map_err(|_| INVALID)?;
        if cfg.hub_did != trusted
            || !numeric(trusted)
            || parent == 0
            || parent == u32::MAX
            || parent.to_string() != cfg.parent
            || cfg.parent == trusted
            || !cfg.host.is_private()
            || !(1..=16).contains(&cfg.units.len())
            || cfg.controls.len() > cfg.units.len() * 4
        {
            return Err(INVALID);
        }
        let mut token = Zeroizing::new([0; 16]);
        hex::decode_to_slice(cfg.token, &mut *token).map_err(|_| INVALID)?;
        if *token == [0; 16] || *token == [0xff; 16] {
            return Err(INVALID);
        }
        let prefix = format!("proxy.{}.", cfg.parent);
        let mut names = HashSet::new();
        let mut dids = HashSet::new();
        for unit in &cfg.units {
            if !unit.did.strip_prefix(&prefix).is_some_and(numeric)
                || !label(&unit.name)
                || !label(&unit.room)
                || !dids.insert(unit.did.as_str())
                || !names.insert(unit.name.as_str())
            {
                return Err(INVALID);
            }
        }
        let mut grants = HashSet::new();
        for address in cfg.controls {
            match &address {
                Address::Property { did, siid, piid }
                    if dids.contains(did.as_str()) && writable(*siid, *piid) => {}
                _ => return Err(INVALID),
            }
            if !grants.insert(address) {
                return Err(INVALID);
            }
        }
        Ok(Self {
            identity: crate::transport::hub_identity(trusted),
            parent: cfg.parent,
            units: cfg.units,
            grants,
            peer: Peer::new(cfg.host, parent, token),
            serial: Mutex::new(()),
            reads: Reads::default(),
            stats: ReadStats::default(),
        })
    }

    pub fn parent(&self) -> &str {
        &self.parent
    }

    /// Route ownership and write authorization are independent. A denied
    /// address of an enrolled child still belongs to this adapter.
    pub fn owns(&self, address: &Address) -> bool {
        let did = match address {
            Address::Property { did, .. } | Address::Action { did, .. } => did,
        };
        self.units.iter().any(|u| u.did == *did)
    }

    async fn read(&self, request: Value) -> Result<Value> {
        if request["op"] != "vrf_read"
            || request
                .as_object()
                .is_none_or(|obj| obj.keys().any(|k| k != "op" && k != "did"))
        {
            return Err(Error::Invalid("VRF read request"));
        }
        let units = match request.get("did") {
            None => self.units.as_slice(),
            Some(id) => std::slice::from_ref(
                self.units
                    .iter()
                    .find(|u| id == &u.did)
                    .ok_or(Error::Invalid("unbound VRF child"))?,
            ),
        };
        let started = Instant::now();
        let end = started + BUDGET;
        let key = request.get("did").and_then(Value::as_str);
        let leader = match self.reads.enter(key) {
            Flight::Leader(owner) => owner,
            Flight::Follower(mut response) => {
                self.stats.join();
                timeout_at(end, response.changed())
                    .await
                    .map_err(|_| Error::Timeout("shared VRF read"))?
                    .map_err(|_| Error::Unavailable("shared VRF read cancelled"))?;
                return response
                    .borrow()
                    .clone()
                    .ok_or(Error::Unavailable("shared VRF read"));
            }
        };
        let _guard = timeout_at(end, self.serial.lock())
            .await
            .map_err(|_| Error::Busy("VRF bus"))?;
        let result = self.scan(units, end).await;
        self.stats.finished(&result, started.elapsed());
        leader.publish(&result);
        Ok(result)
    }

    pub fn audit(&self) -> Value {
        self.stats.snapshot()
    }

    async fn scan(&self, units: &[Unit], end: Instant) -> Value {
        let mut retry = true;
        let mut session = timeout_at(end, self.peer.open()).await;
        if matches!(session, Ok(Err(Error::Timeout(_) | Error::Unavailable(_))))
            && Instant::now() < end
        {
            self.stats.retry();
            retry = false;
            session = timeout_at(end, self.peer.open()).await;
            if matches!(session, Ok(Ok(_))) {
                self.stats.recovered()
            }
        }
        let mut rows = Vec::with_capacity(units.len());
        let mut retry_index = None;
        for unit in units {
            let did = &unit.did;
            let mut row = json!({"did":did,"name":unit.name,"roomName":unit.room,"model":MODEL,
                "online":false,"values":{}});
            if Instant::now() >= end {
                row["error"] = json!("budget_exhausted")
            } else if let Ok(Ok(bus)) = &session {
                match timeout_at(end, bus.properties(did, &PORTS)).await {
                    Ok(Ok(values)) => read_values(&mut row, values),
                    Ok(Err(Error::Protocol(_))) => row["error"] = json!("invalid_reply"),
                    Ok(Err(_)) => {
                        row["error"] = json!("local_read_failed");
                        // A delayed packet must never be decoded as another child's response.
                        // Abandon this socket. Serve the other children before a single retry.
                        session = timeout_at(end, self.peer.open()).await;
                        if retry {
                            retry_index = Some(rows.len());
                            retry = false;
                        }
                    }
                    Err(_) => row["error"] = json!("budget_exhausted"),
                }
            } else {
                row["error"] = json!("no_local_route");
            }
            rows.push(row);
        }
        if let Some(index) = retry_index
            && let Ok(Ok(bus)) = &session
            && Instant::now() < end
        {
            self.stats.retry();
            if let Ok(Ok(values)) = timeout_at(end, bus.properties(&units[index].did, &PORTS)).await
            {
                if values.len() == PORTS.len() {
                    self.stats.recovered()
                }
                read_values(&mut rows[index], values)
            }
        }
        json!({"route":"vrf_lan","transport":TRANSPORT,"parent":self.parent,"devices":rows})
    }

    async fn write(&self, address: &Address, value: &Value) -> Result<Value> {
        self.write_if(address, value, None).await
    }

    async fn write_if(
        &self,
        address: &Address,
        value: &Value,
        expected: Option<&Value>,
    ) -> Result<Value> {
        let Address::Property { did, siid, piid } = address else {
            return Err(UNSENT);
        };
        let port = (*siid, *piid);
        if !self.allows(address) || !valid(port, value) {
            return Err(UNSENT);
        }
        let _guard = timeout(Duration::from_secs(1), self.serial.lock())
            .await
            .map_err(|_| UNSENT)?;
        self.reads.invalidate();
        let bus = self.peer.open().await.map_err(|_| UNSENT)?;
        // The initial clock handshake alone does not authenticate the peer.
        // Require a valid, correctly addressed property reply before sending
        // a control, including when a previous call used a different socket.
        let before = bus.properties(did, &[port]).await.map_err(|_| UNSENT)?;
        let actual = before.get(&format!("{siid}/{piid}")).ok_or(UNSENT)?;
        if let Some(expected) = expected {
            if !valid(port, expected)
                || (actual != expected
                    && !(actual.is_number() && actual.as_f64() == expected.as_f64()))
            {
                return Ok(
                    json!({"status":"rejected","reason":"property_changed","transport":TRANSPORT}),
                );
            }
            if value == expected {
                return Ok(json!({"status":"unchanged","transport":TRANSPORT}));
            }
        }
        let status = match bus.set(did, port, value).await {
            Ok(0 | 1) => "accepted",
            Ok(_) => "rejected",
            Err(_) => "uncertain",
        };
        Ok(json!({"status":status,"transport":TRANSPORT}))
    }
}

fn read_values(row: &mut Value, values: serde_json::Map<String, Value>) {
    row.as_object_mut().expect("VRF row").shift_remove("error");
    row["online"] = json!(!values.is_empty());
    if values.len() != PORTS.len() {
        row["error"] = json!("incomplete_properties")
    }
    row["values"] = Value::Object(values)
}

impl Reader for Vrf {
    fn identity(&self) -> HubIdentity {
        self.identity
    }

    fn native_vrf(&self) -> Option<VrfRoster> {
        Some(VrfRoster {
            parent: self.parent.clone(),
            units: self
                .units
                .iter()
                .map(|u| VrfUnit {
                    did: u.did.clone(),
                    name: u.name.clone(),
                    room: u.room.clone(),
                })
                .collect(),
        })
    }

    fn control_vrf(&self, cmd: Command, before: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            let address = cmd.address().clone();
            self.write_if(&address, &cmd.wire()["value"], Some(&before))
                .await
        })
    }

    fn fetch(&self, request: Value) -> Operation<'_, Value> {
        Box::pin(self.read(request))
    }

    fn allows(&self, address: &Address) -> bool {
        self.grants.contains(address)
    }

    fn control(&self, command: Command) -> Operation<'_, Value> {
        Box::pin(async move {
            let address = command.address().clone();
            let wire = command.wire();
            self.write(&address, &wire["value"]).await
        })
    }
}

#[cfg(test)]
mod tests;
