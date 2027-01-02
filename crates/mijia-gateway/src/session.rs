use mijia_service::language::msg;
use std::{
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use mijia_service::{
    Error, Result,
    ports::{
        Connections, Connector, HubIdentity, Lease, LoginCode, LoginDiagnostic, LoginStage,
        Operation,
    },
};
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

/// Bound to one attempt. On cancellation or rejection the callback and its
/// grant are dropped without changing the saved account.
pub struct OnConnect<'a> {
    expected: HubIdentity,
    accept: Box<dyn FnOnce() -> Result<()> + Send + 'a>,
}

impl<'a> OnConnect<'a> {
    pub fn pinned(did: &str, accept: impl FnOnce() -> Result<()> + Send + 'a) -> Self {
        Self {
            expected: crate::transport::hub_identity(did),
            accept: Box::new(accept),
        }
    }
}

/// One fresh login input per attempt. A failed grant waits for replacement
/// or a successful manual connection.
pub trait LoginProvider: Send + Sync {
    fn fresh(&self) -> Operation<'_, LoginCode>;
    fn prepare(&self) -> Operation<'_, (LoginCode, Option<OnConnect<'_>>)> {
        Box::pin(async move { Ok((self.fresh().await?, None)) })
    }
    /// Missing credentials are normal before the first interactive grant.
    fn revision(&self) -> Option<std::time::SystemTime> {
        Some(std::time::UNIX_EPOCH)
    }
    /// The first interactive connection still has a bounded wait in the desktop.
    fn staged(&self) -> bool {
        false
    }
    fn replaceable(&self) -> bool {
        false
    }
}

const POLL: Duration = Duration::from_secs(15);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
const RETRIES: [Duration; 2] = [Duration::from_secs(60), Duration::from_secs(300)];

/// A replacement is authenticated off to the side. Cloned leases keep their
/// original peer and can never silently start talking to its replacement.
pub struct Sessions {
    connector: Arc<dyn Connector>,
    active: RwLock<Option<Lease>>,
    transitions: Mutex<()>,
    next: AtomicU64,
    maintenance_started: AtomicBool,
    maintenance_stopped: AtomicBool,
    retry_at: RwLock<Option<tokio::time::Instant>>,
    diagnostic: RwLock<Option<LoginDiagnostic>>,
    stop_maintenance: CancellationToken,
}

