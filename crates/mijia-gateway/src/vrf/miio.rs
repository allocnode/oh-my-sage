//! Xiaomi miIO wire compatibility, limited to a single provisioned destination.
//! Wire format references: python-miio/miio/protocol.py and
//! al-one/hass-xiaomi-miot v1.1.4 core/mini_miio.py. This peer only uses
//! get_properties/set_properties. The envelope is the device's existing format.
use super::valid;
use aes::Aes128;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use mijia_service::{Error, Result};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    net::UdpSocket,
    time::{Instant, timeout},
};
use zeroize::Zeroizing;

const MAGIC: [u8; 2] = [0x21, 0x31];
const HEADER: usize = 32;
const MAX_RESPONSE: usize = 10240;
const MAX_REQUEST: usize = 1024;
const PROTOCOL: Error = Error::Protocol("VRF local response");
const UNAVAILABLE: Error = Error::Unavailable("VRF parent");
const PING_TIMEOUT: Duration = Duration::from_millis(1000);
const RPC_TIMEOUT: Duration = Duration::from_millis(2150);

#[derive(Deserialize)]
struct Reply {
    id: u32,
    result: Vec<Row>,
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Row {
    did: String,
    siid: u32,
    piid: u32,
    code: i32,
    value: Option<Value>,
}

pub(super) struct Peer {
    target: SocketAddrV4,
    parent: u32,
    token: Zeroizing<[u8; 16]>,
    key: Zeroizing<[u8; 16]>,
    iv: Zeroizing<[u8; 16]>,
}

pub(super) struct Bus<'a> {
    peer: &'a Peer,
    socket: UdpSocket,
    stamp: u32,
    synced: Instant,
}

impl Peer {
    pub(super) fn new(host: Ipv4Addr, parent: u32, token: Zeroizing<[u8; 16]>) -> Self {
        let key = Zeroizing::new(<[u8; 16]>::from(Md5::digest(token.as_slice())));
        let iv = Zeroizing::new(
            Md5::new()
                .chain_update(key.as_slice())
                .chain_update(token.as_slice())
                .finalize()
                .into(),
        );
        Self {
            target: SocketAddrV4::new(host, 54321),
            parent,
            token,
            key,
            iv,
        }
    }

    #[cfg(test)]
    pub(super) fn loopback(&mut self, port: u16) {
        self.target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    }

    pub(super) async fn open(&self) -> Result<Bus<'_>> {
        timeout(PING_TIMEOUT, self.handshake())
            .await
            .map_err(|_| Error::Timeout("VRF parent handshake"))?
    }

    async fn handshake(&self) -> Result<Bus<'_>> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .await
            .map_err(|_| UNAVAILABLE)?;
        socket.connect(self.target).await.map_err(|_| UNAVAILABLE)?;
        let mut hello = [0xff; HEADER];
        hello[..4].copy_from_slice(&[0x21, 0x31, 0, 32]);
        if socket.send(&hello).await.map_err(|_| UNAVAILABLE)? != hello.len() {
            return Err(UNAVAILABLE);
        }
        // Ignore all bytes of the greeting beyond the protocol metadata.
        let mut response = Zeroizing::new([0; HEADER + 1]);
        let len = socket
            .recv(response.as_mut_slice())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if len != HEADER {
            return Err(PROTOCOL);
        }
        let stamp = self.validate_header(&response[..len])?;
        Ok(Bus {
            peer: self,
            socket,
            stamp,
            synced: Instant::now(),
        })
    }

    fn validate_header(&self, raw: &[u8]) -> Result<u32> {
        if raw.len() < HEADER
            || raw[..2] != MAGIC
            || u16::from_be_bytes([raw[2], raw[3]]) as usize != raw.len()
            || raw[8..12] != self.parent.to_be_bytes()
        {
            return Err(PROTOCOL);
        }
        let stamp = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]);
        if matches!(stamp, 0 | u32::MAX) {
            return Err(PROTOCOL);
        }
        Ok(stamp)
    }

    fn checksum(&self, head: &[u8], body: &[u8]) -> [u8; 16] {
        Md5::new()
            .chain_update(head)
            .chain_update(self.token.as_slice())
            .chain_update(body)
            .finalize()
            .into()
    }

    fn encode(&self, stamp: u32, msg: &Value) -> Result<Vec<u8>> {
        let mut body = Zeroizing::new(serde_json::to_vec(msg).map_err(|_| PROTOCOL)?);
        body.push(0);
        let encrypted = cbc::Encryptor::<Aes128>::new((&*self.key).into(), (&*self.iv).into())
            .encrypt_padded_vec_mut::<Pkcs7>(&body);
        let size = HEADER + encrypted.len();
        if size > MAX_REQUEST {
            return Err(Error::Invalid("oversized VRF request"));
        }
        let mut frame = Vec::with_capacity(size);
        frame.extend(MAGIC);
        frame.extend((size as u16).to_be_bytes());
        frame.extend([0; 4]);
        frame.extend(self.parent.to_be_bytes());
        frame.extend(stamp.to_be_bytes());
        let check = self.checksum(&frame, &encrypted);
        frame.extend(check);
        frame.extend(encrypted);
        Ok(frame)
    }

    fn decode(&self, stamp: u32, frame: &mut [u8]) -> Result<()> {
        if frame.len() <= HEADER
            || frame.len() > MAX_RESPONSE
            || self.validate_header(frame)?.abs_diff(stamp) > 10
        {
            return Err(PROTOCOL);
        }
        let check = self.checksum(&frame[..16], &frame[HEADER..]);
        if !bool::from(check.as_slice().ct_eq(&frame[16..HEADER])) {
            return Err(PROTOCOL);
        }
        Ok(())
    }

    fn payload<'a>(&self, stamp: u32, frame: &'a mut [u8]) -> Result<&'a [u8]> {
        self.decode(stamp, frame)?;
        let body = cbc::Decryptor::<Aes128>::new((&*self.key).into(), (&*self.iv).into())
            .decrypt_padded_mut::<Pkcs7>(&mut frame[HEADER..])
            .map_err(|_| PROTOCOL)?;
        let end = body.iter().rposition(|v| *v != 0).ok_or(PROTOCOL)?;
        Ok(&body[..=end])
    }

    fn reply(&self, id: u32, stamp: u32, raw: &mut [u8]) -> Result<Vec<Row>> {
        let msg: Reply = serde_json::from_slice(self.payload(stamp, raw)?).map_err(|_| PROTOCOL)?;
        if msg.id != id || msg.error.is_some() {
            return Err(PROTOCOL);
        }
        Ok(msg.result)
    }
}

