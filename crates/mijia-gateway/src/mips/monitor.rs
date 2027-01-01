//! A long-lived DNS-SD browser gates a separately authenticated, pinned client.
//! No advertised address, MQTT name or certificate can replace a provisioned pin.
use super::{
    Address, Config, Mips,
    discovery::{Advertisement, DiscoveryError, GatewayPin, SERVICE},
    enrollment::{Identity, RENEW_MARGIN, load_identity, read_hub},
};
use mdns_sd::{IfKind, ResolvedService, ServiceDaemon, ServiceEvent};
use mijia_service::{Error, Result, ports::HubIdentity};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const BAD: Error = Error::Invalid("native hub binding");
const UNAVAILABLE: Error = Error::Unavailable("native hub unavailable");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    interface: Ipv4Addr,
    host: Ipv4Addr,
    port: u16,
    group_id: String,
    hub_did: String,
    server_cert_sha256: String,
    #[serde(default, deserialize_with = "deserialize_grants")]
    controls: HashSet<Address>,
}
fn deserialize_grants<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<HashSet<Address>, D::Error> {
    super::grants(Vec::deserialize(input)?).map_err(serde::de::Error::custom)
}
struct Provision {
    settings: Settings,
    dir: PathBuf,
    pin: GatewayPin,
    fingerprint: [u8; 32],
}
impl Provision {
    fn connect(&self, ident: Identity) -> Result<Arc<Mips>> {
        Mips::new(Config {
            addr: SocketAddrV4::new(self.settings.host, self.settings.port),
            hub_did: self.settings.hub_did.clone(),
            client_did: ident.virtual_did,
            ca_pem: ident.ca_pem,
            cert_pem: ident.cert_pem,
            key_pem: ident.key_pem,
            server_cert_sha256: self.fingerprint,
            controls: self.settings.controls.clone(),
        })
        .map(Arc::new)
    }
}
#[derive(Clone)]
struct Status {
    state: &'static str,
    expires: u64,
    epoch: Option<[u8; 32]>,
    client: Option<Arc<Mips>>,
}
#[derive(Clone, Copy, Default)]
struct Renewal {
    provider: Option<&'static str>,
    candidate: Option<&'static str>,
    error: Option<&'static str>,
    checked_at: Option<u64>,
    renewed_at: Option<u64>,
    next_at: Option<u64>,
    expires: u64,
    renewed: bool,
}

impl Status {
    fn info(&self, auto: bool, renewal: Renewal, routes: &Value, time: u64) -> Value {
        // Discovery and authentication are separate. Losing mDNS does not
        // imply a missing or expired certificate.
        let expires = if self.expires != 0 {
            self.expires
        } else {
            renewal.expires
        };
        let remaining = expires.saturating_sub(time);
        let warning = match (expires, remaining) {
            (0, _) => Some("unknown"),
            (_, 0) => Some("expired"),
            (_, 1..=86400) => Some("critical"),
            (_, 1..=RENEW_MARGIN) => Some("due"),
            (_, 1..=604800) => Some("upcoming"),
            _ => None,
        };
        let due = expires > 0 && remaining <= RENEW_MARGIN;
        let connection = self.client.as_ref().map(|c| c.status());
        let verified = routes["subscriptionsVerified"] == true
            && connection == Some("ready")
            && (!renewal.renewed || self.expires >= renewal.expires);
        let phase = if !auto {
            "off"
        } else if renewal.error.is_some() {
            "renewal_failed"
        } else if renewal.checked_at.is_none() {
            "checking"
        } else if renewal.renewed {
            "renewed"
        } else if due {
            "due"
        } else {
            "standby"
        };
        json!({
            "discovery":self.state,"connection":connection,"certificateExpiresAt":expires,
            "certificateWarning":warning, "renewalDue":due,"renewal":phase,
            "renewalProvider":renewal.provider,"directCandidate":renewal.candidate,"renewalError":renewal.error,
            "lastRenewalCheckAt":renewal.checked_at,
            "nextRenewalCheckAt":renewal.next_at.or_else(|| renewal.checked_at.map(|n|n.saturating_add(3600))),
            "postRenewalVerified":renewal.renewed_at.map(|_|verified&&renewal.expires==self.expires),
            "lastRenewalAt":renewal.renewed_at,
            "signalSubscriptions":routes["signalSubscriptions"].as_u64().unwrap_or_default(),
            "expectedSubscriptions":routes["expectedSubscriptions"].as_u64(),
            "subscriptionsVerified":verified
        })
    }
    fn empty(state: &'static str) -> Self {
        Self {
            state,
            expires: 0,
            epoch: None,
            client: None,
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|x| x.as_secs())
        .unwrap_or(u64::MAX)
}

pub struct Central {
    identity: HubIdentity,
    provision: Arc<Provision>,
    renewal: Arc<watch::Sender<Renewal>>,
    auto_renew: bool,
    started: OnceLock<()>,
    state: watch::Sender<Status>,
    stop: CancellationToken,
}
impl Central {
    /// Use only a private, operator-controlled identity directory and the
    /// trusted physical DID from the verified Geek Edition connection.
    pub fn load(dir: &Path, trusted: &str) -> Result<Self> {
        Self::new(&read_hub(dir)?, dir.to_owned(), trusted)
    }

