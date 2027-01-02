//! Only the desktop-owned, persistent helper is supervised. Process liveness
//! comes from the OS; a slow hub or an offline NAS never triggers a restart.
use super::{Services, launch, managed_path};
use crate::Reply;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{Manager, State, ipc::Channel};
use tokio::sync::Notify;

const RETRY: [u64; 3] = [1, 3, 10];
const STABLE: Duration = Duration::from_secs(60);

#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Phase {
    #[default]
    Stopped,
    Running,
    Recovering,
    Failed,
}

#[derive(Default, Serialize)]
pub struct Report {
    state: Phase,
    attempt: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    service: Option<Value>,
}

#[derive(Default)]
struct Watch {
    state: Phase,
    attempts: usize,
    changed: Option<Instant>,
    channel: Option<Channel<Report>>,
}
impl Watch {
    fn notify(&mut self, service: Option<Value>) {
        if let Some(channel) = &self.channel
            && channel
                .send(Report {
                    state: self.state,
                    attempt: self.attempts,
                    service,
                })
                .is_err()
        {
            self.channel = None;
        }
    }
    fn publish(&mut self, state: Phase, now: Instant, service: Option<Value>) {
        self.state = state;
        self.changed = Some(now);
        self.notify(service)
    }
    fn schedule(&mut self, now: Instant) {
        if self.state == Phase::Running
            && self
                .changed
                .is_some_and(|start| now.duration_since(start) >= STABLE)
        {
            self.attempts = 0;
        }
        if self.attempts >= RETRY.len() {
            self.publish(Phase::Failed, now, None)
        } else {
            self.attempts += 1;
            self.publish(Phase::Recovering, now, None)
        }
    }
    fn due(&mut self, now: Instant) -> bool {
        match self.state {
            Phase::Running => {
                self.schedule(now);
                false
            }
            Phase::Recovering => self.changed.is_some_and(|start| {
                now.duration_since(start) >= Duration::from_secs(RETRY[self.attempts - 1])
            }),
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct Supervisor {
    watch: Mutex<Watch>,
    wake: Notify,
}
impl Supervisor {
    fn lock(&self) -> std::sync::MutexGuard<'_, Watch> {
        self.watch.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn reset(&self, state: Phase) {
        let mut watch = self.lock();
        watch.attempts = 0;
        watch.publish(state, Instant::now(), None);
        self.wake.notify_one();
    }
    pub(crate) fn phase(&self) -> Phase {
        self.lock().state
    }

    fn subscribe(&self, channel: Channel<Report>) {
        let mut watch = self.lock();
        watch.channel = Some(channel);
        watch.notify(None);
    }

    pub(super) fn shutdown(&self) {
        *self.lock() = Watch::default();
        self.wake.notify_one();
    }
    async fn tick(&self, services: &Services, profile: impl FnOnce() -> Reply<PathBuf>) {
        // Re-read the profile under its existing exclusive lock on each tick.
        // An intentional stop, new login or switch to NAS takes precedence.
        let Ok(mut active) = services.active.try_write() else {
            return;
        };
        if !active.as_ref().is_some_and(|s| s.managed && s.local)
            || services.worker.running()
            || !self.lock().due(Instant::now())
        {
            return;
        }
        let status = match profile() {
            Ok(dir) => launch(services, &mut active, Some(dir)).await,
            Err(e) => Err(e),
        };
        let mut watch = self.lock();
        if services.worker.exiting() {
            return;
        }
        match status {
            Ok(status) => watch.publish(Phase::Running, Instant::now(), Some(status)),
            Err(_) => watch.schedule(Instant::now()),
        }
    }
}

#[tauri::command]
pub fn watch_worker(services: State<'_, Services>, channel: Channel<Report>) {
    services.supervisor.subscribe(channel);
}

pub(crate) fn start(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let services = app.state::<Services>();
        observe(
            &services,
            || managed_path(&app),
            |phase| crate::tray::status(&app, phase),
        )
        .await;
    });
}

async fn observe(
    services: &Services,
    profile: impl Fn() -> Reply<PathBuf>,
    update: impl Fn(Phase),
) {
    let supervisor = &services.supervisor;
    let mut last = Phase::Stopped;
    while !services.worker.exiting() {
        let phase = supervisor.phase();
        if phase != last {
            update(phase);
            last = phase;
        }
        if matches!(phase, Phase::Running | Phase::Recovering) {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => supervisor.tick(services, &profile).await,
                _ = supervisor.wake.notified() => (),
            }
        } else {
            supervisor.wake.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_crashes_back_off_and_then_wait_for_the_user() {
        let mut watch = Watch::default();
        let mut now = Instant::now();
        watch.publish(Phase::Running, now, None);
        for (n, delay) in RETRY.into_iter().enumerate() {
            assert!(!watch.due(now));
            assert_eq!(watch.state, Phase::Recovering);
            assert_eq!(watch.attempts, n + 1);
            now += Duration::from_secs(delay);
            assert!(!watch.due(now - Duration::from_millis(1)));
            assert!(watch.due(now));
            if n == 0 {
                watch.publish(Phase::Running, now, None)
            } else {
                watch.schedule(now)
            }
        }
        assert_eq!(watch.state, Phase::Failed);
        assert!(!watch.due(now + STABLE));
    }

    #[test]
    fn stable_runtime_earns_a_fresh_retry_budget() {
        let mut watch = Watch::default();
        let now = Instant::now();
        watch.publish(Phase::Running, now, None);
        watch.schedule(now);
        watch.publish(Phase::Running, now, None);
        watch.schedule(now + STABLE);
        assert_eq!(watch.attempts, 1);
    }

    #[test]
    fn a_new_listener_gets_the_current_status_and_only_it_receives_recovery() {
        let worker = Supervisor::default();
        let subscribe = || {
            let (tx, rx) = std::sync::mpsc::channel::<Value>();
            worker.subscribe(Channel::new(move |body| {
                tx.send(body.deserialize().unwrap()).unwrap();
                Ok(())
            }));
            rx
        };
        let first = subscribe();
        assert_eq!(first.try_recv().unwrap()["state"], "stopped");
        worker.reset(Phase::Running);
        assert_eq!(first.try_recv().unwrap()["state"], "running");
        let now = Instant::now();
        worker.lock().schedule(now);
        let expected = json!({"state":"recovering","attempt":1});
        assert_eq!(first.try_recv().unwrap(), expected);
        let second = subscribe();
        assert_eq!(second.try_recv().unwrap(), expected);
        let status = json!({"mode":"local","connected":false,"responsive":false});
        worker
            .lock()
            .publish(Phase::Running, now, Some(status.clone()));
        assert_eq!(
            second.try_recv().unwrap(),
            json!({"state":"running","attempt":1,"service":status})
        );
        assert!(first.try_recv().is_err());
    }

    #[test]
    fn deliberate_stop_cancels_recovery_and_exit_blocks_pending_spawns() {
        let services = Services::default();
        services.supervisor.reset(Phase::Running);
        services.supervisor.lock().schedule(Instant::now());
        assert!(services.background());
        services.stop();
        assert!(!services.background());
        assert!(!services.supervisor.lock().due(Instant::now() + STABLE));
        services.shutdown();
        assert!(services.worker.exiting());
        assert!(services.worker.spawn("fixture", None).is_err());
    }

    #[tokio::test]
    #[ignore = "Set SAGE_TEST_CLI to the compiled Rust sidecar"]
    async fn supervised_process_restarts_only_after_unexpected_exit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().to_path_buf();
        let services = Services::default();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
        services.supervisor.subscribe(Channel::new(move |body| {
            tx.send(body.deserialize().unwrap()).unwrap();
            Ok(())
        }));
        let check = async {
            let local = || super::super::start_worker(&services, Some(dir.clone()));
            assert_eq!(rx.recv().await.unwrap()["state"], "stopped");
            let first = local().await.unwrap();
            assert_eq!(first["mode"], "local");
            assert_eq!(first["managed"], true);
            assert_eq!(first["connected"], false);
            assert_eq!(rx.recv().await.unwrap()["state"], "running");
            let original = services.active.read().await.as_ref().unwrap().id;
            assert_eq!(local().await.unwrap()["endpoint"], first["endpoint"]);
            assert_eq!(services.active.read().await.as_ref().unwrap().id, original);
            // A helper can still answer requests after accepting bind, before
            // it exits. Neither checking nor reopening may use its old hub.
            assert!(services.mark_bound(uuid::Uuid::nil()).await.is_err());
            services.mark_bound(original).await.unwrap();
            assert_eq!(local().await.unwrap_err(), "service_starting");
            assert_eq!(
                super::super::check_service(&services, None)
                    .await
                    .unwrap_err(),
                "service_starting"
            );
            {
                let mut active = services.active.write().await;
                assert_eq!(
                    super::super::reconnect(&mut active).await.unwrap_err(),
                    "service_starting"
                );
            }
            services.worker.interrupt();
            let notice = rx.recv().await.unwrap();
            assert_eq!(notice, json!({"state":"recovering","attempt":1}));
            assert!(services.background());
            let event = rx.recv().await.unwrap();
            assert_eq!(event["state"], "running");
            assert_eq!(event["service"]["managed"], true);
            assert_ne!(services.active.read().await.as_ref().unwrap().id, original);
            assert_eq!(
                local().await.unwrap()["endpoint"],
                event["service"]["endpoint"]
            );
            services.disconnect().await;
            assert_eq!(rx.recv().await.unwrap()["state"], "stopped");
            assert!(!services.background());
            assert!(services.active.read().await.is_none());
            assert!(
                tokio::time::timeout(Duration::from_millis(2200), rx.recv())
                    .await
                    .is_err()
            );
            assert!(!services.worker.running());
        };
        tokio::select! {
            _=observe(&services,||Ok(dir.clone()), |_|{})=>panic!("monitor stopped"),
            result=tokio::time::timeout(Duration::from_secs(35),check)=>result.unwrap(),
        }
    }
}