impl Sessions {
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            active: RwLock::new(None),
            transitions: Mutex::new(()),
            next: AtomicU64::new(1),
            maintenance_started: AtomicBool::new(false),
            maintenance_stopped: AtomicBool::new(false),
            retry_at: RwLock::new(None),
            diagnostic: RwLock::new(None),
            stop_maintenance: CancellationToken::new(),
        }
    }

    /// Explicitly started once per server. Only manages connections, never
    /// replays writes. Health checks only read local hub state.
    pub async fn maintain(self: Arc<Self>, address: String, source: Arc<dyn LoginProvider>) {
        if self.maintenance_started.swap(true, Ordering::AcqRel) {
            return;
        }
        tokio::select! {
            biased;
            _ = self.stop_maintenance.cancelled() => (),
            _ = self.monitor(&address, source.as_ref()) => (),
        }
    }

    async fn monitor(&self, address: &str, source: &dyn LoginProvider) {
        let mut generation = self.next.load(Ordering::Relaxed);
        let mut version = None;
        let mut failures = 0usize;
        let mut used_short_retry = false;
        let mut next_try = tokio::time::Instant::now();
        let mut watched = 0;
        let mut missed = 0;
        let mut check_at = next_try;
        let interval = Duration::from_secs(60);
        loop {
            if let Some(lease) = self.active() {
                let now = tokio::time::Instant::now();
                if watched != lease.generation {
                    watched = lease.generation;
                    missed = 0;
                    check_at = now + interval;
                }
                if now >= check_at {
                    check_at = now + interval;
                    match lease.probe().await {
                        Ok(()) => missed = 0,
                        Err(Error::Busy(_)) => {}
                        Err(_) => missed += 1,
                    }
                    if missed >= 3 {
                        let _turn = self.transitions.lock().await;
                        if self.active().is_some_and(|l| l.generation == watched) {
                            eprintln!("hub login: no heartbeat after three checks, recovering");
                            let _ = timeout(Duration::from_secs(5), lease.hub.close()).await;
                        }
                        missed = 0;
                    }
                }
                sleep(POLL).await;
                continue;
            }

            if watched != 0 {
                eprintln!("hub login: connection lost, starting recovery");
                watched = 0;
            }
            // A completed manual login or a replaced grant starts a new cycle.
            let current = self.next.load(Ordering::Relaxed);
            let Some(revision) = source.revision() else {
                self.set_retry(None);
                self.record(None);
                version = None;
                self.maintenance_stopped.store(false, Ordering::Release);
                sleep(Duration::from_secs(2)).await;
                continue;
            };
            if generation != current || version != Some(revision) {
                generation = current;
                version = Some(revision);
                self.set_retry(None);
                failures = 0;
                used_short_retry = false;
                next_try = tokio::time::Instant::now();
                self.maintenance_stopped.store(false, Ordering::Release);
            }
            if self.maintenance_stopped.load(Ordering::Acquire) {
                sleep(if source.replaceable() {
                    Duration::from_secs(2)
                } else {
                    POLL
                })
                .await;
                continue;
            }
            let delay = next_try.saturating_duration_since(tokio::time::Instant::now());
            if !delay.is_zero() {
                sleep(delay.min(POLL)).await;
                continue;
            }
            {
                let _turn = self.transitions.lock().await;
                if self.stop_maintenance.is_cancelled() {
                    return;
                }
                if self.active().is_some() || self.next.load(Ordering::Relaxed) != generation {
                    continue;
                }
                self.set_retry(None);
                self.record(None);
                let started = tokio::time::Instant::now();
                match self.try_login_locked(address, source).await {
                    Ok(()) => {
                        eprintln!("hub login: connected after {failures} failed attempts");
                        failures = 0;
                    }
                    Err((stage, err)) => {
                        let failure = LoginDiagnostic::failure(stage, &err, started.elapsed());
                        self.record(Some(failure));
                        if let Ok(line) = serde_json::to_string(&failure) {
                            eprintln!("hub login diagnostic: {line}");
                        }
                        // Only a new, unpromoted grant gets one short network retry.
                        // A connected hub, a rejection or an identity/storage failure never does.
                        if failures == 0
                            && generation == 1
                            && source.staged()
                            && stage != LoginStage::Persist
                            && matches!(err, Error::Disconnected | Error::Timeout(_))
                        {
                            let delay = Duration::from_secs(3);
                            next_try = tokio::time::Instant::now() + delay;
                            self.set_retry(Some(next_try));
                            used_short_retry = true;
                            failures = 1;
                            continue;
                        }
                        match (stage, err) {
                            (
                                _,
                                Error::Disconnected
                                | Error::Timeout(_)
                                | Error::Busy(_)
                                | Error::Protocol(_),
                            )
                            | (LoginStage::Connect, Error::LoginRejected | Error::Rejected(_)) => {
                                let index = failures.saturating_sub(usize::from(used_short_retry));
                                let delay = RETRIES[index.min(RETRIES.len() - 1)];
                                failures = failures.saturating_add(1);
                                next_try = tokio::time::Instant::now() + delay;
                                self.set_retry(Some(next_try));
                                eprintln!(
                                    "hub login: attempt {failures}, retry in {}s",
                                    delay.as_secs()
                                );
                            }
                            _ => {
                                self.maintenance_stopped.store(true, Ordering::Release);
                                eprintln!(
                                    "hub login: waiting for updated authorization or manual login"
                                );
                                continue;
                            }
                        }
                    }
                }
            }
            sleep(POLL).await;
        }
    }

    fn record(&self, diagnostic: Option<LoginDiagnostic>) {
        if let Ok(mut current) = self.diagnostic.write() {
            *current = diagnostic;
        }
    }

    fn set_retry(&self, at: Option<tokio::time::Instant>) {
        if let Ok(mut retry) = self.retry_at.write() {
            *retry = at;
        }
    }

    async fn try_login_locked(
        &self,
        address: &str,
        source: &dyn LoginProvider,
    ) -> std::result::Result<(), (LoginStage, Error)> {
        let deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
        let (code, on_connect) = tokio::time::timeout_at(deadline, source.prepare())
            .await
            .unwrap_or(Err(Error::Timeout("automatic login")))
            .map_err(|err| (LoginStage::Grant, err))?;
        if self.stop_maintenance.is_cancelled() {
            return Err((LoginStage::Connect, Error::Disconnected));
        }
        tokio::time::timeout_at(
            deadline,
            self.connect_locked(address.to_owned(), code, on_connect),
        )
        .await
        .unwrap_or(Err((
            LoginStage::Connect,
            Error::Timeout("automatic login"),
        )))
    }

    async fn connect_locked(
        &self,
        address: String,
        code: LoginCode,
        on_connect: Option<OnConnect<'_>>,
    ) -> std::result::Result<(), (LoginStage, Error)> {
        let hub = self
            .connector
            .connect(address, code)
            .await
            .map_err(|err| (LoginStage::Connect, err))?;
        if !hub.is_connected() {
            let _ = hub.close().await;
            return Err((LoginStage::Connect, Error::Disconnected));
        }
        if let Some(ready) = on_connect {
            let result = if self.stop_maintenance.is_cancelled() {
                Err((LoginStage::Connect, Error::Disconnected))
            } else if hub.identity() != Some(ready.expected) {
                Err((
                    LoginStage::Connect,
                    Error::Conflict("cannot verify automatic hub identity"),
                ))
            } else {
                (ready.accept)().map_err(|err| (LoginStage::Persist, err))
            };
            if let Err(error) = result {
                let _ = hub.close().await;
                return Err(error);
            }
        }
        self.set_retry(None);
        self.record(None);
        let generation = self.next.fetch_add(1, Ordering::Relaxed);
        let previous = self
            .active
            .write()
            .map_err(|_| (LoginStage::Connect, Error::Disconnected))?
            .replace(Lease { generation, hub });
        self.maintenance_stopped.store(false, Ordering::Release);
        if let Some(old) = previous {
            let _ = old.hub.close().await;
        }
        Ok(())
    }
}

