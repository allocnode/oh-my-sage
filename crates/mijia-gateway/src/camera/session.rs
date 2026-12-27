//! Authenticated LAN session for the 3 Pro pan/tilt controls. Wire format adapted
//! from AlexxIT/go2rtc v1.9.14, pkg/xiaomi/{miss,miss/cs2,crypto}.
//!
//! MIT License
//!
//! Copyright (c) 2022 Alexey Khit
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use std::{
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use chacha20::{
    ChaCha20,
    cipher::{KeyIvInit, StreamCipher, consts::U10},
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::{Instant, interval, sleep_until, timeout, timeout_at},
};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

const DISCOVERY: &str = "摄像机未完成局域网 TCP 握手";
const LOGIN: &str = "摄像机登录未通过";
const FRAME: &str = "摄像机登录响应格式异常";
const UNKNOWN: &str = "校准发送结果不确定，请核对画面，勿自动重发";
const HEADER: usize = 24;
const MAX_FRAME: usize = 4096;
const PING: [u8; 12] = [0, 4, 0x68, 0, 0, 0, 0, 0, 0xf1, 0xe0, 0, 0];
const PONG: [u8; 12] = [0, 4, 0x68, 0, 0, 0, 0, 0, 0xf1, 0xe1, 0, 0];

mod motor;

pub(super) struct Session<S = TcpStream> {
    stream: S,
    key: Zeroizing<[u8; 32]>,
    next_seq: Option<u16>,
}

pub(super) async fn connect(
    ip: Ipv4Addr,
    client_secret: StaticSecret,
    client_public: &str,
    device_public: &str,
    sign: &str,
) -> Result<Session, &'static str> {
    // The caller has already matched this IP to the authorized camera.
    if !ip.is_private() {
        return Err("摄像机地址不在私有局域网范围内");
    }
    let key = session_key(client_secret, client_public, device_public)?;
    let request = login_frame(client_public, sign)?;
    let peer = timeout(Duration::from_secs(5), discover(ip))
        .await
        .map_err(|_| DISCOVERY)??;
    let mut stream = timeout(Duration::from_secs(3), TcpStream::connect(peer))
        .await
        .map_err(|_| DISCOVERY)?
        .map_err(|_| DISCOVERY)?;
    timeout(Duration::from_secs(5), login(&mut stream, &request))
        .await
        .map_err(|_| LOGIN)??;
    Ok(Session {
        stream,
        key,
        next_seq: Some(1),
    })
}

fn session_key(
    secret: StaticSecret,
    client: &str,
    device: &str,
) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut local = [0; 32];
    let mut remote = [0; 32];
    hex::decode_to_slice(client, &mut local).map_err(|_| LOGIN)?;
    hex::decode_to_slice(device, &mut remote).map_err(|_| LOGIN)?;
    if PublicKey::from(&secret).as_bytes() != &local {
        return Err(LOGIN);
    }
    let shared = secret.diffie_hellman(&PublicKey::from(remote));
    if !shared.was_contributory() {
        return Err(LOGIN);
    }
    // NaCl box.Precompute uses HSalsa20 on the X25519 output.
    let mut material = salsa20::hsalsa::<U10>(shared.as_bytes().into(), &Default::default());
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&material);
    material[..].zeroize();
    Ok(key)
}

async fn discover(ip: Ipv4Addr) -> Result<SocketAddr, &'static str> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(|_| DISCOVERY)?;
    let mut peer = SocketAddr::from((ip, 32108));
    let mut request = vec![0xf1, 0x30, 0, 0];
    let mut buf = [0; 1200];
    // Only discovery is repeated. Follow port changes on the same IP only.
    for expected in [0x41, 0x43] {
        let mut tick = interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    socket.send_to(&request, peer).await.map_err(|_| DISCOVERY)?;
                }
                result = socket.recv_from(&mut buf) => {
                    let (n, source) = result.map_err(|_| DISCOVERY)?;
                    if source.ip() != ip || source.port() == 0 || n < 16 || buf[..2] != [0xf1, expected] {
                        continue;
                    }
                    peer = source;
                    if expected == 0x41 {
                        request = buf[..n].to_vec();
                    }
                    break;
                }
            }
        }
    }
    Ok(peer)
}

