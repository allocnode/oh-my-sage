//! A graph-local timestamp is the only trigger. The local clock merely
//! limits polling and dispatch to a short daily window in UTC+8.
use super::{Camera, Connected, GraphId, Operations};
use mijia_service::{inventory::graph_list, query};

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::time::{Instant, sleep, sleep_until, timeout_at};

const DAY_MS: u64 = 86_400_000;
const WINDOW_MS: u64 = 15_000;
const PERIOD: Duration = Duration::from_secs(2);
const VARIABLE: &str = "cameraCalAt";

impl Operations {
    /// Only a deployment can start this worker. No MCP argument selects
    /// a schedule, graph, variable, or camera.
    pub async fn run_camera_schedule(self: Arc<Self>, graph_id: GraphId, hour: u8, minute: u8) {
        let Some(camera) = &self.camera else { return };
        if hour >= 24 || minute >= 60 {
            return;
        }
        let at = (((u64::from(hour) + 16) % 24) * 60 + u64::from(minute)) * 60_000;
        loop {
            let now = self.clock.millis();
            let elapsed = (now % DAY_MS + DAY_MS - at) % DAY_MS;
            if elapsed < WINDOW_MS {
                let start = now.saturating_sub(elapsed);
                let end = start.saturating_add(WINDOW_MS);
                // One owner per window in this process, even after a clock
                // rollback. The camera's durable cooldown also guards restarts.
                if self.camera_window.fetch_max(end, Ordering::AcqRel) < end {
                    let deadline = Instant::now() + Duration::from_millis(end - now);
                    let status = self
                        .watch_window(camera, &graph_id, start, end, deadline)
                        .await;
                    eprintln!("camera schedule: {status}");
                }
            }
            // Recheck wall time after suspend or clock corrections, without
            // sending any gateway requests outside the configured window.
            sleep(Duration::from_millis((DAY_MS - elapsed).min(60_000))).await;
        }
    }