impl Connections for Sessions {
    fn automatic_login(&self) -> Option<&'static str> {
        if !self.maintenance_started.load(Ordering::Acquire) {
            return None;
        }
        if self.stop_maintenance.is_cancelled() {
            return Some("paused");
        }
        if self.active().is_some() {
            Some("active")
        } else if self.maintenance_stopped.load(Ordering::Acquire) {
            Some("stopped")
        } else {
            Some("pending")
        }
    }

    fn login_diagnostic(&self) -> Option<LoginDiagnostic> {
        *self.diagnostic.read().ok()?
    }

    fn retry_after_seconds(&self) -> Option<u64> {
        if self.automatic_login() != Some("pending") {
            return None;
        }
        let retry = (*self.retry_at.read().ok()?)?;
        let delay = retry.saturating_duration_since(tokio::time::Instant::now());
        Some(delay.as_secs() + u64::from(delay.subsec_nanos() != 0))
    }

    fn writer(&self) -> &Mutex<()> {
        &self.transitions
    }

    fn active(&self) -> Option<Lease> {
        self.active
            .read()
            .ok()?
            .clone()
            .filter(|lease| lease.hub.is_connected())
    }

    fn login(&self, address: String, code: LoginCode, replace: bool) -> Operation<'_, ()> {
        Box::pin(async move {
            let _turn = self.transitions.lock().await;
            if !replace && self.active().is_some() {
                // 排队期间另一位客户端已登录，不能把本次请求的地址当作实际网关。
                return Err(Error::Conflict(msg(
                    "网关已连接且可直接使用",
                    "The hub is already connected and ready",
                )));
            }
            self.connect_locked(address, code, None)
                .await
                .map_err(|(_, err)| err)
        })
    }

    fn disconnect(&self) -> Operation<'_, ()> {
        Box::pin(async {
            // Cancel in-flight automatic work before waiting for the lock it
            // may hold. Subsequent manual logins remain available.
            self.stop_maintenance.cancel();
            let _turn = self.transitions.lock().await;
            let previous = self.active.write().map_err(|_| Error::Disconnected)?.take();
            if let Some(old) = previous {
                old.hub.close().await?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::ports::{Hub, HubReader, ReadMethod, WriteMethod};
    use serde_json::Value;

    struct Fake(AtomicBool, &'static str);
    impl HubReader for Fake {
        fn read(&self, method: ReadMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            Box::pin(async move {
                match (self.1, method) {
                    ("silent", _) => return Err(Error::Timeout("probe")),
                    ("refuse probes", _) | ("no scopes", ReadMethod::GetVarScopeList) => {
                        return Err(Error::Rejected("probe"));
                    }
                    _ => {}
                }
                if self.is_connected() {
                    Ok(Value::Null)
                } else {
                    Err(Error::Disconnected)
                }
            })
        }
    }
    impl Hub for Fake {
        fn identity(&self) -> Option<HubIdentity> {
            Some(crate::transport::hub_identity("12345"))
        }
        fn is_connected(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
        fn close(&self) -> Operation<'_, ()> {
            self.0.store(false, Ordering::Release);
            Box::pin(async { Ok(()) })
        }
        fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            panic!("unexpected mutation")
        }
    }
    struct Factory(AtomicU64);
    impl Connector for Factory {
        fn connect(&self, address: String, _: LoginCode) -> Operation<'_, Arc<dyn Hub>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                if address == "reject" {
                    return Err(Error::LoginRejected);
                }
                Ok(Arc::new(Fake(AtomicBool::new(true), "online")) as Arc<dyn Hub>)
            })
        }
    }

    fn dummy() -> LoginCode {
        LoginCode::parse("0".repeat(6)).unwrap()
    }

    #[tokio::test]
    async fn enrollment_commits_only_after_a_verified_connection() -> Result<()> {
        let sessions = Sessions::new(Arc::new(Factory(AtomicU64::default())));
        let committed = AtomicU64::default();
        let accept = || {
            committed.fetch_add(1, Ordering::Relaxed);
            Ok(())
        };
        for (address, did) in [("reject", "12345"), ("one", "12346")] {
            let accepted = OnConnect::pinned(did, accept);
            assert!(
                sessions
                    .connect_locked(address.into(), dummy(), Some(accepted))
                    .await
                    .is_err()
            );
            assert!(sessions.active().is_none());
            assert_eq!(committed.load(Ordering::Relaxed), 0);
        }
        let failed = OnConnect::pinned("12345", || Err(Error::Storage("staged")));
        assert!(matches!(
            sessions
                .connect_locked("one".into(), dummy(), Some(failed))
                .await,
            Err((LoginStage::Persist, Error::Storage(_)))
        ));
        assert!(sessions.active().is_none());
        let accepted = OnConnect::pinned("12345", accept);
        sessions
            .connect_locked("one".into(), dummy(), Some(accepted))
            .await
            .map_err(|(_, err)| err)?;
        assert!(sessions.active().is_some());
        assert_eq!(committed.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[tokio::test]
    async fn replacement_is_serial_and_failure_keeps_the_original_lease() -> Result<()> {
        let factory = Arc::new(Factory(AtomicU64::new(0)));
        let sessions = Sessions::new(factory.clone());
        let (first, second) = tokio::join!(
            sessions.login("one".into(), dummy(), false),
            sessions.login("two".into(), dummy(), false)
        );
        assert!(matches!(
            (first, second),
            (Ok(()), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(()))
        ));
        let original = sessions.active().unwrap();
        assert_eq!(factory.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            sessions.login("reject".into(), dummy(), true).await,
            Err(Error::LoginRejected)
        ));
        assert_eq!(factory.0.load(Ordering::Relaxed), 2);
        assert_eq!(sessions.active().unwrap().generation, original.generation);
        sessions.login("new".into(), dummy(), true).await?;
        assert_ne!(sessions.active().unwrap().generation, original.generation);
        assert!(!original.hub.is_connected());
        sessions.disconnect().await?;
        assert!(sessions.active().is_none());
        Ok(())
    }

    struct Probe {
        scenario: &'static str,
        issued: AtomicU64,
        connections: AtomicU64,
    }

    impl Probe {
        fn calls(&self) -> (u64, u64) {
            (
                self.issued.load(Ordering::Relaxed),
                self.connections.load(Ordering::Relaxed),
            )
        }

        fn input(sequence: u64) -> Result<LoginCode> {
            LoginCode::parse(format!("{sequence:06}"))
        }
    }

    impl LoginProvider for Probe {
        fn staged(&self) -> bool {
            self.scenario.starts_with("enroll ")
        }
        fn fresh(&self) -> Operation<'_, LoginCode> {
            Box::pin(async move {
                let sequence = self.issued.fetch_add(1, Ordering::Relaxed) + 1;
                match self.scenario {
                    "unavailable" if sequence == 1 => Err(Error::Unavailable("account")),
                    "unavailable" => Self::input(sequence - 1),
                    "cloud outage" if sequence <= 5 => Err(Error::Disconnected),
                    "cloud outage" => Self::input(sequence - 5),
                    "malformed" if sequence == 1 => Err(Error::Protocol("invalid response")),
                    "malformed" => Self::input(sequence - 1),
                    "cloud offline" if sequence == 1 => Err(Error::Disconnected),
                    "cloud offline" => Self::input(sequence - 1),
                    "slow source" => std::future::pending().await,
                    _ => Self::input(sequence),
                }
            })
        }
    }

    impl Connector for Probe {
        fn connect(&self, address: String, code: LoginCode) -> Operation<'_, Arc<dyn Hub>> {
            Box::pin(async move {
                if address != "manual" {
                    let sequence = self.connections.fetch_add(1, Ordering::Relaxed) + 1;
                    assert!(*code.into_bytes() == *Self::input(sequence)?.into_bytes());
                    match self.scenario {
                        "offline" | "enroll offline" => return Err(Error::Disconnected),
                        "enroll dropped" if sequence == 1 => {
                            sleep(Duration::from_secs(9)).await;
                            return Err(Error::Disconnected);
                        }
                        "enroll denied" => return Err(Error::LoginRejected),
                        "recover" if sequence <= 4 => return Err(Error::Disconnected),
                        "identity" if sequence == 1 => {
                            return Err(Error::Conflict("identity mismatch"));
                        }
                        "rejected" if sequence == 1 => return Err(Error::LoginRejected),
                        "slow gateway" => return std::future::pending().await,
                        _ => {}
                    }
                }
                Ok(Arc::new(Fake(AtomicBool::new(true), self.scenario)) as Arc<dyn Hub>)
            })
        }
    }

    async fn start(
        scenario: &'static str,
    ) -> (Arc<Sessions>, Arc<Probe>, tokio::task::JoinHandle<()>) {
        let probe = Arc::new(Probe {
            scenario,
            issued: AtomicU64::default(),
            connections: AtomicU64::default(),
        });
        let sessions = Arc::new(Sessions::new(probe.clone()));
        let task = tokio::spawn(sessions.clone().maintain("automatic".into(), probe.clone()));
        tokio::task::yield_now().await;
        (sessions, probe, task)
    }

    async fn advance(seconds: u64) {
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn first_bind_gets_one_fast_network_retry_with_fresh_code() -> Result<()> {
        let (sessions, probe, task) = start("enroll dropped").await;
        advance(9).await;
        assert_eq!(sessions.retry_after_seconds(), Some(3));
        assert_eq!(
            serde_json::to_value(sessions.login_diagnostic()).unwrap(),
            serde_json::json!({"stage":"connect","code":"offline","elapsedMs":9000})
        );
        advance(2).await;
        assert_eq!(probe.calls(), (1, 1));
        advance(1).await;
        assert_eq!(probe.calls(), (2, 2));
        assert_eq!(sessions.automatic_login(), Some("active"));
        assert_eq!(sessions.login_diagnostic(), None);
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn staged_retry_preserves_existing_backoff_and_skips_rejection() -> Result<()> {
        for (scenario, delay) in [("enroll offline", 3), ("enroll denied", 60)] {
            let (sessions, probe, task) = start(scenario).await;
            assert_eq!(sessions.retry_after_seconds(), Some(delay));
            advance(delay).await;
            assert_eq!(probe.calls(), (2, 2));
            let next = if delay == 3 { 60 } else { 300 };
            assert_eq!(sessions.retry_after_seconds(), Some(next));
            advance(next).await;
            assert_eq!(sessions.retry_after_seconds(), Some(300));
            sessions.disconnect().await?;
            task.await.unwrap();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn maintenance_is_single_and_only_fetches_after_loss() -> Result<()> {
        let (sessions, probe, task) = start("online").await;
        let first = sessions.active().unwrap();
        assert_eq!(sessions.automatic_login(), Some("active"));
        timeout(
            Duration::from_secs(1),
            sessions.clone().maintain("duplicate".into(), probe.clone()),
        )
        .await
        .unwrap();
        advance(15).await;
        assert_eq!(probe.calls(), (1, 1));
        first.hub.close().await?;
        assert_eq!(sessions.automatic_login(), Some("pending"));
        advance(15).await;
        assert_eq!(probe.calls(), (2, 2));
        assert_ne!(sessions.active().unwrap().generation, first.generation);
        assert!(!first.hub.is_connected());
        sessions.disconnect().await?;
        task.await.unwrap();
        advance(600).await;
        assert!(sessions.active().is_none());
        assert_eq!(sessions.automatic_login(), Some("paused"));
        assert_eq!(probe.calls(), (2, 2));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cloud_outage_waits_then_connects_without_another_enrollment() -> Result<()> {
        let (sessions, probe, task) = start("cloud offline").await;
        assert_eq!(probe.calls(), (1, 0));
        assert_eq!(sessions.retry_after_seconds(), Some(60));
        advance(59).await;
        assert_eq!(probe.calls(), (1, 0));
        advance(1).await;
        assert_eq!(probe.calls(), (2, 1));
        assert_eq!(sessions.automatic_login(), Some("active"));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }
    #[tokio::test(start_paused = true)]
    async fn transient_failures_back_off_without_reporting_a_stopped_login() -> Result<()> {
        let (sessions, probe, task) = start("offline").await;
        advance(59).await;
        assert_eq!(probe.calls(), (1, 1));
        advance(1).await;
        assert_eq!(probe.calls(), (2, 2));
        advance(299).await;
        assert_eq!(probe.calls(), (2, 2));
        advance(1).await;
        assert_eq!(probe.calls(), (3, 3));
        assert_eq!(sessions.retry_after_seconds(), Some(300));
        advance(299).await;
        assert_eq!(sessions.automatic_login(), Some("pending"));
        assert_eq!(sessions.retry_after_seconds(), Some(1));
        assert_eq!(probe.calls(), (3, 3));
        sessions.login("manual".into(), dummy(), false).await?;
        let manual = sessions.active().unwrap();
        assert_eq!(sessions.retry_after_seconds(), None);
        advance(15).await;
        assert_eq!(sessions.active().unwrap().generation, manual.generation);
        assert_eq!(probe.calls(), (3, 3));
        manual.hub.close().await?;
        advance(15).await;
        assert_eq!(probe.calls(), (4, 4));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn temporary_outages_recover_without_a_manual_login() -> Result<()> {
        for (scenario, failures) in [
            ("recover", 4),
            ("cloud outage", 5),
            ("malformed", 1),
            ("rejected", 1),
        ] {
            let (sessions, probe, task) = start(scenario).await;
            for attempt in 1..=failures {
                assert_eq!(sessions.automatic_login(), Some("pending"));
                assert_eq!(probe.calls().0, attempt);
                advance(if attempt == 1 { 60 } else { 300 }).await;
            }
            assert_eq!(sessions.automatic_login(), Some("active"));
            assert_eq!(probe.calls().0, failures + 1);
            sessions.disconnect().await?;
            task.await.unwrap();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_successful_manual_connection_unblocks_the_next_recovery() -> Result<()> {
        for (scenario, expected) in [("unavailable", (1, 0)), ("identity", (1, 1))] {
            let (sessions, probe, task) = start(scenario).await;
            advance(1800).await;
            assert_eq!(probe.calls(), expected);
            assert_eq!(sessions.automatic_login(), Some("stopped"));
            assert_eq!(sessions.retry_after_seconds(), None);
            sessions.login("manual".into(), dummy(), false).await?;
            assert_eq!(sessions.automatic_login(), Some("active"));
            sessions.active().unwrap().hub.close().await?;
            advance(15).await;
            assert_eq!(probe.calls(), (2, expected.1 + 1));
            assert_eq!(sessions.automatic_login(), Some("active"));
            sessions.disconnect().await?;
            task.await.unwrap();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_cancels_inflight_automatic_work_and_allows_manual_login() -> Result<()> {
        for (scenario, expected) in [("slow source", (1, 0)), ("slow gateway", (1, 1))] {
            let (sessions, probe, task) = start(scenario).await;
            assert_eq!(probe.calls(), expected);
            timeout(Duration::from_secs(1), sessions.disconnect())
                .await
                .unwrap()?;
            task.await.unwrap();
            sessions.login("manual".into(), dummy(), false).await?;
            advance(600).await;
            assert!(sessions.active().is_some());
            assert_eq!(probe.calls(), expected);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn login_timeout_releases_the_lock_and_backoff_respects_manual_login() -> Result<()> {
        let (sessions, probe, task) = start("slow gateway").await;
        advance(30).await;
        assert!(sessions.writer().try_lock().is_ok());
        sessions.login("manual".into(), dummy(), false).await?;
        let generation = sessions.active().unwrap().generation;
        advance(60).await;
        assert_eq!(sessions.active().unwrap().generation, generation);
        assert_eq!(probe.calls(), (1, 1));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }
    #[tokio::test(start_paused = true)]
    async fn staged_login_waits_for_consent_and_ignores_an_unchanged_rejected_grant() -> Result<()>
    {
        struct Grant(AtomicU64, AtomicU64);
        impl LoginProvider for Grant {
            fn replaceable(&self) -> bool {
                true
            }
            fn revision(&self) -> Option<std::time::SystemTime> {
                let n = self.0.load(Ordering::SeqCst);
                (n != 0).then(|| std::time::UNIX_EPOCH + Duration::from_secs(n))
            }
            fn fresh(&self) -> Operation<'_, LoginCode> {
                Box::pin(async {
                    self.1.fetch_add(1, Ordering::SeqCst);
                    if self.0.load(Ordering::SeqCst) == 1 {
                        Err(Error::LoginRejected)
                    } else {
                        Probe::input(1)
                    }
                })
            }
        }
        let provider = Arc::new(Grant(AtomicU64::new(0), AtomicU64::new(0)));
        let probe = Arc::new(Probe {
            scenario: "ok",
            issued: AtomicU64::new(0),
            connections: AtomicU64::new(0),
        });
        let sessions = Arc::new(Sessions::new(probe));
        let task = tokio::spawn(sessions.clone().maintain("hub".into(), provider.clone()));
        advance(5).await;
        assert_eq!(provider.1.load(Ordering::SeqCst), 0);
        provider.0.store(1, Ordering::SeqCst);
        advance(3).await;
        advance(600).await;
        assert_eq!(provider.1.load(Ordering::SeqCst), 1);
        provider.0.store(2, Ordering::SeqCst);
        advance(3).await;
        assert!(sessions.active().is_some());
        assert_eq!(sessions.automatic_login(), Some("active"));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_half_open_link_is_replaced_after_three_missed_local_probes() -> Result<()> {
        for scenario in ["silent", "refuse probes"] {
            let (sessions, probe, task) = start(scenario).await;
            let first = sessions.active().unwrap();
            advance(15).await;
            for _ in 0..2 {
                advance(60).await;
                assert!(first.hub.is_connected());
            }
            advance(60).await;
            assert!(!first.hub.is_connected());
            advance(15).await;
            assert_eq!(probe.calls(), (2, 2));
            sessions.disconnect().await?;
            task.await.unwrap();
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_unsupported_scope_query_does_not_force_a_login() -> Result<()> {
        let (sessions, probe, task) = start("no scopes").await;
        advance(15).await;
        for _ in 0..4 {
            advance(60).await;
        }
        assert!(sessions.active().unwrap().probe().await.is_ok());
        assert_eq!(probe.calls(), (1, 1));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn three_simulated_days_keep_one_session_and_get_fresh_codes_only_on_loss() -> Result<()>
    {
        let (sessions, probe, task) = start("online").await;
        for hour in 0..72 {
            for _ in 0..240 {
                advance(15).await;
            }
            assert_eq!(probe.calls(), (1 + hour / 24, 1 + hour / 24));
            if hour == 23 || hour == 47 {
                sessions.active().unwrap().hub.close().await?;
            }
        }
        assert_eq!(probe.calls(), (3, 3));
        sessions.disconnect().await?;
        task.await.unwrap();
        Ok(())
    }
}
