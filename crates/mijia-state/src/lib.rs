//! Private local state and process ownership for drafts and recovery.

mod atomic;
mod drafts;
pub mod paths;
mod pending;

pub use drafts::FileState;
