//! The gateway has no IP SAN. Its exact enrolled leaf replaces a DNS name.
//! Both that binding and PKI path validation to the private CA must succeed.
use super::{Config, INVALID};
use mijia_service::Result;
use rustls::{
    ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    client::{
        Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_cert_signed_by_trust_anchor,
    },
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
    server::ParsedCertificate,
};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use x509_parser::parse_x509_certificate;

fn expiry(cert: &CertificateDer<'_>) -> Option<u64> {
    let (rest, parsed) = parse_x509_certificate(cert).ok()?;
    if !rest.is_empty() {
        return None;
    }
    parsed.validity().not_after.timestamp().try_into().ok()
}

/// Handshake verification alone does not expire a long-lived MQTT connection.
/// End this identity's lease at the earlier of its client and pinned broker leaves.
#[derive(Debug, Clone)]
pub(super) struct Lease(Arc<AtomicU64>);
impl Lease {
    fn new(client_expiry: u64) -> Self {
        Self(Arc::new(AtomicU64::new(client_expiry)))
    }
    fn remaining(&self) -> u64 {
        self.0
            .load(Ordering::Acquire)
            .saturating_sub(UnixTime::now().as_secs())
    }
    pub(super) fn valid(&self) -> bool {
        self.remaining() > 0
    }
    pub(super) async fn expired(&self) {
        while self.valid() {
            tokio::time::sleep(Duration::from_secs(self.remaining().min(30))).await;
        }
    }
    #[cfg(test)]
    pub(super) fn expire(&self) {
        self.0.store(0, Ordering::Release);
    }
}

#[derive(Debug)]
struct HubVerifier {
    lease: Lease,
    roots: RootCertStore,
    algorithms: WebPkiSupportedAlgorithms,
    leaf: [u8; 32],
}
impl ServerCertVerifier for HubVerifier {
    fn verify_server_cert(
        &self,
        ee: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        let digest: [u8; 32] = Sha256::digest(ee.as_ref()).into();
        if digest != self.leaf {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        let cert = ParsedCertificate::try_from(ee)?;
        verify_server_cert_signed_by_trust_anchor(
            &cert,
            &self.roots,
            intermediates,
            now,
            self.algorithms.all,
        )?;
        let expires = expiry(ee).ok_or(Error::InvalidCertificate(
            rustls::CertificateError::BadEncoding,
        ))?;
        self.lease.0.fetch_min(expires, Ordering::AcqRel);
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub(super) fn client(cfg: &Config) -> Result<(Arc<ClientConfig>, Lease)> {
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(&cfg.ca_pem) {
        roots.add(cert.map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    }
    if roots.is_empty() || cfg.server_cert_sha256 == [0; 32] {
        return Err(INVALID);
    }
    let chain = CertificateDer::pem_slice_iter(&cfg.cert_pem)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| INVALID)?;
    let lease = Lease::new(chain.first().and_then(expiry).ok_or(INVALID)?);
    if !lease.valid() {
        return Err(INVALID);
    }
    let key = PrivateKeyDer::from_pem_slice(&cfg.key_pem).map_err(|_| INVALID)?;
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let algorithms = provider.signature_verification_algorithms;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| INVALID)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(HubVerifier {
            lease: lease.clone(),
            roots,
            algorithms,
            leaf: cfg.server_cert_sha256,
        }))
        .with_client_auth_cert(chain, key)
        .map_err(|_| INVALID)?;
    // A reconnect must verify the server and supply the current client identity again.
    tls.resumption = Resumption::disabled();
    Ok((Arc::new(tls), lease))
}