    fn new(raw: &[u8], dir: PathBuf, trusted: &str) -> Result<Self> {
        let settings: Settings = serde_json::from_slice(raw).map_err(|_| BAD)?;
        let mut fingerprint = [0; 32];
        hex::decode_to_slice(&settings.server_cert_sha256, &mut fingerprint).map_err(|_| BAD)?;
        if !settings.interface.is_private()
            || settings.interface == settings.host
            || !dir.is_absolute()
            || settings.hub_did != trusted
            || fingerprint == [0; 32]
        {
            return Err(BAD);
        }
        let pin = GatewayPin::new(
            trusted,
            &settings.group_id,
            SocketAddrV4::new(settings.host, settings.port),
        )
        .map_err(|_| BAD)?;
        Ok(Self {
            identity: crate::transport::hub_identity(trusted),
            provision: Arc::new(Provision {
                settings,
                dir,
                pin,
                fingerprint,
            }),
            renewal: Arc::new(watch::channel(Renewal::default()).0),
            auto_renew: false,
            started: OnceLock::new(),
            state: watch::channel(Status::empty("starting")).0,
            stop: CancellationToken::new(),
        })
    }

    pub fn with_auto_renew(mut self, enabled: bool) -> Self {
        self.auto_renew = enabled;
        self
    }

    pub fn start(&self) {
        self.started.get_or_init(|| {
            let p = self.provision.clone();
            if self.auto_renew {
                let renewal = self.renewal.clone();
                let provision = p.clone();
                let cancel = self.stop.clone();
                tokio::spawn(async move {
                    while !cancel.is_cancelled() {
                        let result = super::enrollment::renew_if_due(
                            &provision.dir,
                            &provision.settings.hub_did,
                        )
                        .await;
                        let checked = now();
                        let mut snapshot = *renewal.borrow();
                        snapshot.candidate = result.as_ref().ok().and_then(|c| c.candidate);
                        snapshot.checked_at = Some(checked);
                        snapshot.renewed = false;
                        snapshot.error = Some("identity_unavailable");
                        if let Ok(check) = result {
                            snapshot.provider = Some(check.provider);
                            snapshot.expires = check.expires_at;
                            snapshot.error = check.renewed.is_err().then_some("issuer_unavailable");
                            if matches!(check.renewed, Ok(true)) {
                                snapshot.renewed_at = Some(checked);
                                snapshot.renewed = true;
                            }
                        }
                        let delay = if snapshot.error.is_some() { 900 } else { 3600 };
                        snapshot.next_at = Some(checked.saturating_add(delay));
                        renewal.send_replace(snapshot);
                        tokio::select! {
                            _ = cancel.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        }
                    }
                });
            }
            let tx = self.state.clone();
            let stop = self.stop.clone();
            tokio::spawn(async move {
                loop {
                    let _ = monitor(&p, &tx, &stop).await;
                    replace(&tx, Status::empty("browser_unavailable"));
                    tokio::select! {
                        _=stop.cancelled()=>break,
                        _=tokio::time::sleep(Duration::from_secs(5))=>{},
                    }
                }
            });
        });
    }
    pub fn identity(&self) -> HubIdentity {
        self.identity
    }

