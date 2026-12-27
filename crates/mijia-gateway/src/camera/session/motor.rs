//! Only the MI Home direction pad and its position readback. A short tap sends
//! one operation. There is no long-press loop, stop timer, or raw command API.
use super::*;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

const UNCERTAIN: &str = "云台移动结果不确定，请核对画面，勿自动重发";
const UNAVAILABLE: &str = "未收到有效云台坐标";
const INVALID: &str = "摄像机云台响应格式异常";
const DENIED: &str = "摄像机未接受云台操作";
const MOTOR: &[u8] = b"\x00\x00\x01\x12{\"operation\":0}";
const PACKET: usize = HEADER + 8 + MOTOR.len();

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub(super) enum Operation {
    Left = 1,
    Right = 2,
    Up = 3,
    Down = 4,
    Calibrate = 5,
    Read = 6,
}

impl Operation {
    pub(super) fn frame(self, key: &[u8; 32], seq: u16) -> Result<[u8; PACKET], &'static str> {
        let mut frame = [0; PACKET];
        Step::Motor(seq).header(&mut frame);
        let mut nonce = [0; 12];
        OsRng
            .try_fill_bytes(&mut nonce[4..])
            .map_err(|_| "摄像机随机数生成失败")?;
        frame[HEADER..HEADER + 8].copy_from_slice(&nonce[4..]);
        frame[HEADER + 8..].copy_from_slice(MOTOR);
        frame[PACKET - 2] = b'0' + self as u8;
        ChaCha20::new(key.into(), (&nonce).into()).apply_keystream(&mut frame[HEADER + 8..]);
        Ok(frame)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Session<S> {
    pub(super) async fn tap(&mut self, direction: &str) -> Result<(), &'static str> {
        let operation = match direction {
            "left" => Operation::Left,
            "right" => Operation::Right,
            "up" => Operation::Up,
            "down" => Operation::Down,
            _ => return Err("云台方向无效"),
        };
        self.exchange(operation)
            .await
            .map(|_| ())
            .map_err(|_| UNCERTAIN)
    }

    pub(super) async fn current_position(&mut self) -> Result<(i32, i32), &'static str> {
        self.exchange(Operation::Read).await?.ok_or(UNAVAILABLE)
    }

    async fn exchange(&mut self, op: Operation) -> Result<Option<(i32, i32)>, &'static str> {
        // On cancellation, a partial write, or an incomplete response, never
        // reuse the stream or silently repeat a movement.
        let seq = self.next_seq.take().ok_or(UNAVAILABLE)?;
        let frame = op.frame(&self.key, seq)?;
        let result = timeout(Duration::from_secs(4), async {
            self.stream
                .write_all(&frame)
                .await
                .map_err(|_| UNAVAILABLE)?;
            receive(&mut self.stream, &self.key, op).await
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        self.next_seq = seq.checked_add(1);
        Ok(result)
    }
}

async fn receive(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    key: &[u8; 32],
    op: Operation,
) -> Result<Option<(i32, i32)>, &'static str> {
    // Some firmware emits unsolicited motor positions during a movement.
    // Drain these for a second before allowing the next read. For a query,
    // keep the latest valid sample in a short burst, not the first one.
    let reading = op == Operation::Read;
    let mut until = Instant::now() + Duration::from_secs(if reading { 3 } else { 1 });
    let mut stream = BufReader::new(stream);
    let mut buf = Zeroizing::new([0; MAX_FRAME]);
    let mut pending = Zeroizing::new(Vec::with_capacity(MAX_FRAME * 2));
    let mut latest = None;
    for _ in 0..64 {
        // fill_buf is cancellation safe. Never time out halfway through a TCP
        // frame and start the next exchange in the middle of it.
        match timeout_at(until, stream.fill_buf()).await {
            Err(_) if pending.is_empty() && (!reading || latest.is_some()) => return Ok(latest),
            Err(_) | Ok(Err(_)) => return Err(UNAVAILABLE),
            Ok(Ok([])) if pending.is_empty() && latest.is_some() => return Ok(latest),
            Ok(Ok([])) => return Err(UNAVAILABLE),
            Ok(Ok(_)) => {}
        }
        let n = read_frame(&mut stream, &mut buf)
            .await
            .map_err(|_| INVALID)?;
        match buf[1] {
            0xe0 => stream.write_all(&PONG).await.map_err(|_| UNAVAILABLE)?,
            0xe1 | 0x43 => continue,
            0xd0 if n >= 8 && buf[4..6] == [0xd1, 0] => {
                pending.extend_from_slice(&buf[8..n]);
                while pending.len() >= 4 {
                    let len =
                        u32::from_be_bytes(pending[..4].try_into().map_err(|_| INVALID)?) as usize;
                    if !(4..=MAX_FRAME - 4).contains(&len) {
                        return Err(INVALID);
                    }
                    if pending.len() < 4 + len {
                        break;
                    }
                    if let Some(point) = sample(&mut pending[4..4 + len], key, op)? {
                        latest = Some(point);
                        until = Instant::now() + Duration::from_millis(120);
                    }
                    pending.drain(..4 + len);
                }
            }
            _ => return Err(INVALID),
        }
    }
    Err(UNAVAILABLE)
}

fn sample(
    mut data: &mut [u8],
    key: &[u8; 32],
    op: Operation,
) -> Result<Option<(i32, i32)>, &'static str> {
    if data.starts_with(&0x1001_u32.to_be_bytes()) || data.starts_with(&0x1001_u32.to_le_bytes()) {
        if data.len() < 16 {
            return Err(INVALID);
        }
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&data[4..12]);
        data = &mut data[12..];
        ChaCha20::new(key.into(), (&nonce).into()).apply_keystream(data);
    }
    if !data.starts_with(&0x113_u32.to_be_bytes()) && !data.starts_with(&0x113_u32.to_le_bytes()) {
        return Ok(None);
    }
    let body = &data[4..];
    let json: Value =
        serde_json::from_slice(body.strip_suffix(&[0]).unwrap_or(body)).map_err(|_| INVALID)?;
    if let Some(reported) = json.get("operation")
        && integer(reported)? != op as i32
    {
        return Ok(None);
    }
    if let Some(ret) = json.get("ret")
        && integer(ret)? < 0
    {
        return Err(DENIED);
    }
    if op != Operation::Read {
        return Ok(None);
    }
    let x = integer(&json["angle"])?;
    let y = integer(&json["elevation"])?;
    // Firmware reports normalized axes, not physical degrees. As in MI Home,
    // tolerate a zero readback at a mechanical limit.
    if !(0..=101).contains(&x) || !(0..=101).contains(&y) {
        return Err(INVALID);
    }
    Ok(Some((x, y)))
}

fn integer(value: &Value) -> Result<i32, &'static str> {
    match value {
        Value::String(raw) => raw.parse().map_err(|_| INVALID),
        _ => value
            .as_i64()
            .and_then(|n| n.try_into().ok())
            .ok_or(INVALID),
    }
}
