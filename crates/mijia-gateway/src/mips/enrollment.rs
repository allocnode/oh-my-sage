mod direct;
mod paired;
mod renewal;
pub(super) use renewal::renew_if_due;
use std::{
    fs::{File, Metadata},
    io::{Read, Write},
    path::Path,
};

use mijia_service::{Error, Result};
#[cfg(test)]
use rand_core::{OsRng, RngCore};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, DnValue, KeyPair, PKCS_ED25519, PublicKeyData,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use tempfile::NamedTempFile;
use x509_parser::{pem::Pem, prelude::*};
use zeroize::{Zeroize, Zeroizing};

/// SHA-256 of the published two-certificate Xiaomi Home CN trust bundle.
/// https://github.com/XiaoMi/ha_xiaomi_home/blob/v0.5.0/custom_components/xiaomi_home/miot/const.py
const CA_HASH: &str = "8b7bf306be3632e08b0ead308249e5f2b2520dc921ad143872d5fcc7c68d6759";
pub const RENEW_MARGIN: u64 = 3 * 86_400;
const MAX_BYTES: u64 = 32768;
const BAD_ID: Error = Error::Invalid("MIPS identity");
const BAD_CERT: Error = Error::Invalid("MIPS client certificate or issuer");
const BAD_PATH: Error = Error::Storage("MIPS private directory or file");

/// Never derive Debug or expose the key through a tool or status response.
pub struct Identity {
    pub virtual_did: String,
    pub key_pem: Zeroizing<Vec<u8>>,
    pub cert_pem: Vec<u8>,
    pub ca_pem: Vec<u8>,
    pub expires_at: u64,
}

fn private(meta: &Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || (meta.is_file() && meta.nlink() != 1) {
            return Err(BAD_PATH);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(BAD_PATH);
        }
    }
    if meta.is_symlink() {
        return Err(BAD_PATH);
    }
    Ok(())
}

/// Load a private bridge policy or identity file without following a link.
pub fn read_private(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    read_bounded(path, MAX_BYTES)
}

// Legacy hub.json can contain 1024 exact grants and outgrow a credential file.
pub(super) fn read_hub(dir: &Path) -> Result<Zeroizing<Vec<u8>>> {
    read_bounded(&dir.join("hub.json"), 256 * 1024)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Zeroizing<Vec<u8>>> {
    if !path.is_absolute() {
        return Err(BAD_PATH);
    }
    let parent = path
        .parent()
        .ok_or(BAD_PATH)?
        .symlink_metadata()
        .map_err(|_| BAD_PATH)?;
    let before = path.symlink_metadata().map_err(|_| BAD_PATH)?;
    if !parent.is_dir() || !before.is_file() || before.len() > limit {
        return Err(BAD_PATH);
    }
    private(&parent)?;
    private(&before)?;
    let f = File::open(path).map_err(|_| BAD_PATH)?;
    let opened = f.metadata().map_err(|_| BAD_PATH)?;
    private(&opened)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != opened.dev() || before.ino() != opened.ino() {
            return Err(BAD_PATH);
        }
    }
    let mut raw = Zeroizing::new(Vec::with_capacity(before.len() as usize + 1));
    f.take(limit + 1)
        .read_to_end(&mut raw)
        .map_err(|_| BAD_PATH)?;
    if raw.is_empty() || raw.len() > limit as usize {
        return Err(BAD_PATH);
    }
    Ok(raw)
}

fn is_decimal(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == s)
}

fn subject(uid: &str, did: &str) -> Result<String> {
    if !is_decimal(uid) || !is_decimal(did) || uid == did {
        return Err(BAD_ID);
    }
    // The issuer uses this SHA-1 string as a legacy device label only.
    let hash = hex::encode(Sha1::digest(did.as_bytes()));
    Ok(format!("mips.{uid}.{hash}.2"))
}