    pub fn status(&self) -> &'static str {
        let state = self.state.borrow();
        state
            .client
            .as_ref()
            .map_or(state.state, |mips| mips.status())
    }

    pub fn route_info(&self, routes: &Value) -> Value {
        self.state
            .borrow()
            .info(self.auto_renew, *self.renewal.borrow(), routes, now())
    }
    pub fn certificate_expires_at(&self) -> Option<u64> {
        let expires = self.state.borrow().expires;
        (expires > 0).then_some(expires)
    }

    pub fn allows(&self, address: &Address) -> bool {
        let state = self.state.borrow();
        state.expires > now()
            && state
                .client
                .as_ref()
                .is_some_and(|mips| mips.allows(address))
    }

    pub fn is_current(&self, epoch: &str) -> bool {
        let state = self.state.borrow();
        state.expires > now()
            && state
                .client
                .as_ref()
                .and_then(|c| c.online())
                .is_some_and(|s| s.signal_epoch() == epoch)
    }

    pub async fn fetch(&self, request: Value) -> Result<Value> {
        let routes = request["op"] == "routes";
        let active = self.active().await?;
        let mut response = active.fetch(request).await?;
        if routes {
            response["certificateExpiresAt"] = json!(self.certificate_expires_at());
        }
        Ok(response)
    }

    /// Capture the generation for multi-step operations. A reconnect between
    /// the preview and dispatch must invalidate the entire operation.
    pub(crate) fn generation(&self, did: &str, model: &str) -> Option<String> {
        self.dispatch_client()
            .ok()?
            .online()
            .filter(|s| s.bound_model(did, model))
            .map(|s| s.signal_epoch())
    }

    pub async fn control(&self, command: super::Command) -> Result<Value> {
        self.dispatch_client()?.control(command).await
    }

    /// No implicit retries. Only dispatch to an already active client.
    pub async fn set(&self, address: Address, value: Value, epoch: &str) -> Result<Value> {
        self.dispatch_client()?.set(address, value, epoch).await
    }

    fn dispatch_client(&self) -> Result<Arc<Mips>> {
        let state = self.state.borrow();
        state
            .client
            .clone()
            .filter(|_| state.expires > now())
            .ok_or(Error::NotSent("no verified local MIPS connection"))
    }

