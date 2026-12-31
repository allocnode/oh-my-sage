//! Private local state and process ownership for drafts and recovery.

mod archive;
mod atomic;
mod drafts;
pub mod paths;
mod pending;

pub use drafts::FileState;

/// Private, atomically replaced documents owned by the native service.
/// Keep a stable sibling lock for each read-modify-write operation.
pub mod private_file {
    pub use super::atomic::{directory, load, lock, read_grant, replace};

    /// Remove a transient document while its lock is held.
    pub fn clear(path: &std::path::Path) -> mijia_service::Result<()> {
        super::atomic::remove_empty_journal(path)
    }
}
