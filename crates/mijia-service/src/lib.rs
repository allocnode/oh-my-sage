//! Application operations with injected hub, state and time interfaces.

pub use mijia_rules::{language, localized_format, simulation};
pub mod commit;
pub mod control;
pub mod directory;
pub mod health;
pub mod preferences;
pub mod samples;
pub mod selection;
pub mod telemetry;
pub mod trace;

pub mod drafts;
mod errors;
pub mod gateway_url;
pub mod inventory;
pub mod plan;
pub mod ports;
pub mod query;
pub mod read_evidence;
pub use errors::{Error, Result};

/// Leave the async workers free for unrelated reads and RPC deadlines. The
/// permit lives in the worker even if the waiting client goes away.
async fn compute<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let slot = CAPACITY
        .acquire()
        .await
        .map_err(|_| Error::Busy("rule planner"))?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    })
    .await
    .map_err(|_| Error::Unavailable("rule planner stopped"))?
}