    async fn active(&self) -> Result<Arc<Mips>> {
        self.start();
        let mut state = self.state.subscribe();
        for _ in 0..2 {
            let status = state.borrow_and_update().clone();
            if let Some(client) = status.client.filter(|_| status.expires > now()) {
                return Ok(client);
            }
            if status.state != "starting" {
                break;
            }
            let _ = tokio::time::timeout(Duration::from_secs(3), state.changed()).await;
        }
        Err(UNAVAILABLE)
    }
}
impl Drop for Central {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
struct Record {
    ips: Vec<Ipv4Addr>,
    port: u16,
    txt: Vec<Vec<u8>>,
    expires_at: Instant,
}
impl From<&ResolvedService> for Record {
    fn from(row: &ResolvedService) -> Self {
        let txt = row
            .txt_properties
            .iter()
            .filter(|p| p.key().eq_ignore_ascii_case("profile"))
            .map(|p| [b"profile=".as_slice(), p.val().unwrap_or_default()].concat())
            .collect();
        Self {
            ips: row.get_addresses_v4().into_iter().collect(),
            port: row.port,
            txt,
            expires_at: Instant::now() + Duration::from_secs(90),
        }
    }
}
fn remember(
    records: &mut BTreeMap<String, Record>,
    pin: &GatewayPin,
    name: &str,
    record: Record,
) -> Result<()> {
    // Reuse the pin matcher: even malformed profiles at the pinned IP and
    // conflicting primaries must remain visible to the combined check.
    let txt: Vec<_> = record.txt.iter().map(Vec::as_slice).collect();
    let ad = Advertisement {
        service_type: SERVICE,
        addresses: &record.ips,
        port: record.port,
        txt: &txt,
        expires_at: record.expires_at,
    };
    let now = Instant::now();
    if pin.select(&[ad], now) == Err(DiscoveryError::Missing) {
        records.remove(name);
        return Ok(());
    }
    if records.len() >= 32 && !records.contains_key(name) {
        records.retain(|_, r| r.expires_at > now);
        if records.len() >= 32 {
            return Err(UNAVAILABLE);
        }
    }
    records.insert(name.to_owned(), record);
    Ok(())
}

fn verified(records: &BTreeMap<String, Record>, p: &Provision) -> bool {
    let txt: Vec<Vec<&[u8]>> = records
        .values()
        .map(|r| r.txt.iter().map(Vec::as_slice).collect())
        .collect();
    let t = Instant::now();
    // Do not extend our upper bound by re-reading a cached record.
    let ads: Vec<_> = records
        .values()
        .zip(&txt)
        .map(|(r, fields)| Advertisement {
            service_type: SERVICE,
            addresses: &r.ips,
            port: r.port,
            txt: fields,
            expires_at: r.expires_at,
        })
        .collect();
    p.pin.select(&ads, t).is_ok()
}

fn replace(tx: &watch::Sender<Status>, next: Status) {
    let prev = tx.send_replace(next);
    if let Some(c) = prev.client {
        c.retire();
    }
}

async fn reconcile(p: &Provision, tx: &watch::Sender<Status>, services: &BTreeMap<String, Record>) {
    if !verified(services, p) {
        replace(tx, Status::empty("not_matched"));
        return;
    }
    let dir = p.dir.clone();
    let Ok(Ok(id)) = tokio::task::spawn_blocking(move || load_identity(&dir)).await else {
        replace(tx, Status::empty("identity_invalid_or_expired"));
        return;
    };
    let expires = id.expires_at;
    if expires <= now() {
        replace(
            tx,
            Status {
                expires,
                ..Status::empty("identity_invalid_or_expired")
            },
        );
        return;
    }
    let epoch = Sha256::digest(&id.cert_pem).into();
    if tx.borrow().epoch == Some(epoch) {
        return;
    }
    // Retire the previous MQTT generation before any new client starts.
    if tx.borrow().client.is_some() {
        replace(tx, Status::empty("starting"));
    }
    match p.connect(id) {
        Ok(client) => {
            // Establish the MQTT session and restore subscriptions without
            // waiting for a client request or an active Geek login.
            client.start();
            replace(
                tx,
                Status {
                    state: "matched",
                    epoch: Some(epoch),
                    client: Some(client),
                    expires,
                },
            )
        }
        Err(_) => replace(
            tx,
            Status {
                expires,
                ..Status::empty("invalid_tls_binding")
            },
        ),
    }
}

struct Browser(ServiceDaemon);
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}
async fn monitor(
    p: &Provision,
    tx: &watch::Sender<Status>,
    stop: &CancellationToken,
) -> Result<()> {
    let mut records: BTreeMap<String, Record> = BTreeMap::new();
    loop {
        let browser = Browser(ServiceDaemon::new().map_err(|_| UNAVAILABLE)?);
        let sd = &browser.0;
        sd.disable_interface(IfKind::All).map_err(|_| UNAVAILABLE)?;
        sd.enable_interface(IfKind::Addr(p.settings.interface.into()))
            .map_err(|_| UNAVAILABLE)?;
        let events = sd.browse(SERVICE).map_err(|_| UNAVAILABLE)?;
        // Start a fresh resolver each minute, including fresh TXT records.
        // Keep the prior authenticated route for at most 30 s while rediscovering.
        let reset = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(reset);
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        timer.tick().await;
        loop {
            tokio::select! {
                _=stop.cancelled()=>return Ok(()),
                _=&mut reset=>break,
                _=timer.tick()=>{
                    records.retain(|_,r|r.expires_at>Instant::now());
                }
                event=events.recv_async()=>match event.map_err(|_|UNAVAILABLE)?{
                    ServiceEvent::ServiceResolved(s) if s.ty_domain.eq_ignore_ascii_case(SERVICE)=>{
                        remember(&mut records, &p.pin, &s.fullname, Record::from(s.as_ref()))?;
                    }
                    ServiceEvent::ServiceRemoved(_,name)=>{records.remove(&name);}
                    ServiceEvent::SearchStopped(_)=>return Err(UNAVAILABLE),
                    _=>continue,
                },
            }
            reconcile(p, tx, &records).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_services_do_not_exhaust_the_discovery_cache() {
        let pin = GatewayPin::new(
            "12345",
            "0101010101010101",
            "10.0.0.2:8883".parse().unwrap(),
        )
        .unwrap();
        let record = |n| Record {
            ips: vec![Ipv4Addr::new(10, 0, 0, n)],
            port: 8883,
            txt: vec![],
            expires_at: Instant::now() + Duration::from_secs(90),
        };
        let mut records = BTreeMap::new();
        remember(&mut records, &pin, "conflict", record(2)).unwrap();
        for n in 3..100 {
            remember(&mut records, &pin, &n.to_string(), record(n)).unwrap();
        }
        assert_eq!(records.len(), 1);
        remember(&mut records, &pin, "conflict", record(3)).unwrap();
        assert!(records.is_empty());
    }

    fn binding() -> Value {
        json!({"interface":"10.0.0.1","host":"10.0.0.2","port":8883,
            "group_id":"0101010101010101","hub_did":"12345","server_cert_sha256":"11".repeat(32)})
    }

    impl Central {
        /// Inject only the already authenticated loopback client. A test must
        /// never trigger mDNS discovery or read an identity from disk.
        pub(in crate::mips) fn isolated(client: Mips) -> Self {
            let hub = Self::new(
                binding().to_string().as_bytes(),
                std::env::temp_dir(),
                "12345",
            )
            .unwrap();
            hub.started.set(()).unwrap();
            hub.state.send_replace(Status {
                state: "ready",
                expires: u64::MAX,
                epoch: None,
                client: Some(Arc::new(client)),
            });
            hub
        }
    }

    #[tokio::test]
    async fn binding_cannot_cross_homes_or_start_unrequested_control() {
        let dir = tempfile::tempdir().unwrap();
        let mut binding = binding();
        let make = |cfg: &Value, trusted: &str| {
            Central::new(cfg.to_string().as_bytes(), dir.path().to_owned(), trusted)
        };
        assert!(make(&binding, "12346").is_err());
        let hub = make(&binding, "12345").unwrap();
        assert_eq!(hub.identity(), crate::transport::hub_identity("12345"));
        let property = Address::Property {
            did: "lamp".into(),
            siid: 2,
            piid: 1,
        };
        assert!(!hub.allows(&property));
        assert!(matches!(
            hub.set(property.clone(), json!(true), "offline").await,
            Err(Error::NotSent(_))
        ));
        assert!(hub.started.get().is_none());
        binding["controls"] = json!([property, property]);
        assert!(make(&binding, "12345").is_err());
        binding["controls"] = json!([{"did":"proxy.42.1","siid":2,"piid":1}]);
        assert!(make(&binding, "12345").is_err());
    }

    #[test]
    fn private_legacy_config_loads_without_opening_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hub.json");
        let mut config = binding();
        config["controls"] =
            json!([{"did":"lamp","siid":2,"piid":1},{"did":"lamp","siid":2,"aiid":1}]);
        std::fs::write(&file, config.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let central = Central::load(dir.path(), "12345").unwrap();
        assert!(central.started.get().is_none());
        assert_eq!(central.provision.settings.controls.len(), 2);
        assert!(Central::load(dir.path(), "98765").is_err());
        config["controls"] = json!([{"did":"lamp","siid":2,"piid":1,"aiid":1}]);
        std::fs::write(&file, config.to_string()).unwrap();
        assert!(Central::load(dir.path(), "12345").is_err());
    }
}

#[test]
fn status_keeps_certificate_and_readiness_separate() {
    let state = Status::empty("offline");
    let mut renewal = Renewal {
        expires: 500000,
        provider: Some("direct"),
        checked_at: Some(1),
        ..Default::default()
    };
    let report = state.info(
        true,
        renewal,
        &json!({"subscriptionsVerified":true}),
        499999,
    );
    assert_eq!(report["subscriptionsVerified"], false);
    assert_eq!(report["renewal"], "due");
    assert_eq!(report["certificateWarning"], "critical");
    renewal.error = Some("issuer_unavailable");
    assert_eq!(
        state.info(true, renewal, &Value::Null, 500100)["renewal"],
        "renewal_failed"
    );
    assert_eq!(
        state.info(false, renewal, &Value::Null, 500100)["renewal"],
        "off"
    );
}
