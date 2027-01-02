use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use mijia_rules::GraphId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{Error, Result};

pub type Operation<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// The only methods available to the diagnostic reader. Keep writes separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadMethod {
    GetApiList,
    GetBackupConfig,
    GetBackupList,
    GetBackupProgress,
    GetDevList,
    GetGraph,
    GetGraphList,
    GetLog,
    GetVarConfig,
    GetVarList,
    GetVarScopeList,
    GetVarValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WriteMethod {
    SaveGraph,
    ChangeGraphConfig,
    DeleteGraph,
    CreateVariable,
    SetVariable,
    DeleteVariable,
}

/// Editor facilities that have no equivalent in the rule editing tools.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorMethod {
    SetVarConfig,
    SetBackupConfig,
    CreateBackup,
    DeleteBackup,
    DownloadBackup,
    GenerateBackup,
    LoadBackup,
}

impl EditorMethod {
    pub fn name(self) -> &'static str {
        match self {
            Self::SetVarConfig => "setVarConfig",
            Self::SetBackupConfig => "setBackupConfig",
            Self::CreateBackup => "createBackup",
            Self::DeleteBackup => "deleteBackup",
            Self::DownloadBackup => "downloadBackup",
            Self::GenerateBackup => "generateBackup",
            Self::LoadBackup => "loadBackup",
        }
    }
}

pub trait HubReader: Send + Sync {
    fn read(&self, method: ReadMethod, params: Value, timeout: Duration) -> Operation<'_, Value>;
}

pub trait Hub: HubReader {
    /// Only a verified, stable hub identifier may own persistent operations.
    /// A URL, IP, or a client session ID is insufficient for recovery.
    fn identity(&self) -> Option<HubIdentity> {
        None
    }
    fn is_connected(&self) -> bool;
    fn close(&self) -> Operation<'_, ()>;
    fn editor(
        &self,
        _method: EditorMethod,
        _params: Value,
        _timeout: Duration,
    ) -> Operation<'_, Value> {
        Box::pin(async { Err(Error::NotSent("editor operation unavailable")) })
    }
    /// Only NotSent, Busy and Invalid guarantee that no bytes were dispatched.
    /// Rejected is a definite peer refusal. A generic disconnect or timeout
    /// may follow a successful write and must never allow blind resubmission.
    fn write(&self, method: WriteMethod, params: Value, timeout: Duration) -> Operation<'_, Value>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HubIdentity(pub [u8; 32]);

pub trait Models: Send + Sync {
    fn cached(&self, _urn: String) -> Operation<'_, Arc<Value>> {
        Box::pin(async { Err(Error::Unavailable("model not cached")) })
    }
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>>;
}

/// One use only. Deliberately lacks Clone, Debug and serialization.
pub struct LoginCode(Zeroizing<String>);

impl LoginCode {
    pub fn parse(input: String) -> Result<Self> {
        let input = Zeroizing::new(input);
        if input.len() != 6 || !input.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::Invalid("passcode"));
        }
        Ok(Self(input))
    }

    pub fn into_bytes(self) -> Zeroizing<[u8; 6]> {
        let mut bytes = Zeroizing::new([0; 6]);
        bytes.copy_from_slice(self.0.as_bytes());
        bytes
    }
}

pub trait Connector: Send + Sync {
    fn connect(&self, address: String, code: LoginCode) -> Operation<'_, Arc<dyn Hub>>;
}

#[derive(Clone)]
pub struct Lease {
    pub generation: u64,
    pub hub: Arc<dyn Hub>,
}

impl Lease {
    /// Keep desktop status and automatic recovery on the same read-only probe.
    /// Some firmware refuses scope queries but still serves the device list.
    pub async fn probe(&self) -> Result<()> {
        let timeout = Duration::from_secs(5);
        tokio::time::timeout(timeout, async {
            let read = |method| self.hub.read(method, serde_json::json!({}), timeout);
            match read(ReadMethod::GetVarScopeList).await {
                Err(Error::Rejected(_)) => read(ReadMethod::GetDevList).await.map(|_| ()),
                result => result.map(|_| ()),
            }
        })
        .await
        .unwrap_or(Err(Error::Timeout("gateway probe")))
    }
}