fn parse_cert(pem: &Pem) -> Result<X509Certificate<'_>> {
    if pem.label != "CERTIFICATE" {
        return Err(BAD_CERT);
    }
    let (rest, cert) = parse_x509_certificate(&pem.contents).map_err(|_| BAD_CERT)?;
    if !rest.is_empty() || cert.tbs_certificate.signature != cert.signature_algorithm {
        return Err(BAD_CERT);
    }
    Ok(cert)
}

fn signed_by(cert: &X509Certificate<'_>, issuer: &X509Certificate<'_>) -> bool {
    cert.issuer() == issuer.subject()
        && issuer.is_ca()
        && issuer.validity().is_valid()
        && cert.verify_signature(Some(issuer.public_key())).is_ok()
}

fn chain(data: &[u8], pin: &str) -> Result<[Pem; 2]> {
    if data.len() > MAX_BYTES as usize || hex::encode(Sha256::digest(data)) != pin {
        return Err(BAD_CERT);
    }
    let blocks: [Pem; 2] = Pem::iter_from_buffer(data)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| BAD_CERT)?
        .try_into()
        .map_err(|_| BAD_CERT)?;
    let root = parse_cert(&blocks[0])?;
    let intermediate = parse_cert(&blocks[1])?;
    if !intermediate.is_ca()
        || !intermediate.validity().is_valid()
        || !signed_by(&root, &root)
        || !signed_by(&intermediate, &root)
    {
        return Err(BAD_CERT);
    }
    Ok(blocks)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    uid: String,
    virtual_did: String,
    key_pem: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cert_pem: Option<String>,
}

impl Drop for Enrollment {
    fn drop(&mut self) {
        self.key_pem.zeroize();
    }
}

impl Enrollment {
    #[cfg(test)]
    pub fn generate(uid: String) -> Result<Self> {
        let mut bytes = [0; 8];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| Error::Unavailable("MIPS randomness"))?;
        let virtual_did = u64::from_be_bytes(bytes).to_string();
        subject(&uid, &virtual_did)?;
        let key_pem = KeyPair::generate_for(&PKCS_ED25519)
            .map_err(|_| BAD_ID)?
            .serialize_pem();
        Ok(Self {
            uid,
            virtual_did,
            key_pem,
            cert_pem: None,
        })
    }

    pub fn parse(raw: &[u8]) -> Result<Self> {
        let item: Self = serde_json::from_slice(raw).map_err(|_| BAD_ID)?;
        subject(&item.uid, &item.virtual_did)?;
        item.key()?;
        Ok(item)
    }

    fn key(&self) -> Result<KeyPair> {
        KeyPair::from_pkcs8_pem_and_sign_algo(&self.key_pem, &PKCS_ED25519).map_err(|_| BAD_ID)
    }

    fn params(&self) -> Result<CertificateParams> {
        let mut p = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(
            DnType::CountryName,
            DnValue::PrintableString("CN".try_into().map_err(|_| BAD_ID)?),
        );
        dn.push(DnType::OrganizationName, "Mijia Device");
        dn.push(DnType::CommonName, subject(&self.uid, &self.virtual_did)?);
        p.distinguished_name = dn;
        Ok(p)
    }

    /// The caller must pipe the resulting request to an authorized issuer.
    /// This is the only enrollment operation that includes account identifiers.
    pub fn request(&self) -> Result<serde_json::Value> {
        let csr = self
            .params()?
            .serialize_request(&self.key()?)
            .and_then(|r| r.pem())
            .map_err(|_| BAD_ID)?;
        Ok(serde_json::json!({"uid":self.uid,"virtual_did":self.virtual_did,"csr":csr}))
    }

    fn expiry_checked(&self, issuers: &[Pem; 2], pem: &str, require_current: bool) -> Result<u64> {
        if pem.len() > 8192 || !pem.trim_start().starts_with("-----BEGIN CERTIFICATE-----") {
            return Err(BAD_CERT);
        }
        let (rest, leaf_pem) = parse_x509_pem(pem.as_bytes()).map_err(|_| BAD_CERT)?;
        if !rest.iter().all(u8::is_ascii_whitespace) {
            return Err(BAD_CERT);
        }
        let cert = parse_cert(&leaf_pem)?;
        let cn = subject(&self.uid, &self.virtual_did)?;
        let dn = cert.subject();
        if dn.iter_attributes().count() != 3
            || dn.iter_country().next().and_then(|v| v.as_str().ok()) != Some("CN")
            || dn.iter_organization().next().and_then(|v| v.as_str().ok()) != Some("Mijia Device")
            || dn.iter_common_name().next().and_then(|v| v.as_str().ok()) != Some(cn.as_str())
            || cert.public_key().raw != self.key()?.subject_public_key_info()
            || cert.is_ca()
            || require_current && !cert.validity().is_valid()
            || cert
                .key_usage()
                .map_err(|_| BAD_CERT)?
                .is_some_and(|e| !e.value.digital_signature())
            || cert
                .extended_key_usage()
                .map_err(|_| BAD_CERT)?
                .is_some_and(|e| !e.value.client_auth && !e.value.any)
            || !issuers
                .iter()
                .any(|i| parse_cert(i).is_ok_and(|issuer| signed_by(&cert, &issuer)))
        {
            return Err(BAD_CERT);
        }
        cert.validity()
            .not_after
            .timestamp()
            .try_into()
            .map_err(|_| BAD_CERT)
    }

    fn expiry(&self, issuers: &[Pem; 2], pem: &str) -> Result<u64> {
        self.expiry_checked(issuers, pem, true)
    }
    fn apply(&mut self, issuers: &[Pem; 2], cert: String) -> Result<u64> {
        let expires = self.expiry_checked(issuers, &cert, true)?;
        if let Some(old) = &self.cert_pem
            && self.expiry_checked(issuers, old, false)? >= expires
        {
            return Err(Error::Conflict("MIPS certificate is not newer"));
        }
        self.cert_pem = Some(cert);
        Ok(expires)
    }
}