#[derive(Serialize)]
struct Login<'a> {
    public_key: &'a str,
    sign: &'a str,
    uuid: &'static str,
    support_encrypt: u8,
}

fn login_frame(client: &str, sign: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    if sign.trim().is_empty() || sign.len() > 1024 {
        return Err(LOGIN);
    }
    let mut frame = Zeroizing::new(Vec::with_capacity(MAX_FRAME));
    frame.resize(HEADER, 0);
    serde_json::to_writer(
        &mut *frame,
        &Login {
            public_key: client,
            sign,
            uuid: "",
            support_encrypt: 0,
        },
    )
    .map_err(|_| LOGIN)?;
    if frame.len() > MAX_FRAME {
        return Err(LOGIN);
    }
    Step::Login.header(&mut frame);
    Ok(frame)
}

enum Step {
    Login,
    Motor(u16),
}

impl Step {
    fn header(self, frame: &mut [u8]) {
        // CS2 TCP prefix, DRW channel zero, then a length-prefixed MISS command.
        let (seq, command): (u16, u32) = match self {
            Self::Login => (0, 0x100),
            Self::Motor(seq) => (seq, 0x1001),
        };
        let n = frame.len() as u16;
        frame[..2].copy_from_slice(&(n - 8).to_be_bytes());
        frame[2] = 0x68;
        frame[8..10].copy_from_slice(&[0xf1, 0xd0]);
        frame[10..12].copy_from_slice(&(n - 12).to_be_bytes());
        frame[12] = 0xd1;
        frame[14..16].copy_from_slice(&seq.to_be_bytes());
        frame[16..20].copy_from_slice(&u32::from(n - 20).to_be_bytes());
        frame[20..24].copy_from_slice(&command.to_be_bytes());
    }
}

async fn read_frame(
    stream: &mut (impl AsyncRead + Unpin),
    buf: &mut [u8; MAX_FRAME],
) -> Result<usize, &'static str> {
    let mut prefix = [0; 8];
    stream.read_exact(&mut prefix).await.map_err(|_| FRAME)?;
    let n = usize::from(u16::from_be_bytes([prefix[0], prefix[1]]));
    if prefix[2] != 0x68 || !(4..=MAX_FRAME).contains(&n) {
        return Err(FRAME);
    }
    stream.read_exact(&mut buf[..n]).await.map_err(|_| FRAME)?;
    if buf[0] != 0xf1 || usize::from(u16::from_be_bytes([buf[2], buf[3]])) != n - 4 {
        return Err(FRAME);
    }
    Ok(n)
}

async fn login(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    request: &[u8],
) -> Result<(), &'static str> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        result: &'a str,
    }

    stream.write_all(request).await.map_err(|_| LOGIN)?;
    let mut buf = Zeroizing::new([0; MAX_FRAME]);
    let mut reply = Zeroizing::new(Vec::with_capacity(MAX_FRAME));
    // The login reply may span several DRW frames. Bound both frames and bytes.
    for _ in 0..32 {
        let n = read_frame(stream, &mut buf).await?;
        match buf[1] {
            0xe0 => stream.write_all(&PONG).await.map_err(|_| LOGIN)?,
            0xe1 | 0x43 => continue,
            0xd0 if n >= 8 && buf[4..6] == [0xd1, 0] => {
                if reply.len() + n - 8 > MAX_FRAME {
                    return Err(FRAME);
                }
                reply.extend_from_slice(&buf[8..n]);
                if reply.len() < 4 {
                    continue;
                }
                let len = u32::from_be_bytes(reply[..4].try_into().map_err(|_| FRAME)?) as usize;
                if !(4..=MAX_FRAME - 4).contains(&len) {
                    return Err(FRAME);
                }
                if reply.len() < 4 + len {
                    continue;
                }
                // Some MISS firmware returns the response ID in little endian.
                if reply[4..8] != 0x101_u32.to_be_bytes() && reply[4..8] != 0x101_u32.to_le_bytes()
                {
                    return Err(FRAME);
                }
                let json = &reply[8..4 + len];
                let json = json.strip_suffix(&[0]).unwrap_or(json);
                let auth: Reply<'_> = serde_json::from_slice(json).map_err(|_| FRAME)?;
                if auth.result != "success" {
                    return Err(LOGIN);
                }
                stream.write_all(&PING).await.map_err(|_| LOGIN)?;
                return Ok(());
            }
            _ => return Err(FRAME),
        }
    }
    Err(FRAME)
}