impl Bus<'_> {
    async fn rpc(&self, method: &'static str, params: Vec<Value>) -> Result<Vec<Row>> {
        timeout(RPC_TIMEOUT, async {
            let mut rand = [0; 4];
            OsRng.try_fill_bytes(&mut rand).map_err(|_| UNAVAILABLE)?;
            let id = 100_000_000 + u32::from_le_bytes(rand) % 900_000_000;
            let elapsed = self.synced.elapsed();
            if elapsed > super::BUDGET {
                return Err(UNAVAILABLE);
            }
            let stamp = self
                .stamp
                .checked_add(elapsed.as_secs() as u32)
                .ok_or(PROTOCOL)?;
            let frame = self
                .peer
                .encode(stamp, &json!({"id":id,"method":method,"params":params}))?;
            if self.socket.send(&frame).await.map_err(|_| UNAVAILABLE)? != frame.len() {
                return Err(UNAVAILABLE);
            }
            let mut buf = Zeroizing::new(vec![0; MAX_RESPONSE + 1]);
            let len = self.socket.recv(&mut buf).await.map_err(|_| UNAVAILABLE)?;
            self.peer.reply(id, stamp, &mut buf[..len])
        })
        .await
        .map_err(|_| Error::Timeout("VRF local response"))?
    }

    pub(super) async fn properties(
        &self,
        did: &str,
        ports: &[(u32, u32)],
    ) -> Result<Map<String, Value>> {
        let params = ports
            .iter()
            .map(|(s, p)| json!({"did":did,"siid":s,"piid":p}))
            .collect();
        let rows = self.rpc("get_properties", params).await?;
        if rows.len() > ports.len()
            || rows
                .iter()
                .any(|r| r.did != did || !ports.contains(&(r.siid, r.piid)))
        {
            return Err(PROTOCOL);
        }
        let mut values = Map::new();
        for &(s, p) in ports {
            let mut found = rows.iter().filter(|r| r.siid == s && r.piid == p);
            if let Some(row) = found.next()
                && found.next().is_none()
                && row.code == 0
                && let Some(value) = row.value.as_ref().filter(|x| valid((s, p), x))
            {
                values.insert(format!("{s}/{p}"), value.clone());
            }
        }
        Ok(values)
    }

    pub(super) async fn set(&self, did: &str, (s, p): (u32, u32), value: &Value) -> Result<i32> {
        let rows = self
            .rpc(
                "set_properties",
                vec![json!({"did":did,"siid":s,"piid":p,"value":value})],
            )
            .await?;
        let [row] = rows.as_slice() else {
            return Err(PROTOCOL);
        };
        if row.did != did || row.siid != s || row.piid != p {
            return Err(PROTOCOL);
        }
        Ok(row.code)
    }
}

#[cfg(test)]
mod tests;
