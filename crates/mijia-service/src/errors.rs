use mijia_rules::InvalidId;

pub type Result<T> = std::result::Result<T, Error>;

/// Errors contain only safe labels and identifiers. Neither raw hub payloads
/// nor transport errors (which can carry connection details) cross this API.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Identifier(#[from] InvalidId),
    #[error(transparent)]
    Graph(#[from] mijia_rules::model::ModelError),
    #[error(transparent)]
    Revision(#[from] mijia_rules::revision::RevisionError),
    #[error(transparent)]
    Syntax(#[from] mijia_rules::text::Diagnostic),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("invalid input: {0}")]
    Invalid(&'static str),
    #[error("unavailable: {0}")]
    Unavailable(&'static str),
    #[error("not connected")]
    Disconnected,
    #[error("write was not sent: {0}")]
    NotSent(&'static str),
    #[error("gateway connection changed")]
    Replaced,
    #[error("gateway rejected the login; obtain a new code")]
    LoginRejected,
    #[error("gateway rejected {0}")]
    Rejected(&'static str),
    #[error("deadline exceeded: {0}")]
    Timeout(&'static str),
    #[error("invalid gateway response: {0}")]
    Protocol(&'static str),
    #[error("conflict: {0}")]
    Conflict(&'static str),
    #[error("busy: {0}")]
    Busy(&'static str),
    #[error("write not started; review the earlier pending operation: {0}")]
    Blocked(String),
    #[error("partial success for {0}; inspect remaining state")]
    Partial(String),
    #[error("unknown write outcome for {0}; verify the original hub; do not resubmit or clean up")]
    Unknown(String),
    #[error(
        "previous write confirmed: {0}; current request not applied; refresh the affected resources"
    )]
    Reconciled(String),
    #[error("state unavailable: {0}")]
    Storage(&'static str),
}
