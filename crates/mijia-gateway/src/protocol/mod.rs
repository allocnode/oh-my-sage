//! Client-side wire codec. No network access or authentication retries here.
mod frames;
mod handshake;

use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use mijia_service::{Error, Result};
use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

pub use frames::{DATA, MAX_FRAME, compress, decompress};
pub use handshake::{FirstRound, SecondRound};

pub const OFFER: &[u8] = b"\x01[\"passcode\"]";
pub const SELECTED: u8 = 2;
pub const SESSION_KEY: u8 = 3;
pub const REJECTED: u8 = 4;
pub const ROUND_ONE: u8 = 32;
pub const ROUND_TWO: u8 = 33;

pub fn payload(frame: &[u8], expected: u8) -> Result<&[u8]> {
    match frame.split_first() {
        Some((&REJECTED, _)) => Err(Error::LoginRejected),
        Some((&kind, body)) if kind == expected => Ok(body),
        _ => Err(Error::Protocol("unexpected frame type")),
    }
}

pub fn accept_protocol(frame: &[u8]) -> Result<()> {
    let data = payload(frame, SELECTED)?;
    let selection: serde_json::Value =
        serde_json::from_slice(data).map_err(|_| Error::Protocol("selection"))?;
    if selection["protocol"] != "passcode" {
        return Err(Error::Protocol("selection"));
    }
    Ok(())
}

pub fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 1);
    out.push(kind);
    out.extend_from_slice(body);
    out
}

struct Cipher {
    key: Zeroizing<[u8; 24]>,
    sent: u32,
    received: u32,
}

impl Cipher {
    fn new(material: &[u8]) -> Result<Self> {
        let key = Zeroizing::new(
            material
                .try_into()
                .map_err(|_| Error::Protocol("key length"))?,
        );
        Ok(Self {
            key,
            sent: 0,
            received: 0,
        })
    }

    fn parameters(&self, counter: u32) -> (Aes128Gcm, [u8; 12]) {
        let cipher = Aes128Gcm::new_from_slice(&self.key[..16]).expect("fixed AES-128 key size");
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&self.key[16..]);
        nonce[8..].copy_from_slice(&counter.to_le_bytes());
        (cipher, nonce)
    }

    fn seal(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let counter = self
            .sent
            .checked_add(1)
            .ok_or(Error::Protocol("exhausted frame counter"))?;
        let (cipher, nonce) = self.parameters(counter);
        self.sent = counter;
        let sealed = cipher
            .encrypt(&nonce.into(), bytes)
            .map_err(|_| Error::Protocol("frame encryption"))?;
        let mut out = Vec::with_capacity(sealed.len() + 4);
        out.extend_from_slice(&counter.to_le_bytes());
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn open(&mut self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if !(20..=MAX_FRAME).contains(&bytes.len()) {
            return Err(Error::Protocol("frame length"));
        }
        let counter = u32::from_le_bytes(bytes[..4].try_into().expect("checked header"));
        if counter <= self.received {
            return Err(Error::Protocol("stale frame counter"));
        }
        let (cipher, nonce) = self.parameters(counter);
        let plain = cipher
            .decrypt(&nonce.into(), &bytes[4..])
            .map_err(|_| Error::Protocol("frame authentication"))?;
        self.received = counter;
        Ok(Zeroizing::new(plain))
    }
}

/// The two directional secrets are never serialized, cloned or logged. The
/// envelope follows the existing hub protocol and is used only for exchange.
pub struct Exchange {
    envelope: Cipher,
    outgoing: Zeroizing<[u8; 24]>,
    incoming: Option<Cipher>,
    sent: bool,
}

impl Exchange {
    fn new(shared: &[u8]) -> Result<Self> {
        let mut outgoing = Zeroizing::new([0; 24]);
        OsRng
            .try_fill_bytes(outgoing.as_mut())
            .map_err(|_| Error::Unavailable("randomness"))?;
        Ok(Self {
            envelope: Cipher::new(shared)?,
            outgoing,
            incoming: None,
            sent: false,
        })
    }

    pub fn send(&mut self) -> Result<Vec<u8>> {
        if self.sent {
            return Err(Error::Protocol("duplicate key send"));
        }
        self.sent = true;
        Ok(frame(
            SESSION_KEY,
            &self.envelope.seal(self.outgoing.as_ref())?,
        ))
    }

    pub fn receive(&mut self, message: &[u8]) -> Result<()> {
        if self.incoming.is_some() {
            return Err(Error::Protocol("duplicate key receipt"));
        }
        let bytes = payload(message, SESSION_KEY)?;
        if bytes.len() != 44 {
            return Err(Error::Protocol("key envelope length"));
        }
        let material = self.envelope.open(bytes)?;
        if material.as_slice() == self.outgoing.as_ref() {
            return Err(Error::Protocol("invalid direction key"));
        }
        self.incoming = Some(Cipher::new(&material)?);
        Ok(())
    }

    pub fn finish(self) -> Result<Channel> {
        if !self.sent {
            return Err(Error::Protocol("local key missing"));
        }
        Ok(Channel {
            incoming: self.incoming.ok_or(Error::Protocol("peer key missing"))?,
            outgoing: Cipher::new(self.outgoing.as_ref())?,
        })
    }
}

pub struct Channel {
    incoming: Cipher,
    outgoing: Cipher,
}

impl Channel {
    pub fn encode(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let sealed = self.outgoing.seal(&compress(data)?)?;
        if sealed.len() >= MAX_FRAME {
            return Err(Error::Protocol("oversized frame"));
        }
        Ok(frame(DATA, &sealed))
    }

    pub fn decode(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        if message.first() != Some(&DATA) {
            return Err(Error::Protocol("expected data frame"));
        }
        decompress(&self.incoming.open(&message[1..])?)
    }
}

#[cfg(test)]
fn wire_fixture() -> &'static serde_json::Value {
    static FIXTURE: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    FIXTURE.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../tests/fixtures/hub/wire.json")).unwrap()
    })
}

#[cfg(test)]
pub(crate) fn wire_frame(name: &str) -> Vec<u8> {
    let encoded = wire_fixture()[name].as_str().unwrap();
    (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_public_vector_and_replay_handling() {
        let frame = wire_frame("zeroKeyFrame");
        let mut decoder = Cipher::new(&[0; 24]).unwrap();
        let mut invalid = frame.clone();
        invalid[0] = 42;
        assert!(decoder.open(&invalid).is_err());
        let plain = decoder.open(&frame).unwrap();
        assert_eq!(decompress(&plain).unwrap(), br#"{"id":7,"result":[]}"#);
        assert!(decoder.open(&frame).is_err());
        decoder.sent = u32::MAX;
        assert!(decoder.seal(b"data").is_err());
    }

    #[test]
    fn both_peer_orderings() {
        for local_first in [true, false] {
            let mut client = Exchange::new(&[0; 24]).unwrap();
            let mut peer = Exchange::new(&[0; 24]).unwrap();
            if local_first {
                peer.receive(&client.send().unwrap()).unwrap();
                client.receive(&peer.send().unwrap()).unwrap();
            } else {
                client.receive(&peer.send().unwrap()).unwrap();
                peer.receive(&client.send().unwrap()).unwrap();
            }
            assert!(client.send().is_err());
            let mut c = client.finish().unwrap();
            let mut s = peer.finish().unwrap();
            assert_eq!(
                s.decode(&c.encode(b"example").unwrap()).unwrap(),
                b"example"
            );
        }
    }
}