    async fn watch_window(
        &self,
        camera: &Camera,
        graph_id: &GraphId,
        start: u64,
        end: u64,
        deadline: Instant,
    ) -> &'static str {
        while Instant::now() < deadline && (start..end).contains(&self.clock.millis()) {
            let next = deadline.min(Instant::now() + PERIOD);
            let read = self.camera_trigger(graph_id, start, end);
            if let Ok(Some(active)) = timeout_at(next, read).await
                && (start..end).contains(&self.clock.millis())
            {
                // Only reads may be repeated. Keep the original coordinator,
                // which checks the pinned lease again under the writer lock.
                let result = tokio::select! {
                    biased;
                    _ = sleep_until(deadline) => return "unknown",
                    reply = active.writer.calibrate_camera(camera,camera.did(),true) => reply,
                };
                return match result {
                    Ok(v) if v["status"] == "sent" => "sent",
                    Ok(v) if v["status"] == "cooldown" => "cooldown",
                    Ok(v) if v["status"] == "rejected" => "rejected",
                    Ok(_) => "unknown",
                    Err(_) => "failed",
                };
            }
            sleep_until(next).await;
        }
        "missed"
    }

    async fn camera_trigger(
        &self,
        graph_id: &GraphId,
        start: u64,
        end: u64,
    ) -> Option<Arc<Connected>> {
        let active = self.connected().ok()?;
        let lease = active.inventory.lease();
        let hub = &lease.hub;
        let trusted = hub.identity()?;
        if !hub.is_connected() {
            return None;
        }
        let stamp = query::request_timestamp(hub.as_ref(), graph_id, &VARIABLE.parse().ok()?)
            .await
            .ok()?;
        let now = self.clock.millis();
        if !(start..end).contains(&now) || !(start..=now).contains(&stamp) {
            return None;
        }
        // graph_list rejects duplicate graph IDs. Never use a cached enable flag.
        let graphs = graph_list(hub.as_ref()).await.ok()?;
        let current = self.connections.active()?;
        if !graphs
            .iter()
            .any(|g| g["id"] == graph_id.as_str() && g["enable"] == true)
            || current.generation != lease.generation
            || !Arc::ptr_eq(&current.hub, hub)
            || current.hub.identity() != Some(trusted)
        {
            return None;
        }
        Some(active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::ports::ReadMethod;
    use serde_json::{Value, json};

    use mijia_service::{
        Error,
        commit::camera::{CalibrationPort, MODEL, Status},
        ports::{
            Clock, Connections, Document, Hub, HubIdentity, HubReader, Lease, LoginCode, Models,
            Operation, Owner, RandomIds, State, Update, WriteMethod,
        },
    };
    use std::sync::atomic::AtomicU64;
    use tokio::sync::Mutex;
    use uuid::Uuid;

    // 04:10 in UTC+8 is 20:10 UTC on the preceding calendar date.
    const START: u64 = 2 * DAY_MS + (20 * 60 + 10) * 60_000;
    struct Fake {
        origin: Instant,
        wall: AtomicU64,
        case: &'static str,
        generation: AtomicU64,
        reads: AtomicU64,
        attempts: AtomicU64,
    }

    impl Clock for Fake {
        fn millis(&self) -> u64 {
            self.wall.load(Ordering::Relaxed) + self.origin.elapsed().as_millis() as u64
        }
    }

    impl HubReader for Fake {
        fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
            Box::pin(async move {
                assert!((START..START + WINDOW_MS).contains(&self.millis()));
                let prior = self.reads.fetch_add(1, Ordering::Relaxed);
                match method {
                    ReadMethod::GetVarValue => {
                        assert_eq!(params, json!({"scope":"Rdemo","id":"cameraCalAt"}));
                        let value = match self.case {
                            "stale" => START - DAY_MS,
                            "delayed" if prior == 0 => 0,
                            "future" => START + WINDOW_MS,
                            _ => START,
                        };
                        Ok(json!({"value":value}))
                    }
                    ReadMethod::GetGraphList => {
                        let enabled = json!({"id":"demo","enable":true});
                        Ok(match self.case {
                            "duplicate" => json!([enabled, enabled]),
                            "disabled" => json!([{"id":"demo","enable":false}]),
                            "replaced" => {
                                self.generation.fetch_add(1, Ordering::Relaxed);
                                json!([enabled])
                            }
                            "late" => {
                                self.wall.fetch_add(WINDOW_MS, Ordering::Relaxed);
                                json!([enabled])
                            }
                            _ => json!([enabled]),
                        })
                    }
                    ReadMethod::GetDevList => {
                        Ok(json!({"devList":{"101":{"model":MODEL,"online":true}}}))
                    }
                    _ => panic!("unexpected read"),
                }
            })
        }
    }

    impl Hub for Fake {
        fn identity(&self) -> Option<HubIdentity> {
            (self.case != "untrusted").then_some(HubIdentity([7; 32]))
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn close(&self) -> Operation<'_, ()> {
            panic!()
        }
        fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            panic!()
        }
    }

    struct Session(Arc<Fake>, Mutex<()>);
    impl Connections for Session {
        fn active(&self) -> Option<Lease> {
            Some(Lease {
                generation: self.0.generation.load(Ordering::Relaxed),
                hub: self.0.clone(),
            })
        }
        fn writer(&self) -> &Mutex<()> {
            &self.1
        }
        fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
            panic!()
        }
        fn disconnect(&self) -> Operation<'_, ()> {
            panic!()
        }
    }
    impl Models for Fake {
        fn definition(&self, _: String) -> Operation<'_, Arc<Value>> {
            panic!()
        }
    }
    impl State for Fake {
        fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
            panic!()
        }
        fn read(&self, _: Document) -> Operation<'_, Value> {
            panic!()
        }
        fn update(&self, _: Document, _: Update) -> Operation<'_, Value> {
            panic!()
        }
        fn claim(&self, _: Uuid) -> Operation<'_, Box<dyn Owner>> {
            panic!()
        }
    }

    struct Port(Arc<Fake>);
    impl CalibrationPort for Port {
        fn request<'a>(&'a self, did: &'a str, execute: bool) -> Operation<'a, Status> {
            assert!(execute);
            assert_eq!(did, "101");
            self.0.attempts.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                match self.0.case {
                    "error" => Err(Error::Unavailable("fixture")),
                    "lost" => Ok(Status::Unknown),
                    "pending" => std::future::pending().await,
                    "cooldown" => Ok(Status::Cooldown),
                    _ => Ok(Status::Sent),
                }
            })
        }
    }

    fn fixture(case: &'static str, wall: u64) -> (Arc<Operations>, Arc<Fake>) {
        let peer = Arc::new(Fake {
            origin: Instant::now(),
            wall: AtomicU64::new(wall),
            case,
            generation: AtomicU64::new(1),
            reads: AtomicU64::default(),
            attempts: AtomicU64::default(),
        });
        let ops = Operations::new(
            Arc::new(Session(peer.clone(), Mutex::new(()))),
            peer.clone(),
            peer.clone(),
            peer.clone(),
            Arc::new(RandomIds),
            None,
        )
        .with_camera(Some(
            Camera::new("101".into(), Box::new(Port(peer.clone()))).unwrap(),
        ));
        (Arc::new(ops), peer)
    }

    #[tokio::test(start_paused = true)]
    async fn duplicate_workers_are_silent_outside_the_window_and_poll_until_a_fresh_marker() {
        let (ops, peer) = fixture("delayed", START - 2_000);
        let spawn = || {
            tokio::spawn(
                ops.clone()
                    .run_camera_schedule("demo".parse().unwrap(), 4, 10),
            )
        };
        let tasks = [spawn(), spawn()];
        tokio::task::yield_now().await;
        assert_eq!(peer.reads.load(Ordering::Relaxed), 0);
        for (seconds, reads, attempts) in [(2, 1, 0), (2, 4, 1), (60, 4, 1)] {
            tokio::time::advance(Duration::from_secs(seconds)).await;
            tokio::task::yield_now().await;
            assert_eq!(peer.reads.load(Ordering::Relaxed), reads);
            assert_eq!(peer.attempts.load(Ordering::Relaxed), attempts);
        }
        for task in tasks {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stale_disabled_untrusted_replaced_and_late_signals_never_dispatch() {
        for case in [
            "stale",
            "future",
            "disabled",
            "duplicate",
            "untrusted",
            "replaced",
            "late",
        ] {
            let (ops, peer) = fixture(case, START);
            let result = ops
                .watch_window(
                    ops.camera.as_ref().unwrap(),
                    &"demo".parse().unwrap(),
                    START,
                    START + WINDOW_MS,
                    Instant::now() + Duration::from_secs(15),
                )
                .await;
            assert_eq!(result, "missed", "{case}");
            assert_eq!(peer.attempts.load(Ordering::Relaxed), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn restart_in_the_window_cannot_replay_an_attempt_or_wait_past_the_deadline() {
        for (case, expected) in [
            ("sent", "sent"),
            ("error", "failed"),
            ("lost", "unknown"),
            ("pending", "unknown"),
            ("cooldown", "cooldown"),
        ] {
            let (ops, peer) = fixture(case, START + WINDOW_MS - 1_000);
            let result = ops
                .watch_window(
                    ops.camera.as_ref().unwrap(),
                    &"demo".parse().unwrap(),
                    START,
                    START + WINDOW_MS,
                    Instant::now() + Duration::from_secs(1),
                )
                .await;
            assert_eq!(result, expected, "{case}");
            assert_eq!(peer.attempts.load(Ordering::Relaxed), 1);
            assert!(peer.origin.elapsed() < PERIOD);
        }
    }
}
