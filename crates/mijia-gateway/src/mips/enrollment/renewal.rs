//! Optional certificate renewal. No timer, implicit retries or control grants.
use super::paired::LocalReader;
use super::{
    BAD_CERT, BAD_PATH, CA_HASH, Enrollment, RENEW_MARGIN, chain, lock_anchor, publish,
    read_private,
};
use mijia_service::{Error, Result};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use x509_parser::pem::Pem;
use zeroize::Zeroizing;

const WORKER: Error = Error::Unavailable("MIPS renewal worker");
const CONFIG: Error = Error::Invalid("MIPS issuer pairing");

/// Local state only. Provider errors are normalized by the monitor and never
/// copied into a tool response or log.
pub struct Check {
    pub provider: &'static str,
    pub candidate: Option<&'static str>,
    pub expires_at: u64,
    pub renewed: Result<bool>,
}

pub(super) enum Issuer {
    Paired(Box<LocalReader>),
    Direct {
        dir: PathBuf,
        trusted: String,
        config: Zeroizing<Vec<u8>>,
    },
}

// Validate a personal deployment's pending direct issuer without contacting
// Xiaomi or replacing the currently paired provider.
fn direct_candidate(dir: &Path, trusted: &str) -> Option<&'static str> {
    let file = dir.join("issuer.direct.json");
    if file
        .symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        return None;
    }
    Some(
        if read_private(&file)
            .and_then(|bytes| super::direct::validate(dir, trusted, &bytes))
            .is_ok()
        {
            "configured"
        } else {
            "invalid"
        },
    )
}

impl Issuer {
    pub(super) fn load(
        dir: &Path,
        trusted: &str,
        provider: &mut &'static str,
    ) -> Result<(Self, [u8; 32])> {
        let issuer = dir.join("issuer.json");
        match issuer.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                *provider = "missing";
                return Err(Error::Invalid("missing MIPS issuer"));
            }
            Err(_) => return Err(BAD_PATH),
            Ok(_) => {}
        }
        let pairing = read_private(&issuer)?;
        let digest = Sha256::digest(pairing.as_slice()).into();
        #[derive(Deserialize)]
        struct Permissions<'a> {
            backend: Option<&'a str>,
            hub_did: &'a str,
            control_key: Option<serde::de::IgnoredAny>,
            #[serde(default)]
            controls: Vec<serde::de::IgnoredAny>,
        }
        let permissions: Permissions<'_> = serde_json::from_slice(&pairing).map_err(|_| CONFIG)?;
        if permissions.hub_did != trusted
            || permissions.control_key.is_some()
            || !permissions.controls.is_empty()
        {
            return Err(CONFIG);
        }
        let channel = match permissions.backend {
            None => {
                *provider = "ha_adapter";
                Self::Paired(Box::new(
                    LocalReader::new(&pairing, trusted).map_err(|_| CONFIG)?,
                ))
            }
            Some("direct") => {
                *provider = "direct";
                super::direct::validate(dir, trusted, &pairing)?;
                Self::Direct {
                    dir: dir.to_owned(),
                    trusted: trusted.to_owned(),
                    config: pairing,
                }
            }
            Some(_) => return Err(CONFIG),
        };
        Ok((channel, digest))
    }

    async fn issue(self, csr: String) -> Result<Value> {
        match self {
            Self::Paired(reader) => reader.renew_request(&csr).await,
            Self::Direct {
                dir,
                trusted,
                config,
            } => super::direct::issue(&dir, &trusted, &config, &csr).await,
        }
    }
}

struct Pending {
    _anchor: File,
    dir: PathBuf,
    item: Enrollment,
    authorities: [Pem; 2],
    identity_digest: [u8; 32],
    issuer_digest: [u8; 32],
}

struct Request {
    pending: Pending,
    issuer: Issuer,
    csr: String,
}

impl Pending {
    fn prepare(
        dir: PathBuf,
        trusted: &str,
        now: u64,
        pin: &str,
    ) -> Result<(Check, Option<Request>)> {
        let anchor = dir.join("ca.pem");
        let authorities = chain(&read_private(&anchor)?, pin)?;
        let lock = lock_anchor(&anchor)?;
        let raw = read_private(&dir.join("identity.json"))?;
        let item = Enrollment::parse(&raw)?;
        let cert = item.cert_pem.as_deref().ok_or(BAD_CERT)?;
        // An expired but authentic identity can still be renewed. It cannot
        // be used for TLS until load_identity has accepted a current leaf.
        let expires = item.expiry_checked(&authorities, cert, false)?;
        let mut check = Check {
            provider: "invalid",
            candidate: direct_candidate(&dir, trusted),
            expires_at: expires,
            renewed: Ok(false),
        };
        // Validate the pairing even outside the window. Otherwise a missing
        // issuer would be silently reported as a healthy standby.
        let (reader, issuer_digest) = match Issuer::load(&dir, trusted, &mut check.provider) {
            Ok(value) => value,
            Err(error) => {
                check.renewed = Err(error);
                return Ok((check, None));
            }
        };
        if now < expires.saturating_sub(RENEW_MARGIN) {
            return Ok((check, None));
        }
        let request = item.request()?;
        let csr = request["csr"].as_str().ok_or(BAD_CERT)?.to_owned();
        Ok((
            check,
            Some(Request {
                pending: Self {
                    _anchor: lock,
                    dir,
                    item,
                    authorities,
                    identity_digest: Sha256::digest(raw.as_slice()).into(),
                    issuer_digest,
                },
                issuer: reader,
                csr,
            }),
        ))
    }

