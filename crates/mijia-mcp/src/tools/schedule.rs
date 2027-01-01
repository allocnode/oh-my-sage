//! A graph-local timestamp is the only trigger. The local clock merely
//! limits polling and dispatch to a short daily window in UTC+8.
use super::{Camera, Connected, GraphId, Operations};
use mijia_service::{inventory::graph_list, query};

use std::{sync::Arc, time::Duration};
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
        let mut last_end = 0;
        loop {
            let now = self.clock.millis();
            let elapsed = (now % DAY_MS + DAY_MS - at) % DAY_MS;
            if elapsed < WINDOW_MS {
                let start = now.saturating_sub(elapsed);
                let end = start.saturating_add(WINDOW_MS);
                // One owner per window in this process, even after a clock
                // rollback. The camera's durable cooldown also guards restarts.
                if last_end < end {
                    last_end = end;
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