/// Serialize changes by the CLI and the runtime using the same stable, pinned
/// anchor. No persistent lock file is needed. Read and verify the anchor first.
pub fn lock_anchor(anchor: &Path) -> Result<File> {
    let lock = File::open(anchor).map_err(|_| BAD_PATH)?;
    lock.try_lock()
        .map_err(|_| Error::Busy("MIPS enrollment"))?;
    Ok(lock)
}

/// Persist a validated identity atomically in its private directory.
fn publish(path: &Path, item: &Enrollment, create: bool) -> Result<()> {
    publish_private(path, item, create)
}
fn publish_private(path: &Path, item: &impl Serialize, create: bool) -> Result<()> {
    let dir = path.parent().ok_or(BAD_PATH)?;
    let mut temp = NamedTempFile::new_in(dir).map_err(|_| BAD_PATH)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|_| BAD_PATH)?;
    }
    let encoded = Zeroizing::new(serde_json::to_vec(item).map_err(|_| BAD_PATH)?);
    temp.write_all(&encoded).map_err(|_| BAD_PATH)?;
    temp.as_file().sync_all().map_err(|_| BAD_PATH)?;
    if create {
        temp.persist_noclobber(path).map_err(|_| BAD_PATH)?;
    } else {
        temp.persist(path).map_err(|_| BAD_PATH)?;
    }
    #[cfg(unix)]
    File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|_| BAD_PATH)?;
    Ok(())
}
pub fn load_identity(dir: &Path) -> Result<Identity> {
    load_pinned(dir, CA_HASH)
}

