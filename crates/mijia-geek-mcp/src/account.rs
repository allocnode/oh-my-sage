use mijia_gateway::session::LoginProvider;
use mijia_service::{
    Error, Result,
    ports::{LoginCode, Operation},
};
use std::{
    io::Read,
    net::Ipv4Addr,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;
pub(crate) fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let fail = || Error::Storage("private Xiaomi credentials unavailable");
    let meta = path.symlink_metadata().map_err(|_| fail())?;
    if !meta.is_file() || meta.len() > 8192 {
        return Err(fail());
    }
    let f = std::fs::File::open(path).map_err(|_| fail())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let file = f.metadata().map_err(|_| fail())?;
        if file.mode() & 0o077 != 0 || file.dev() != meta.dev() || file.ino() != meta.ino() {
            return Err(fail());
        }
    }
    let mut data = Zeroizing::new(Vec::with_capacity(8193));
    f.take(8193).read_to_end(&mut data).map_err(|_| fail())?;
    if data.is_empty() || data.len() > 8192 {
        return Err(fail());
    }
    Ok(data)
}

pub struct Automatic {
    path: PathBuf,
    did: String,
    ip: Ipv4Addr,
}

pub fn configured(
    env: impl Fn(&str) -> Option<String>,
    address: Option<&str>,
    live: bool,
) -> std::result::Result<Option<Automatic>, &'static str> {
    if env("MIJIA_AUTO_LOGIN").as_deref() != Some("1") {
        return Ok(None);
    }
    let invalid = mijia_service::language::msg(
        "MIJIA_AUTO_LOGIN 需要启用真实中枢、指定设备 ID 和局域网 IPv4 地址，并把 MIJIA_ACCOUNT_FILE 设为绝对路径",
        "MIJIA_AUTO_LOGIN requires a live, pinned private IPv4 hub and absolute MIJIA_ACCOUNT_FILE",
    );
    let path = env("MIJIA_ACCOUNT_FILE")
        .filter(|s| Path::new(s).is_absolute() && !s.chars().any(char::is_control))
        .ok_or(invalid)?;
    let did = env("MIJIA_TRUSTED_HUB_DID").ok_or(invalid)?;
    if !live || !(5..=18).contains(&did.len()) || !did.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid);
    }
    let (_, url) =
        mijia_service::gateway_url::parse(address.ok_or(invalid)?).map_err(|_| invalid)?;
    let ip = url
        .host_str()
        .and_then(|v| v.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or(invalid)?;
    Ok(Some(Automatic {
        path: PathBuf::from(path),
        did,
        ip,
    }))
}

// The web process only creates a candidate. Never replace a working grant
// until the new grant has been checked for the exact configured gateway.
impl Automatic {
    fn source(&self) -> (PathBuf, bool) {
        let candidate = self.path.as_os_str().to_owned();
        let mut pending = candidate;
        pending.push(".pending");
        let pending = PathBuf::from(pending);
        if pending.symlink_metadata().is_ok() {
            (pending, true)
        } else {
            (self.path.clone(), false)
        }
    }

    fn discard_rejected(&self, path: &Path, expected: &[u8]) {
        // A newer enrollment may have arrived during the network request.
        if read(path).is_ok_and(|value| value.as_slice() == expected) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn promote(&self, path: &Path, expected: &[u8]) -> Result<()> {
        if read(path)?.as_slice() != expected {
            return Err(Error::Conflict("grant changed during verification"));
        }
        std::fs::rename(path, &self.path)
            .map_err(|_| Error::Storage("cannot publish account grant"))?;
        #[cfg(unix)]
        std::fs::File::open(
            self.path
                .parent()
                .ok_or(Error::Storage("account directory"))?,
        )
        .and_then(|dir| dir.sync_all())
        .map_err(|_| Error::Storage("cannot persist account grant"))?;
        Ok(())
    }
}

impl LoginProvider for Automatic {
    fn revision(&self) -> Option<std::time::SystemTime> {
        self.source().0.symlink_metadata().ok()?.modified().ok()
    }
    fn replaceable(&self) -> bool {
        true
    }

    fn fresh(&self) -> Operation<'_, LoginCode> {
        Box::pin(async move {
            let (path, staged) = self.source();
            let source = path.clone();
            let data = tokio::task::spawn_blocking(move || read(&source))
                .await
                .map_err(|_| Error::Storage("account reader stopped"))??;
            let result = mijia_gateway::cloud::gateway_code(&data, &self.did, self.ip).await;
            if staged
                && matches!(
                    result,
                    Err(Error::Conflict(_) | Error::Unavailable(_) | Error::Invalid(_))
                )
            {
                self.discard_rejected(&path, &data);
            }
            let code = result?;
            if staged {
                self.promote(&path, &data)?;
            }
            Ok(code)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_login_requires_independent_opt_in_and_matching_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("account.json");
        let env = |key: &str| match key {
            "MIJIA_ACCOUNT_FILE" => Some(file.to_string_lossy().into_owned()),
            "MIJIA_TRUSTED_HUB_DID" => Some("12345".into()),
            "MIJIA_AUTO_LOGIN" => Some("1".into()),
            _ => None,
        };
        let addr = Some("http://192.168.1.89");
        assert!(configured(env, addr, true).unwrap().is_some());
        assert!(configured(env, addr, false).is_err());
        assert!(configured(env, None, true).is_err());
        for url in [
            "http://example.org",
            "http://127.0.0.1",
            "http://8.8.8.8",
            "http://192.168.1.8#bad",
        ] {
            assert!(configured(env, Some(url), true).is_err());
        }
        for skip in ["MIJIA_ACCOUNT_FILE", "MIJIA_TRUSTED_HUB_DID"] {
            assert!(configured(|k| env(k).filter(|_| k != skip), addr, true).is_err());
        }
        assert!(
            configured(|k| env(k).filter(|_| k != "MIJIA_AUTO_LOGIN"), addr, true)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn enrollment_never_overwrites_a_saved_grant_with_a_different_candidate() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let account = Automatic {
            path: dir.path().join("account"),
            did: "12345".into(),
            ip: Ipv4Addr::LOCALHOST,
        };
        assert!(account.revision().is_none());
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        file.write_all(b"pending").unwrap();
        let path = dir.path().join("account.pending");
        file.persist(&path).unwrap();
        std::fs::write(&account.path, b"old").unwrap();
        assert!(account.source().1);
        account.discard_rejected(&path, b"older");
        assert!(account.promote(&path, b"stale").is_err());
        assert_eq!(std::fs::read(&account.path).unwrap(), b"old");
        account.promote(&path, b"pending").unwrap();
        assert!(!account.source().1);
        assert_eq!(read(&account.path).unwrap().as_slice(), b"pending");
        let mut rejected = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        rejected.write_all(b"rejected").unwrap();
        rejected.persist(&path).unwrap();
        account.discard_rejected(&path, b"rejected");
        assert!(!account.source().1);
        assert_eq!(read(&account.path).unwrap().as_slice(), b"pending");
    }
}
