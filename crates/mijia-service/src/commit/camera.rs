//! One primary camera and optional individually configured peers. Calibration has no readable postcondition
//! on the hub, so it must not enter graph recovery or replay.
use super::{Coordinator, active_identity};
use crate::{Error, Result, inventory::READ_TIMEOUT, ports::Operation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use tokio::time::{Instant, timeout_at};

pub const MODEL: &str = "chuangmi.camera.061a01";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ready,
    Sent,
    Rejected,
    Unknown,
    Cooldown,
}

/// Only return an error for a definite failure before dispatch. A lost
/// response after attempting a write is Status::Unknown.
pub trait CalibrationPort: Send + Sync {
    fn calibration_allowed(&self) -> bool {
        true
    }
    fn control<'a>(&'a self, _did: &'a str, _args: &'a Value) -> Operation<'a, Value> {
        Box::pin(async { Err(Error::Unavailable("camera controls disabled")) })
    }
    fn request<'a>(&'a self, did: &'a str, execute: bool) -> Operation<'a, Status>;
}

pub struct Camera {
    did: String,
    port: Box<dyn CalibrationPort>,
    peers: Vec<(String, String)>,
}

impl Camera {
    pub fn did(&self) -> &str {
        &self.did
    }

    pub fn new(did: String, port: Box<dyn CalibrationPort>) -> Result<Self> {
        // The local camera session binds exactly one canonical decimal DID.
        if !did
            .parse::<u64>()
            .is_ok_and(|id| id != 0 && id.to_string() == did)
        {
            return Err(Error::Invalid("MIJIA_CAMERA_DID"));
        }
        Ok(Self {
            did,
            port,
            peers: Vec::new(),
        })
    }

    pub fn with_peers(mut self, peers: Vec<(String, String)>) -> Result<Self> {
        for (i, (did, model)) in peers.iter().enumerate() {
            if !matches!(
                model.as_str(),
                "xiaomi.camera.083ac1" | "xiaomi.camera.pc02"
            ) || !did
                .parse::<u64>()
                .is_ok_and(|n| n > 0 && n.to_string() == *did)
                || did == self.did()
                || peers[..i].iter().any(|(d, _)| d == did)
            {
                return Err(Error::Invalid("camera peer"));
            }
        }
        self.peers = peers;
        Ok(self)
    }

    pub fn model(&self, did: &str) -> Option<&str> {
        if did == self.did() {
            return Some(MODEL);
        }
        self.peers
            .iter()
            .find(|(id, _)| id == did)
            .map(|(_, model)| model.as_str())
    }
}

impl Coordinator {
    async fn prepare_camera(
        &self,
        camera: &Camera,
        did: &str,
        execute: bool,
    ) -> Result<(tokio::sync::MutexGuard<'_, ()>, Instant)> {
        let model = camera
            .model(did)
            .ok_or(Error::Invalid("仅允许指定摄像机的完整 DID"))?;
        let guard = self
            .connections
            .writer()
            .try_lock()
            .map_err(|_| Error::Busy("hub write"))?;
        let verify = || {
            let hub = self.hub()?;
            if execute {
                active_identity(hub)?;
            } else if !hub.is_connected() {
                return Err(Error::Disconnected);
            }
            Ok(())
        };
        verify()?;
        // A successful fresh read also proves the authenticated hub responds.
        let deadline = Instant::now() + READ_TIMEOUT;
        let devices = timeout_at(deadline, self.inventory.refresh_devices())
            .await
            .map_err(|_| Error::Timeout("刷新网关设备清单"))??;
        let device = devices
            .get(did)
            .ok_or(Error::Unavailable("当前网关没有指定摄像机"))?;
        if device["model"] != model
            || device
                .get("did")
                .is_some_and(|id| id != did && !id.as_u64().is_some_and(|n| n.to_string() == did))
        {
            return Err(Error::Conflict("摄像机型号或设备标识不匹配"));
        }
        if device["online"] != true {
            return Err(Error::Unavailable("无法确认摄像机在线"));
        }
        verify()?;
        if Instant::now() >= deadline {
            return Err(Error::Timeout("核对摄像机状态"));
        }
        Ok((guard, deadline))
    }

    pub async fn camera_control(&self, camera: &Camera, did: &str, args: &Value) -> Result<Value> {
        let execute = args["execute"] == true;
        if did != camera.did() && matches!(args["op"].as_str(), Some("nudge")) {
            return Err(Error::Invalid("此操作只支持绑定的 3 Pro"));
        }
        match args["op"].as_str() {
            Some("list" | "position") if !execute => {}
            Some("nudge" | "add" | "goto" | "update" | "delete") => {}
            _ => return Err(Error::Invalid("camera operation")),
        }
        let (_guard, deadline) = self.prepare_camera(camera, did, execute).await?;
        match timeout_at(deadline, camera.port.control(did, args)).await {
            Ok(v) => v,
            Err(_) if execute => Ok(
                json!({"status":"unknown","message":"可能已执行，请核对实际画面或常看位，勿自动重发。"}),
            ),
            Err(_) => Err(Error::Timeout("camera query")),
        }
    }

    pub async fn calibrate_camera(
        &self,
        camera: &Camera,
        did: &str,
        execute: bool,
    ) -> Result<Value> {
        if did != camera.did() {
            return Err(Error::Invalid("云台校准直连仅支持绑定的 3 Pro"));
        }
        let (_guard, deadline) = self.prepare_camera(camera, did, execute).await?;
        let request = camera.port.request(did, execute);
        let status = match timeout_at(deadline, request).await {
            Ok(reply) => reply?,
            Err(_) if execute => Status::Unknown,
            Err(_) => return Err(Error::Timeout("摄像机预检")),
        };
        let status = match (execute, status) {
            (true, Status::Ready) => Status::Unknown,
            (false, Status::Sent) => return Err(Error::Protocol("摄像机预检响应无效")),
            _ => status,
        };
        let message = match status {
            Status::Ready => "设备和凭据预检通过，未连接摄像机，也未发送校准指令。",
            Status::Sent => "校准指令已下发，请查看实时画面确认云台是否到位。",
            Status::Rejected => "摄像机通道拒绝了请求。",
            Status::Cooldown => "摄像机正在冷却，本次未发送校准指令。",
            Status::Unknown if execute => "校准结果未知，请查看实时画面确认，切勿自动重试。",
            Status::Unknown => "预检结果未知，未发送校准指令。",
        };
        if !execute && !camera.port.calibration_allowed() {
            return Ok(
                json!({"status":status,"message":"未授权云台校准，未发送指令。","authorized":false,"reason":"not_authorized"}),
            );
        }
        Ok(json!({"status":status, "message":message}))
    }
}