    fn commit(mut self, reply: Value) -> Result<u64> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reply {
            cert_pem: String,
        }
        let response: Reply = serde_json::from_value(reply).map_err(|_| BAD_CERT)?;
        let expires = self.item.apply(&self.authorities, response.cert_pem)?;
        // A manual rotation or withdrawal of the pairing during the request
        // wins. Never apply a reply to a different identity or issuer.
        for (name, expected) in [
            ("identity.json", self.identity_digest),
            ("issuer.json", self.issuer_digest),
        ] {
            let raw = read_private(&self.dir.join(name))?;
            let actual: [u8; 32] = Sha256::digest(raw.as_slice()).into();
            if actual != expected {
                return Err(Error::Conflict("MIPS enrollment changed during renewal"));
            }
        }
        publish(&self.dir.join("identity.json"), &self.item, false)?;
        Ok(expires)
    }
}

async fn renew_with<F, Fut>(
    dir: &Path,
    trusted: &str,
    now: u64,
    pin: &str,
    send: F,
) -> Result<Check>
where
    F: FnOnce(Issuer, String) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    let dir = dir.to_owned();
    let trusted = trusted.to_owned();
    let pin = pin.to_owned();
    let (mut check, pending) =
        tokio::task::spawn_blocking(move || Pending::prepare(dir, &trusted, now, &pin))
            .await
            .map_err(|_| WORKER)??;
    let Some(Request {
        pending,
        issuer,
        csr,
    }) = pending
    else {
        return Ok(check);
    };
    check.renewed = async {
        let reply = send(issuer, csr).await?;
        let expires = tokio::task::spawn_blocking(move || pending.commit(reply))
            .await
            .map_err(|_| WORKER)??;
        check.expires_at = expires;
        Ok(true)
    }
    .await;
    Ok(check)
}