/// Only typed, non-identifying fields cross the sidecar boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginDiagnostic {
    pub stage: LoginStage,
    pub code: LoginFailure,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoginStage {
    Grant,
    Connect,
    Persist,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginFailure {
    Offline,
    Timeout,
    CodeRejected,
    GatewayRejected,
    InvalidResponse,
    AuthorizationUnavailable,
    AccountFileUnavailable,
    IdentityMismatch,
    InvalidConfiguration,
    Busy,
    Failed,
}

impl LoginDiagnostic {
    pub fn failure(stage: LoginStage, err: &Error, elapsed: Duration) -> Self {
        use LoginFailure::*;
        let code = match err {
            Error::Disconnected => Offline,
            Error::Timeout(_) => Timeout,
            Error::LoginRejected => CodeRejected,
            Error::Rejected(_) => GatewayRejected,
            Error::Protocol(_) => InvalidResponse,
            Error::Unavailable(_) if stage == LoginStage::Connect => IdentityMismatch,
            Error::Unavailable(_) => AuthorizationUnavailable,
            Error::Storage(_) => AccountFileUnavailable,
            Error::Conflict(_) => IdentityMismatch,
            Error::Invalid(_) => InvalidConfiguration,
            Error::Busy(_) => Busy,
            _ => Failed,
        };
        Self {
            stage,
            code,
            elapsed_ms: elapsed.as_millis().min(u64::MAX as u128) as u64,
        }
    }
}

pub trait Connections: Send + Sync {
    fn automatic_login(&self) -> Option<&'static str> {
        None
    }
    fn login_diagnostic(&self) -> Option<LoginDiagnostic> {
        None
    }
    /// Only set while a failed automatic connection is waiting to retry.
    fn retry_after_seconds(&self) -> Option<u64> {
        None
    }
    /// Serializes mutations with connection transitions, never ordinary reads.
    fn writer(&self) -> &tokio::sync::Mutex<()>;
    fn active(&self) -> Option<Lease>;
    fn login(&self, address: String, code: LoginCode, replace: bool) -> Operation<'_, ()>;
    fn disconnect(&self) -> Operation<'_, ()>;
}

pub trait Clock: Send + Sync {
    fn millis(&self) -> u64;
}

pub trait IdSource: Send + Sync {
    fn draft_id(&self) -> Uuid;
    fn graph_id(&self) -> GraphId;
}

pub struct RandomIds;

impl IdSource for RandomIds {
    fn draft_id(&self) -> Uuid {
        Uuid::new_v4()
    }
    fn graph_id(&self) -> GraphId {
        let value = 1_000_000_000_000_u128 + Uuid::new_v4().as_u128() % 9_000_000_000_000_u128;
        value.to_string().parse().expect("numeric ID")
    }
}

pub struct WallClock;

impl Clock for WallClock {
    fn millis(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}

/// Stores accept a closed set of record types. No user-controlled path or
/// arbitrary JSON-RPC method can be passed through an application operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Document {
    Drafts,
    Pending,
    Preferences,
    LocalRoster,
    Automation,
}

pub type Update = Box<dyn FnOnce(&mut Value) -> Result<Value> + Send>;

/// Dropping the guard releases an exclusive cross-process reservation.
pub trait Owner: Send + Sync {}

pub trait State: Send + Sync {
    /// Optional gateway-scoped store, separate from drafts and pending writes.
    fn archive(&self) -> Option<Arc<dyn crate::samples::Archive>> {
        None
    }

    /// Exclusive across processes sharing the store, including read-back and
    /// receipt transitions. Document locks alone only protect individual edits.
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>>;
    fn read(&self, document: Document) -> Operation<'_, Value>;
    fn update(&self, document: Document, edit: Update) -> Operation<'_, Value>;
    fn claim(&self, draft: Uuid) -> Operation<'_, Box<dyn Owner>>;
}
