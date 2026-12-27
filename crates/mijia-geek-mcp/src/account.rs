use mijia_gateway::session::{LoginProvider, OnConnect};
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
mod enrollment;
pub(crate) use enrollment::{binding, setup};

pub(crate) fn setup_cli(args: &[String]) -> std::process::ExitCode {
    use serde_json::{Value, json};
    use std::{io::BufRead, process::ExitCode};
    let reply = (|| {
        let [op] = args else { return None };
        let input = match op.as_str() {
            "begin" | "status" => json!({}),
            "wait" | "bind" | "cancel" => {
                let mut data = Zeroizing::new(Vec::new());
                std::io::stdin()
                    .lock()
                    .take(1025)
                    .read_until(b'\n', &mut data)
                    .ok()?;
                if data.len() > 1024 {
                    return None;
                }
                serde_json::from_slice::<Value>(&data).ok()?
            }
            _ => return None,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        Some(rt.block_on(setup(op, input)))
    })()
    .unwrap_or_else(|| json!({"status":"error","error":"invalid_request"}));
    println!("{reply}");
    if reply["status"] == "error" {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn pending(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pending");
    PathBuf::from(name)
}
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
        let pending = pending(&self.path);
        if pending.symlink_metadata().is_ok() {
            (pending, true)
        } else {
            (self.path.clone(), false)
        }
    }

    fn promote(&self, path: &Path, expected: &[u8]) -> Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or(Error::Storage("account directory"))?;
        // The web process replaces .pending atomically. Claim it before the
        // final comparison so a later enrollment cannot slip into the rename.
        let claim = tempfile::NamedTempFile::new_in(parent)
            .map_err(|_| Error::Storage("cannot reserve account grant"))?
            .into_temp_path();
        std::fs::rename(path, &claim).map_err(|_| Error::Storage("cannot claim account grant"))?;
        let result = read(&claim).and_then(|current| {
            if current.as_slice() != expected {
                return Err(Error::Conflict("grant changed during verification"));
            }
            std::fs::rename(&claim, &self.path)
                .map_err(|_| Error::Storage("cannot publish account grant"))
        });
        if let Err(error) = result {
            // Never overwrite a newer .pending on rollback.
            let _ = claim.persist_noclobber(path);
            return Err(error);
        }
        #[cfg(unix)]
        std::fs::File::open(parent)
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
        Box::pin(async move { Ok(self.prepare().await?.0) })
    }

    fn prepare(&self) -> Operation<'_, (LoginCode, Option<OnConnect<'_>>)> {
        Box::pin(async move {
            let (path, staged) = self.source();
            let source = path.clone();
            let data = tokio::task::spawn_blocking(move || read(&source))
                .await
                .map_err(|_| Error::Storage("account reader stopped"))??;
            enrollment::verify_pin(&data, &self.did, self.ip)?;
            let code = mijia_gateway::cloud::gateway_code(&data, &self.did, self.ip).await?;
            let accepted = OnConnect::pinned(&self.did, move || {
                if staged {
                    self.promote(&path, &data)?;
                }
                Ok(())
            });
            Ok((code, Some(accepted)))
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
        assert!(account.promote(&path, b"stale").is_err());
        assert_eq!(read(&path).unwrap().as_slice(), b"pending");
        assert_eq!(std::fs::read(&account.path).unwrap(), b"old");
        account.promote(&path, b"pending").unwrap();
        assert!(!account.source().1);
        assert_eq!(read(&account.path).unwrap().as_slice(), b"pending");
    }

    #[tokio::test]
    async fn failed_enrollment_neither_loses_the_candidate_nor_overwrites_the_active_grant() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let account = Automatic {
            path: dir.path().join("account"),
            did: "12345".into(),
            ip: Ipv4Addr::new(192, 168, 1, 89),
        };
        let mut candidate = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        candidate.write_all(b"{}").unwrap();
        let path = dir.path().join("account.pending");
        candidate.persist(&path).unwrap();
        std::fs::write(&account.path, b"old").unwrap();
        assert!(matches!(account.prepare().await, Err(Error::Invalid(_))));
        assert_eq!(read(&path).unwrap().as_slice(), b"{}");
        assert_eq!(std::fs::read(&account.path).unwrap(), b"old");
    }
}
