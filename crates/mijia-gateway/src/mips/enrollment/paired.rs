use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use mijia_service::{Error, Result};
use rand_core::{OsRng, RngCore};
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use serde_json::Value;

use std::{
    net::Ipv4Addr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const REQUEST: &[u8] = b"mijia-reader-v1";
const LIMIT: usize = 2 * 1024 * 1024;
const INVALID: Error = Error::Invalid("private reader configuration");
const FAILURE: Error = Error::Unavailable("local property reader");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config<'a> {
    host: Ipv4Addr,
    port: u16,
    request_key: &'a str,
    reply_key: &'a str,
    hub_did: &'a str,
    control_key: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    controls: Vec<serde::de::IgnoredAny>,
}
pub struct LocalReader {
    host: String,
    client: Client,
    request: Zeroizing<[u8; 32]>,
    reply: Zeroizing<[u8; 32]>,
}

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(key.into())
}
impl LocalReader {
    pub fn new(raw: &[u8], trusted: &str) -> Result<Self> {
        let options: Config<'_> = serde_json::from_slice(raw).map_err(|_| INVALID)?;
        if options.control_key.is_some()
            || !options.controls.is_empty()
            || !options.host.is_private()
            || options.port == 0
            || options.hub_did != trusted
            || trusted.is_empty()
            || !trusted.bytes().all(|n| n.is_ascii_digit())
        {
            return Err(INVALID);
        }
        let decode = |text: &str| -> Result<Zeroizing<[u8; 32]>> {
            let mut v = Zeroizing::new([0; 32]);
            hex::decode_to_slice(text, &mut *v).map_err(|_| INVALID)?;
            if *v == [0; 32] {
                return Err(INVALID);
            }
            Ok(v)
        };
        let request = decode(options.request_key)?;
        let reply = decode(options.reply_key)?;
        if *request == *reply {
            return Err(INVALID);
        }
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(14))
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| FAILURE)?;
        Ok(Self {
            host: format!(
                "http://{}:{}/api/mijia_geek_reader/v1",
                options.host, options.port
            ),
            request,
            client,
            reply,
        })
    }
    // This method is not reachable via general property/tool dispatch.
    pub(crate) async fn renew_request(&self, csr: &str) -> Result<Value> {
        self.issuer_exchange(csr, "renew").await
    }
    async fn issuer_exchange(&self, csr: &str, op: &'static str) -> Result<Value> {
        if csr.len() > 2048 || !csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----") {
            return Err(INVALID);
        }
        self.exchange(
            serde_json::json!({"op":op,"csr":csr}),
            &self.request,
            REQUEST,
        )
        .await
    }
    async fn exchange(&self, mut query: Value, key: &[u8; 32], aad: &[u8]) -> Result<Value> {
        query["time"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| FAILURE)?
                .as_millis()
        );
        let mut nonce = [0; 12];
        OsRng.try_fill_bytes(&mut nonce).map_err(|_| FAILURE)?;
        let data = Zeroizing::new(serde_json::to_vec(&query).map_err(|_| INVALID)?);
        if data.len() > 32768 {
            return Err(INVALID);
        }
        let mut body = nonce.to_vec();
        body.extend(
            cipher(key)
                .encrypt(Nonce::from_slice(&nonce), Payload { msg: &data, aad })
                .map_err(|_| FAILURE)?,
        );
        let mut response = self
            .client
            .post(&self.host)
            .header("content-type", "application/octet-stream")
            .body(body)
            .send()
            .await
            .map_err(|_| FAILURE)?;
        if response.status() != 200 {
            return Err(FAILURE);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILURE)? {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(FAILURE);
            }
            bytes.extend_from_slice(&chunk);
        }
        decode_reply(&bytes, &nonce, &self.reply)
    }
}
fn decode_reply(bytes: &[u8], nonce: &[u8; 12], key: &[u8; 32]) -> Result<Value> {
    if bytes.len() < 28 {
        return Err(FAILURE);
    }
    let response = Zeroizing::new(
        cipher(key)
            .decrypt(
                Nonce::from_slice(&bytes[..12]),
                Payload {
                    msg: &bytes[12..],
                    aad: nonce,
                },
            )
            .map_err(|_| FAILURE)?,
    );
    let reply: Value = serde_json::from_slice(&response).map_err(|_| FAILURE)?;
    if !reply.is_object() || reply.get("error").is_some() {
        return Err(FAILURE);
    }
    Ok(reply)
}