fn load_pinned(dir: &Path, pin: &str) -> Result<Identity> {
    let ca_pem = read_private(&dir.join("ca.pem"))?;
    let mut record = Enrollment::parse(&read_private(&dir.join("identity.json"))?)?;
    let cert = record.cert_pem.take().ok_or(BAD_CERT)?;
    let expires_at = record.expiry(&chain(&ca_pem, pin)?, &cert)?;
    Ok(Identity {
        virtual_did: std::mem::take(&mut record.virtual_did),
        key_pem: Zeroizing::new(std::mem::take(&mut record.key_pem).into_bytes()),
        cert_pem: cert.into_bytes(),
        ca_pem: ca_pem.to_vec(),
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{
        BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, date_time_ymd,
    };

    fn ca(name: &str) -> CertificateParams {
        let mut p = CertificateParams::default();
        p.distinguished_name.push(DnType::CommonName, name);
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p
    }
    pub(super) fn issuing_fixture() -> (Vec<u8>, Issuer<'static, KeyPair>) {
        let root = ca("Synthetic root");
        let root_key = KeyPair::generate().unwrap();
        let root_cert = root.self_signed(&root_key).unwrap();
        let root_issuer = Issuer::new(root, root_key);
        let sub = ca("Synthetic issuing CA");
        let key = KeyPair::generate().unwrap();
        let sub_cert = sub.signed_by(&key, &root_issuer).unwrap();
        let pem = (root_cert.pem() + &sub_cert.pem()).into_bytes();
        (pem, Issuer::new(sub, key))
    }

    #[test]
    fn verifies_private_key_subject_issuer_and_expiry_before_connect() {
        let (pem, signer) = issuing_fixture();
        let pin = hex::encode(Sha256::digest(&pem));
        let trust = chain(&pem, &pin).unwrap();
        let uid = "42";
        let did = "123";
        let key = KeyPair::generate_for(&PKCS_ED25519).unwrap();
        let record = Enrollment {
            uid: uid.into(),
            virtual_did: did.into(),
            key_pem: key.serialize_pem(),
            cert_pem: None,
        };
        let mut params = CertificateParams::default();
        params.distinguished_name = DistinguishedName::new();
        params.distinguished_name.push(DnType::CountryName, "CN");
        params
            .distinguished_name
            .push(DnType::OrganizationName, "Mijia Device");
        params
            .distinguished_name
            .push(DnType::CommonName, subject(uid, did).unwrap());
        let first = params.signed_by(&key, &signer).unwrap().pem();
        let expires = record.expiry(&trust, &first).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("identity.json");
        let ca = dir.path().join("ca.pem");
        let mut binding = serde_json::json!({"uid":uid,"virtual_did":did,"key_pem":record.key_pem,"cert_pem":first});
        std::fs::write(&ca, pem).unwrap();
        std::fs::write(&file, binding.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            for path in [&file, &ca] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        assert!(load_identity(dir.path()).is_err());
        assert_eq!(load_pinned(dir.path(), &pin).unwrap().expires_at, expires);
        binding["uid"] = serde_json::json!("43");
        std::fs::write(&file, binding.to_string()).unwrap();
        assert!(load_pinned(dir.path(), &pin).is_err());
        binding["uid"] = serde_json::json!(uid);
        binding["cert_pem"] = serde_json::json!("incomplete replacement");
        std::fs::write(&file, binding.to_string()).unwrap();
        assert!(load_pinned(dir.path(), &pin).is_err());
        assert!(record.expiry(&trust, &(first.clone() + &first)).is_err());
        let wrong = KeyPair::generate_for(&PKCS_ED25519).unwrap();
        assert!(
            record
                .expiry(&trust, &params.signed_by(&wrong, &signer).unwrap().pem())
                .is_err()
        );
        let (_, other) = issuing_fixture();
        assert!(
            record
                .expiry(&trust, &params.signed_by(&key, &other).unwrap().pem())
                .is_err()
        );
        params.not_after = date_time_ymd(2000, 1, 1);
        assert!(
            record
                .expiry(&trust, &params.signed_by(&key, &signer).unwrap().pem())
                .is_err()
        );
    }

    #[test]
    fn rejects_non_private_or_linked_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hub.json");
        std::fs::write(&file, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read_private(&file).is_err());
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(read_private(&link).is_err());
        }
        assert_eq!(&**read_private(&file).unwrap(), b"fixture");
        assert!(read_private(Path::new("hub.json")).is_err());
        std::fs::write(&file, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(read_private(&file).is_err());
        assert!(read_hub(dir.path()).is_ok());
        std::fs::write(&file, vec![b' '; 256 * 1024 + 1]).unwrap();
        assert!(read_hub(dir.path()).is_err());
    }
}