/// The renewed field is true only after publishing a fully verified identity.
/// No issuer is contacted outside the renewal window or without issuer.json.
/// The caller owns scheduling, bounded backoff, and reloading the new identity.
pub async fn renew_if_due(dir: &Path, trusted: &str) -> Result<Check> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Unavailable("clock"))?
        .as_secs();
    renew_with(dir, trusted, now, CA_HASH, Issuer::issue).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::date_time_ymd;
    use serde_json::json;
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };

    fn private_file(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        pin: String,
        due: u64,
        next: String,
        config: Value,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            }
            let (ca, issuer) = super::super::tests::issuing_fixture();
            private_file(&dir.path().join("ca.pem"), &ca);
            let pin = hex::encode(Sha256::digest(&ca));
            let mut identity = Enrollment::generate("42".into()).unwrap();
            let mut params = identity.params().unwrap();
            let key = identity.key().unwrap();
            params.not_after = date_time_ymd(2050, 1, 1);
            let old = params.signed_by(&key, &issuer).unwrap().pem();
            let due = identity.apply(&chain(&ca, &pin).unwrap(), old).unwrap() - RENEW_MARGIN;
            publish(&dir.path().join("identity.json"), &identity, true).unwrap();
            params.not_after = date_time_ymd(2051, 1, 1);
            let next = params.signed_by(&key, &issuer).unwrap().pem();
            let config = json!({"host":"10.0.0.2","port":8123,"hub_did":"12345",
                "request_key":"11".repeat(32),"reply_key":"22".repeat(32)});
            Self {
                dir,
                pin,
                due,
                next,
                config,
            }
        }
        fn configure(&self) {
            private_file(
                &self.dir.path().join("issuer.json"),
                &serde_json::to_vec(&self.config).unwrap(),
            );
        }
        fn read(&self) -> Enrollment {
            Enrollment::parse(&read_private(&self.dir.path().join("identity.json")).unwrap())
                .unwrap()
        }
        async fn blocked(&self, now: u64) -> Result<bool> {
            renew_with(self.dir.path(), "12345", now, &self.pin, |_, _| async {
                panic!("must not contact an issuer")
            })
            .await?
            .renewed
        }
    }

    #[tokio::test]
    async fn not_before_window_and_only_with_a_paired_reader() {
        let mut f = Fixture::new();
        assert!(matches!(
            f.blocked(f.due).await,
            Err(Error::Invalid("missing MIPS issuer"))
        ));
        private_file(&f.dir.path().join("issuer.json"), b"invalid");
        assert!(f.blocked(f.due - 1).await.is_err());
        assert!(f.blocked(f.due).await.is_err());
        f.configure();
        assert!(!f.blocked(f.due - 1).await.unwrap());
        f.config["hub_did"] = json!("12346");
        f.configure();
        assert!(f.blocked(f.due).await.is_err());
        f.config["hub_did"] = json!("12345");
        f.config["control_key"] = json!("44".repeat(32));
        f.config["controls"] = json!([{"did":"lamp","siid":2,"piid":1}]);
        f.configure();
        assert!(f.blocked(f.due).await.is_err());
    }

    #[tokio::test]
    async fn independent_provider_is_checked_locally_and_never_falls_back_to_ha() {
        let mut f = Fixture::new();
        f.config = json!({"backend":"direct", "hub_did":"12345","client_id":"18","business_id":"test",
            "redirect_uri":"https://test.invalid/return","certificate_url":"https://mico.api.mijia.tech/app/get_central_crt"});
        f.configure();
        assert!(f.blocked(f.due - 1).await.is_err());
        let grant = json!({"client_id":"18", "client_secret":"fixture", "refresh_token":"fixture",
            "access_token":"fixture","expires_at":42});
        private_file(
            &f.dir.path().join("oauth.json"),
            &serde_json::to_vec(&grant).unwrap(),
        );
        assert!(!f.blocked(f.due - 1).await.unwrap());
        let candidate = f.dir.path().join("issuer.direct.json");
        assert_eq!(direct_candidate(f.dir.path(), "12345"), None);
        private_file(&candidate, &serde_json::to_vec(&f.config).unwrap());
        assert_eq!(direct_candidate(f.dir.path(), "12345"), Some("configured"));
        assert_eq!(direct_candidate(f.dir.path(), "54321"), Some("invalid"));
        let old = f.read();
        let blocked = renew_with(
            f.dir.path(),
            "12345",
            f.due,
            &f.pin,
            |issuer, _| async move {
                assert!(matches!(issuer, Issuer::Direct { .. }));
                Err(Error::Unavailable("fixture"))
            },
        )
        .await
        .unwrap();
        assert_eq!(blocked.provider, "direct");
        assert!(blocked.renewed.is_err());
        assert!(f.read().cert_pem == old.cert_pem);
        let next = f.next.clone();
        let success = renew_with(
            f.dir.path(),
            "12345",
            f.due,
            &f.pin,
            |issuer, csr| async move {
                assert!(matches!(issuer, Issuer::Direct { .. }));
                assert!(csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----"));
                assert!(!csr.contains("PRIVATE KEY"));
                Ok(json!({"cert_pem":next}))
            },
        )
        .await
        .unwrap();
        assert_eq!(success.provider, "direct");
        assert!(success.renewed.unwrap());
        assert!(f.read().cert_pem != old.cert_pem);
        assert!(f.read().key_pem == old.key_pem);
        assert!(!f.blocked(f.due + 1).await.unwrap());
    }

    #[tokio::test]
    async fn renewal_preserves_key_and_identifier_and_publishes_only_once() {
        let f = Fixture::new();
        f.configure();
        let old = f.read();
        let next = f.next.clone();
        let result = renew_with(f.dir.path(), "12345", f.due, &f.pin, |_, csr| async move {
            assert!(csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----"));
            assert!(!csr.contains("PRIVATE KEY"));
            Ok(json!({"cert_pem":next}))
        })
        .await;
        let check = result.unwrap();
        assert_eq!(check.provider, "ha_adapter");
        assert!(check.expires_at > f.due + RENEW_MARGIN);
        assert!(check.renewed.unwrap());
        let renewed = f.read();
        assert!(old.key_pem == renewed.key_pem);
        assert_eq!(old.virtual_did, renewed.virtual_did);
        // The paired issuer only accepts the exact public request pinned at
        // first authorization, including after reload and certificate rotation.
        assert!(old.request().unwrap() == renewed.request().unwrap());
        assert_ne!(old.cert_pem, renewed.cert_pem);
        assert!(!f.blocked(f.due + 1).await.unwrap());
    }

    #[tokio::test]
    async fn refused_or_lost_reply_and_disabled_pairing_preserve_active_certificate() {
        let f = Fixture::new();
        f.configure();
        let sent = AtomicUsize::new(0);
        let old = f.read();
        let attempt = renew_with(f.dir.path(), "12345", f.due, &f.pin, |_, _| async {
            sent.fetch_add(1, Ordering::SeqCst);
            Err(Error::Timeout("fixture"))
        })
        .await;
        assert!(attempt.unwrap().renewed.is_err());
        assert_eq!(sent.load(Ordering::SeqCst), 1);
        for reply in [
            json!({"cert_pem":old.cert_pem}),
            json!({"cert_pem":"invalid"}),
            json!({"error":"refused"}),
        ] {
            assert!(
                renew_with(f.dir.path(), "12345", f.due, &f.pin, |_, _| async move {
                    Ok(reply)
                })
                .await
                .unwrap()
                .renewed
                .is_err()
            );
        }
        let conflict = renew_with(f.dir.path(), "12345", f.due, &f.pin, |_, _| async {
            fs::remove_file(f.dir.path().join("issuer.json")).unwrap();
            Ok(json!({"cert_pem":f.next}))
        })
        .await;
        assert!(conflict.unwrap().renewed.is_err());
        assert_eq!(old.cert_pem, f.read().cert_pem);
    }
}
