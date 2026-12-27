//! Optional desktop password for an existing, persistent pairing identity.
use super::write_new;
use argon2::{
    ARGON2ID_IDENT, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{Error, SaltString},
};
use http::StatusCode;
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::ErrorKind,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const LIMITED: StatusCode = StatusCode::TOO_MANY_REQUESTS;
const WINDOW: Duration = Duration::from_secs(60);
const FAILURES: usize = 5;

pub(super) struct Access {
    path: PathBuf,
    configured: AtomicBool,
    failures: Arc<Mutex<VecDeque<Instant>>>,
}

impl Access {
    pub(super) fn new(path: PathBuf) -> Self {
        // A damaged or unreadable file must never enable first-time setup again.
        let absent = matches!(path.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound);
        Self {
            path,
            configured: AtomicBool::new(!absent),
            failures: Arc::default(),
        }
    }

    pub(super) fn is_set(&self) -> bool {
        self.configured.load(Ordering::Acquire)
    }

    pub(super) async fn check(
        self: Arc<Self>,
        mut input: Value,
        setting: bool,
    ) -> Result<(), StatusCode> {
        let invalid = if setting {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::UNAUTHORIZED
        };
        let Some(Value::String(value)) = input.get_mut("password").map(Value::take) else {
            return Err(invalid);
        };
        let value = Zeroizing::new(value);
        if !setting && !self.is_set() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        // One worker per identity. Keep the guard inside the blocking task even
        // if the remote client disconnects before the hash finishes.
        let mut failures = self
            .failures
            .clone()
            .try_lock_owned()
            .map_err(|_| LIMITED)?;
        failures.retain(|at| at.elapsed() < WINDOW);
        if failures.len() >= FAILURES {
            return Err(LIMITED);
        }
        if !(8..=128).contains(&value.chars().count()) || value.trim() != value.as_str() {
            if !setting {
                failures.push_back(Instant::now());
            }
            return Err(invalid);
        }
        tokio::task::spawn_blocking(move || {
            let result = self.verify_or_create(value.as_bytes(), setting);
            if matches!(result, Err(StatusCode::UNAUTHORIZED | StatusCode::CONFLICT)) {
                failures.push_back(Instant::now());
            }
            result
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    }

    fn verify_or_create(&self, value: &[u8], setting: bool) -> Result<(), StatusCode> {
        let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|_| UNAVAILABLE)?;
        if setting && !self.is_set() {
            let salt =
                SaltString::encode_b64(Uuid::new_v4().as_bytes()).map_err(|_| UNAVAILABLE)?;
            let encoded = Argon2::from(params)
                .hash_password(value, &salt)
                .map_err(|_| UNAVAILABLE)?
                .to_string();
            // create_new, never truncate or replace another enrollment's file.
            write_new(&self.path, &encoded).map_err(|_| UNAVAILABLE)?;
            self.configured.store(true, Ordering::Release);
            return Ok(());
        }
        let metadata = self.path.symlink_metadata().map_err(|_| UNAVAILABLE)?;
        if !metadata.is_file() || metadata.len() > 256 {
            return Err(UNAVAILABLE);
        }
        let encoded = fs::read_to_string(&self.path).map_err(|_| UNAVAILABLE)?;
        let hash = PasswordHash::new(&encoded).map_err(|_| UNAVAILABLE)?;
        // PasswordVerifier uses the embedded work factors. Only admit the
        // bounded profile written above, even if the stored PHC is corrupted.
        if hash.algorithm != ARGON2ID_IDENT
            || hash.version != Some(19)
            || Params::try_from(&hash).map_err(|_| UNAVAILABLE)? != params
        {
            return Err(UNAVAILABLE);
        }
        match Argon2::default().verify_password(value, &hash) {
            Ok(()) => Ok(()),
            Err(Error::Password) if setting => Err(StatusCode::CONFLICT),
            Err(Error::Password) => Err(StatusCode::UNAUTHORIZED),
            Err(_) => Err(UNAVAILABLE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn password_checks_do_not_queue_and_throttle_recovers() {
        let path = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let access = Arc::new(Access::new(path));
        access.configured.store(true, Ordering::Release);
        let input = json!({"password":"short"});
        let attempt = || access.clone().check(input.clone(), false);
        let occupied = access.failures.lock().await;
        assert_eq!(attempt().await, Err(LIMITED));
        drop(occupied);
        for _ in 0..FAILURES {
            assert_eq!(attempt().await, Err(StatusCode::UNAUTHORIZED));
        }
        assert_eq!(attempt().await, Err(LIMITED));
        access.failures.lock().await[0] = Instant::now() - WINDOW;
        assert_eq!(attempt().await, Err(StatusCode::UNAUTHORIZED));
    }
}
