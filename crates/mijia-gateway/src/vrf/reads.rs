//! Share an exact in-flight observation. Never reuse a completed sample
//! across calls. A cancelled or failed leader wakes waiters without retrying.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

type Receiver = watch::Receiver<Option<Value>>;
#[derive(Default)]
pub(super) struct Reads(Mutex<HashMap<Option<String>, Receiver>>);
pub(super) struct Owner<'a> {
    registry: &'a Reads,
    key: Option<String>,
    sender: watch::Sender<Option<Value>>,
}
pub(super) enum Flight<'a> {
    Leader(Owner<'a>),
    Follower(Receiver),
}

impl Reads {
    pub(super) fn enter(&self, id: Option<&str>) -> Flight<'_> {
        let key = id.map(str::to_owned);
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = map.get(&key) {
            return Flight::Follower(rx.clone());
        }
        let (sender, rx) = watch::channel(None);
        map.insert(key.clone(), rx);
        Flight::Leader(Owner {
            registry: self,
            key,
            sender,
        })
    }
    pub(super) fn invalidate(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear()
    }
}
impl Owner<'_> {
    pub(super) fn publish(self, value: &Value) {
        // Detach before publishing so a new reader never receives a cached reply.
        self.remove();
        if self.sender.receiver_count() > 0 {
            let _ = self.sender.send(Some(value.clone()));
        }
    }
    fn remove(&self) {
        let mut map = self.registry.0.lock().unwrap_or_else(|e| e.into_inner());
        if map
            .get(&self.key)
            .is_some_and(|rx| rx.same_channel(&self.sender.subscribe()))
        {
            map.remove(&self.key);
        }
    }
}
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.remove()
    }
}

#[derive(Default)]
pub(super) struct ReadStats {
    batches: AtomicU64,
    coalesced: AtomicU64,
    retried: AtomicU64,
    recovered: AtomicU64,
    incomplete: AtomicU64,
    last_ms: AtomicU64,
}
impl ReadStats {
    pub(super) fn join(&self) {
        self.coalesced.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn retry(&self) {
        self.retried.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn recovered(&self) {
        self.recovered.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn finished(&self, result: &Value, t: Duration) {
        self.batches.fetch_add(1, Ordering::Relaxed);
        self.last_ms.store(t.as_millis() as u64, Ordering::Relaxed);
        if result["devices"]
            .as_array()
            .is_none_or(|rows| rows.iter().any(|r| r.get("error").is_some()))
        {
            self.incomplete.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub(super) fn snapshot(&self) -> Value {
        let get = |v: &AtomicU64| v.load(Ordering::Relaxed);
        json!({"readBatches":get(&self.batches),"coalescedReads":get(&self.coalesced),
               "retries":get(&self.retried),"recovered":get(&self.recovered),
               "incompleteBatches":get(&self.incomplete),"lastReadMs":get(&self.last_ms)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn separate_scopes_cancelled_reads_and_writes_cannot_reuse_a_reply() {
        let registry = Reads::default();
        let Flight::Leader(owner) = registry.enter(None) else {
            panic!()
        };
        let Flight::Follower(mut first) = registry.enter(None) else {
            panic!()
        };
        let Flight::Leader(cancel) = registry.enter(Some("a")) else {
            panic!()
        };
        let Flight::Follower(mut dropped) = registry.enter(Some("a")) else {
            panic!()
        };
        drop(cancel);
        assert!(dropped.changed().await.is_err());
        registry.invalidate();
        let Flight::Leader(new) = registry.enter(None) else {
            panic!()
        };
        owner.publish(&json!(1));
        first.changed().await.unwrap();
        assert_eq!(*first.borrow(), Some(json!(1)));
        let Flight::Follower(mut second) = registry.enter(None) else {
            panic!()
        };
        new.publish(&json!(2));
        second.changed().await.unwrap();
        assert_eq!(*second.borrow(), Some(json!(2)));
        assert!(matches!(registry.enter(None), Flight::Leader(_)));
    }
}
