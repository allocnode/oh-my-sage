use super::{FileState, Reservation, blocking};
use crate::atomic;
use mijia_service::{
    Error, Result,
    ports::{Clock, WallClock},
};
use serde_json::json;
use std::{io::ErrorKind, path::Path};

const RECORD: &str = "camera-calibration.json";
const COOLDOWN_MS: u64 = 5 * 60 * 1000;
impl FileState {
    /// Avoid opening a camera connection during cooldown. The reservation after
    /// connecting still performs its own check under the process-wide lock.
    pub async fn calibration_ready(&self) -> Result<bool> {
        let path = self.root.join(RECORD);
        blocking(move || ready(&path, WallClock.millis())).await
    }

    /// Reserve before sending. Even an uncertain dispatch keeps the cooldown.
    pub async fn reserve_calibration(&self) -> Result<bool> {
        let root = self.root.clone();
        blocking(move || reserve(&root, || WallClock.millis())).await
    }
}

fn reserve(root: &Path, now: impl FnOnce() -> u64) -> Result<bool> {
    atomic::directory(root)?;
    let file = atomic::lock(&root.join(format!("{RECORD}.lock")), false).map_err(|e| match e {
        Error::Busy(_) => Error::Busy("camera calibration"),
        other => other,
    })?;
    let _guard = Reservation { file, draft: None };
    let path = root.join(RECORD);
    let now = now();
    if !ready(&path, now)? {
        return Ok(false);
    }
    atomic::replace(&path, &json!({"reservedAtMs": now}))?;
    Ok(true)
}

fn ready(path: &Path, now: u64) -> Result<bool> {
    // atomic::load treats a missing document as {}. An existing {} is corrupt.
    let last = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(_) => return Err(Error::Storage("cannot inspect calibration record")),
        Ok(_) => {
            let record = atomic::load(path)?;
            let last = record["reservedAtMs"]
                .as_u64()
                .filter(|&t| t > 0 && record == json!({"reservedAtMs": t}))
                .ok_or(Error::Storage("invalid calibration record"))?;
            Some(last)
        }
    };
    Ok(now > 0 && last.is_none_or(|t| now.saturating_sub(t) >= COOLDOWN_MS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn independent_stores_share_one_reservation_and_respect_the_lock() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let state = FileState::new(root.clone());
        assert!(state.calibration_ready().await.unwrap());
        assert!(!root.exists());
        assert!(state.reserve_calibration().await.unwrap());
        assert!(!state.calibration_ready().await.unwrap());
        let other = FileState::new(root.clone());
        assert!(!other.reserve_calibration().await.unwrap());
        let _guard = atomic::lock(&root.join(format!("{RECORD}.lock")), false).unwrap();
        assert!(matches!(
            other.reserve_calibration().await,
            Err(Error::Busy(_))
        ));
    }

    #[test]
    fn rollback_and_early_calls_leave_the_original_deadline_intact() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let start = 1_000_000;
        assert!(reserve(&root, || start).unwrap());
        for now in [0, start - 1, start, start + 299_999] {
            assert!(!reserve(&root, || now).unwrap());
        }
        assert_eq!(
            atomic::load(&root.join(RECORD)).unwrap(),
            json!({"reservedAtMs": start})
        );
        assert!(reserve(&root, || start + 300_000).unwrap());
        assert!(!reserve(&root, || start + 300_001).unwrap());
    }

    #[test]
    fn invalid_records_are_never_replaced_or_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let path = root.join(RECORD);
        assert!(reserve(&root, || 1).unwrap());
        for invalid in [
            "{",
            "{}",
            r#"{"reservedAtMs":0}"#,
            r#"{"reservedAtMs":"1"}"#,
            r#"{"reservedAtMs":1,"reservedAtMs":2}"#,
            r#"{"reservedAtMs":1,"other":true}"#,
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(matches!(
                reserve(&root, || 1_000_000),
                Err(Error::Storage(_))
            ));
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }
}