impl<S: AsyncRead + AsyncWrite + Unpin> Session<S> {
    /// Consume the session even on an ambiguous write. Success means sent only.
    pub(super) async fn calibrate(mut self) -> Result<(), &'static str> {
        let seq = self.next_seq.ok_or(UNKNOWN)?;
        send_once(&mut self.stream, &self.key, seq).await
    }

    pub(super) async fn nudge(&mut self, direction: &str) -> Result<(), &'static str> {
        self.tap(direction).await
    }

    pub(super) async fn position(&mut self) -> Result<(i32, i32), &'static str> {
        self.current_position().await
    }
}

async fn send_once(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    key: &[u8; 32],
    seq: u16,
) -> Result<(), &'static str> {
    let frame = motor::Operation::Calibrate.frame(key, seq)?;
    timeout(Duration::from_secs(3), stream.write_all(&frame))
        .await
        .map_err(|_| UNKNOWN)?
        .map_err(|_| UNKNOWN)?;

    // Allow the camera to consume the request before closing. Drain responses
    // without treating them as proof of movement or replaying a failed write.
    let until = Instant::now() + Duration::from_millis(1200);
    let _ = timeout_at(until, async {
        let mut buf = Zeroizing::new([0; MAX_FRAME]);
        while read_frame(stream, &mut buf).await.is_ok() {
            if buf[1] == 0xe0 && stream.write_all(&PONG).await.is_err() {
                break;
            }
        }
    })
    .await;
    sleep_until(until).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nacl_box_interop_and_invalid_peer() {
        // Public NaCl test vectors. None of these values are installation data.
        let mut bytes = [0; 32];
        hex::decode_to_slice(
            "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",
            &mut bytes,
        )
        .unwrap();
        let local = "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
        let peer = "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f";
        let key = session_key(StaticSecret::from(bytes), local, peer).unwrap();
        assert_eq!(
            hex::encode(&key[..]),
            "1b27556473e985d462cd51197a9a46c76009549eac6474f206c4ee0844f68389"
        );
        assert!(session_key(StaticSecret::from(bytes), local, &"00".repeat(32)).is_err());
        assert!(session_key(StaticSecret::from(bytes), peer, local).is_err());
    }

    fn fragment(data: &[u8]) -> Vec<u8> {
        let size = data.len() as u8;
        let mut frame = vec![
            0,
            size + 8,
            0x68,
            0,
            0,
            0,
            0,
            0,
            0xf1,
            0xd0,
            0,
            size + 4,
            0xd1,
            0,
            0,
            0,
        ];
        frame.extend_from_slice(data);
        frame
    }

    fn synthetic_session() -> (Session<tokio::io::DuplexStream>, tokio::io::DuplexStream) {
        let (stream, peer) = tokio::io::duplex(1024);
        (
            Session {
                stream,
                key: Zeroizing::new([7; 32]),
                next_seq: Some(1),
            },
            peer,
        )
    }

    fn motor_reply(json: &[u8], encrypted: bool) -> Vec<u8> {
        let mut data = 0x113_u32.to_be_bytes().to_vec();
        data.extend_from_slice(json);
        if encrypted {
            let mut wrapped = 0x1001_u32.to_le_bytes().to_vec();
            let nonce = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
            wrapped.extend_from_slice(&nonce[4..]);
            ChaCha20::new((&[7; 32]).into(), (&nonce).into()).apply_keystream(&mut data);
            wrapped.extend_from_slice(&data);
            data = wrapped;
        }
        let mut message = (data.len() as u32).to_be_bytes().to_vec();
        message.extend_from_slice(&data);
        message
    }

    fn check_operation(frame: &[u8], seq: u16, op: u8) {
        assert_eq!(frame.len(), 51);
        assert_eq!(frame[14..16], seq.to_be_bytes());
        assert_eq!(frame[20..24], 0x1001_u32.to_be_bytes());
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&frame[24..32]);
        let mut payload = frame[32..].to_vec();
        ChaCha20::new((&[7; 32]).into(), (&nonce).into()).apply_keystream(&mut payload);
        assert_eq!(payload[..4], 0x112_u32.to_be_bytes());
        assert_eq!(&payload[4..], format!(r#"{{"operation":{op}}}"#).as_bytes());
    }

    #[tokio::test(start_paused = true)]
    async fn tap_sends_one_packet_and_drains_reports_before_readback() {
        for (direction, op) in [("left", 1), ("right", 2), ("up", 3), ("down", 4)] {
            let (mut session, mut peer) = synthetic_session();
            let stale = motor_reply(br#"{"ret":0,"angle":3,"elevation":5}"#, false);
            peer.write_all(&fragment(&stale)).await.unwrap();
            let start = Instant::now();
            session.nudge(direction).await.unwrap();
            assert!(start.elapsed() >= Duration::from_secs(1));
            let latest = motor_reply(br#"{"angle":"31","elevation":66,"ret":"0"}"#, true);
            let delayed = motor_reply(br#"{"operation":1,"angle":12,"elevation":6}"#, false);
            peer.write_all(&fragment(&[delayed, latest[..5].to_vec()].concat()))
                .await
                .unwrap();
            peer.write_all(&PING).await.unwrap();
            peer.write_all(&fragment(&latest[5..])).await.unwrap();
            assert_eq!(session.position().await.unwrap(), (31, 66));
            drop(session);
            let mut sent = Vec::new();
            peer.read_to_end(&mut sent).await.unwrap();
            check_operation(&sent[..51], 1, op);
            check_operation(&sent[51..102], 2, 6);
            assert_eq!(&sent[102..], &PONG);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn position_then_calibration_share_one_session_and_advance_sequence() {
        let (mut session, mut peer) = synthetic_session();
        let position = motor_reply(br#"{"angle":50,"elevation":50,"ret":0}"#, true);
        peer.write_all(&fragment(&position)).await.unwrap();
        assert_eq!(session.position().await.unwrap(), (50, 50));
        session.calibrate().await.unwrap();
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        check_operation(&sent[..51], 1, 6);
        check_operation(&sent[51..], 2, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn query_takes_latest_valid_position_in_burst() {
        let (mut session, mut peer) = synthetic_session();
        let stale = motor_reply(br#"{"angle":1,"elevation":1}"#, false);
        let fresh = motor_reply(br#"{"angle":101,"elevation":0}"#, false);
        peer.write_all(&fragment(&[stale, fresh].concat()))
            .await
            .unwrap();
        assert_eq!(session.position().await.unwrap(), (101, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn reject_invalid_coordinates_and_negative_replies() {
        for body in [
            &br#"{"angle":-1,"elevation":101}"#[..],
            br#"{"angle":1,"elevation":102}"#,
            br#"{"angle":null,"elevation":5}"#,
            br#"{"angle":0,"elevation":1,"ret":-5}"#,
            br#"{"angle":true,"elevation":5}"#,
        ] {
            let (mut session, mut peer) = synthetic_session();
            peer.write_all(&fragment(&motor_reply(body, true)))
                .await
                .unwrap();
            assert!(session.position().await.is_err());
            assert!(session.nudge("right").await.is_err());
            drop(session);
            let mut sent = Vec::new();
            peer.read_to_end(&mut sent).await.unwrap();
            check_operation(&sent, 1, 6);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_retry_or_movement_on_invalid_direction_or_query_timeout() {
        let (mut session, mut peer) = synthetic_session();
        assert!(session.nudge("5").await.is_err());
        assert!(session.nudge("stop").await.is_err());
        assert!(session.position().await.is_err());
        assert!(session.nudge("up").await.is_err());
        drop(session);
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        check_operation(&sent, 1, 6);
    }

    #[tokio::test]
    async fn fragmented_login_with_ping_sends_no_operation() {
        let (mut client, mut peer) = tokio::io::duplex(1024);
        let request = login_frame("example", "synthetic").unwrap();
        assert_eq!(&request[12..16], &[0xd1, 0, 0, 0]);
        assert_eq!(&request[20..24], &[0, 0, 1, 0]);
        assert_eq!(
            &request[24..],
            br#"{"public_key":"example","sign":"synthetic","uuid":"","support_encrypt":0}"#
        );
        let reply = b"\x00\x00\x00\x18\x00\x00\x01\x01{\"result\":\"success\"}";
        peer.write_all(&fragment(&reply[..3])).await.unwrap();
        peer.write_all(&PING).await.unwrap();
        peer.write_all(&fragment(&reply[3..])).await.unwrap();
        peer.shutdown().await.unwrap();
        login(&mut client, &request).await.unwrap();
        drop(client);
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        assert_eq!(&sent[..request.len()], &request[..]);
        assert_eq!(&sent[request.len()..], [PONG, PING].concat());
    }

    #[tokio::test]
    async fn reject_denied_or_malformed_login_without_echoing_payload() {
        for (bytes, error) in [
            (
                fragment(b"\0\0\0\x17\0\0\x01\x01{\"result\":\"denied\"}"),
                LOGIN,
            ),
            (
                fragment(b"\0\0\0\x18\0\0\x01\x12{\"result\":\"success\"}"),
                FRAME,
            ),
            (fragment(b"\xff\xff\xff\xff"), FRAME),
            (vec![0, 3, 0x68, 0, 0, 0, 0, 0], FRAME),
        ] {
            let (mut client, mut peer) = tokio::io::duplex(1024);
            peer.write_all(&bytes).await.unwrap();
            peer.shutdown().await.unwrap();
            let request = login_frame("example", "synthetic").unwrap();
            assert_eq!(login(&mut client, &request).await, Err(error));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_encrypted_calibration_and_grace_period_without_ack() {
        let (mut client, mut peer) = tokio::io::duplex(1024);
        let start = Instant::now();
        let key = [7; 32];
        send_once(&mut client, &key, 1).await.unwrap();
        assert!(start.elapsed() >= Duration::from_millis(1200));
        drop(client);
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        assert_eq!(sent.len(), 51);
        assert_eq!(
            &sent[..24],
            &[
                0, 43, 0x68, 0, 0, 0, 0, 0, 0xf1, 0xd0, 0, 39, 0xd1, 0, 0, 1, 0, 0, 0, 31, 0, 0,
                0x10, 1
            ]
        );
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&sent[24..32]);
        ChaCha20::new((&key).into(), (&nonce).into()).apply_keystream(&mut sent[32..]);
        assert_eq!(&sent[32..], b"\x00\x00\x01\x12{\"operation\":5}");
    }

    #[tokio::test(start_paused = true)]
    async fn ambiguous_partial_write_stops_at_deadline() {
        let (mut client, mut peer) = tokio::io::duplex(9);
        assert_eq!(send_once(&mut client, &[7; 32], 1).await, Err(UNKNOWN));
        drop(client);
        let mut sent = Vec::new();
        peer.read_to_end(&mut sent).await.unwrap();
        assert_eq!(sent.len(), 9);
    }
}
