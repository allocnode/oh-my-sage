//! Optional, on-demand camera controls. The MIPS preset path never opens a camera session.
use crate::bootstrap::local::{Local, control_enabled};
use mijia_gateway::camera;
use mijia_service::{
    Error, Result,
    commit::camera::{CalibrationPort, Camera, MODEL, Status},
    ports::Operation,
    telemetry::Reader,
};
use mijia_state::FileState;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

pub struct Settings {
    primary: String,
    path: Option<PathBuf>,
    controls: bool,
    peers: Vec<(String, String)>,
}
struct DirectCamera {
    settings: Settings,
    state: FileState,
    local: Option<Arc<Local>>,
}

pub fn configured(
    env: impl Fn(&str) -> Option<String>,
    trusted: Option<&str>,
) -> std::result::Result<Option<Settings>, &'static str> {
    let get = |k: &str| env(k).filter(|v| !v.is_empty());
    let did = get("MIJIA_CAMERA_DID");
    let file = get("MIJIA_CAMERA_FILE");
    let peers = get("MIJIA_CAMERA_PEERS");
    if did.is_none() && file.is_none() && peers.is_none() {
        return Ok(None);
    }
    if trusted.is_none_or(str::is_empty) {
        return Err("camera requires a trusted gateway");
    }
    let primary = did.ok_or("MIJIA_CAMERA_DID required")?;
    if file
        .as_ref()
        .is_some_and(|s| !std::path::Path::new(s).is_absolute() || s.chars().any(char::is_control))
    {
        return Err("MIJIA_CAMERA_FILE must be an absolute path");
    }
    let peers = peers
        .as_deref()
        .map(serde_json::from_str::<Vec<(String, String)>>)
        .transpose()
        .map_err(|_| "invalid MIJIA_CAMERA_PEERS")?
        .unwrap_or_default();
    Ok(Some(Settings {
        primary,
        path: file.map(PathBuf::from),
        controls: control_enabled(&env)?,
        peers,
    }))
}
impl Settings {
    pub fn build(self, state: FileState, local: Option<Arc<Local>>) -> Result<Camera> {
        if self.path.is_none() && !local.as_ref().is_some_and(|l| l.native_hub()) {
            return Err(Error::Unavailable(
                "camera requires MIPS or MIJIA_CAMERA_FILE",
            ));
        }
        let peers = self.peers.clone();
        Camera::new(
            self.primary.clone(),
            Box::new(DirectCamera {
                settings: self,
                local,
                state,
            }),
        )?
        .with_peers(peers)
    }
}
impl DirectCamera {
    fn allow(&self, execute: bool) -> Result<()> {
        if execute && !self.settings.controls {
            return Err(Error::Unavailable("MIJIA_LOCAL_CONTROL disabled"));
        }
        Ok(())
    }
    async fn credentials(&self) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let path = self
            .settings
            .path
            .clone()
            .ok_or(Error::Unavailable("MIJIA_CAMERA_FILE required"))?;
        tokio::task::spawn_blocking(move || crate::account::read(&path))
            .await
            .map_err(|_| Error::Storage("camera credential reader stopped"))?
    }
}
fn coordinates((angle, elevation): (i32, i32)) -> Value {
    json!({"angle":angle,"elevation":elevation})
}

impl CalibrationPort for DirectCamera {
    fn calibration_allowed(&self) -> bool {
        self.settings.controls
    }
    fn control<'a>(&'a self, did: &'a str, args: &'a Value) -> Operation<'a, Value> {
        Box::pin(async move {
            let op = args["op"]
                .as_str()
                .ok_or(Error::Invalid("camera operation"))?;
            self.allow(args["execute"] == true)?;
            let cfg = &self.settings;
            let model = if did == cfg.primary {
                MODEL
            } else {
                cfg.peers
                    .iter()
                    .find(|(id, _)| id == did)
                    .map(|(_, m)| m.as_str())
                    .ok_or(Error::Invalid("unbound camera"))?
            };
            if matches!(op, "list" | "goto" | "add" | "update" | "delete") {
                return self
                    .local
                    .as_ref()
                    .ok_or(Error::Unavailable("local MIPS required"))?
                    .presets(did, model, op, args)
                    .await
                    .map_err(Error::Unavailable);
            }
            let data = self.credentials().await?;
            if op == "position" {
                let mut session = camera::connect_bound(&data, &cfg.primary, did, model)
                    .await
                    .map_err(Error::Unavailable)?;
                drop(data);
                let pos = session.position().await.map_err(Error::Unavailable)?;
                return Ok(json!({"status":"ok","position":coordinates(pos)}));
            }
            camera::validate(&data, did).map_err(Error::Unavailable)?;
            let direction = args["direction"]
                .as_str()
                .filter(|d| matches!(*d, "left" | "right" | "up" | "down"))
                .ok_or(Error::Invalid("direction"))?;
            if op != "nudge" {
                return Err(Error::Invalid("camera operation"));
            }
            if args["execute"] != true {
                let mut preview = json!({"status":"preview","direction":direction,"message":"仅预检。执行时只点动一次，不改常看位。"});
                if !cfg.controls {
                    preview["authorized"] = json!(false);
                    preview["reason"] = json!("not_authorized");
                }
                return Ok(preview);
            }
            let mut session = camera::connect(&data, did)
                .await
                .map_err(Error::Unavailable)?;
            drop(data);
            if session.nudge(direction).await.is_err() {
                return Ok(
                    json!({"status":"unknown","direction":direction,"message":"点动结果不确定，先看画面，不自动重发。"}),
                );
            }
            let mut result = json!({"status":"sent","direction":direction});
            if let Ok(current) = session.position().await {
                result["position"] = coordinates(current);
            }
            Ok(result)
        })
    }

    fn request<'a>(&'a self, did: &'a str, execute: bool) -> Operation<'a, Status> {
        Box::pin(async move {
            self.allow(execute)?;
            if !self.state.calibration_ready().await? {
                return Ok(Status::Cooldown);
            }
            let data = self.credentials().await?;
            if !execute {
                camera::validate(&data, did).map_err(Error::Unavailable)?;
                return Ok(Status::Ready);
            }
            let session = camera::connect(&data, did)
                .await
                .map_err(Error::Unavailable)?;
            drop(data);
            if !self.state.reserve_calibration().await? {
                return Ok(Status::Cooldown);
            }
            Ok(match session.calibrate().await {
                Ok(()) => Status::Sent,
                Err(_) => Status::Unknown,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camera_requires_bound_identity_and_explicit_valid_settings() {
        assert!(configured(|_| None, None).unwrap().is_none());
        let env = |k: &str| (k == "MIJIA_CAMERA_DID").then(|| "123".to_owned());
        assert!(configured(env, None).is_err());
        let settings = configured(env, Some("test")).unwrap().unwrap();
        assert!(!settings.controls);
        assert!(settings.path.is_none());
        for (key, val) in [
            ("MIJIA_CAMERA_FILE", "relative.json"),
            ("MIJIA_CAMERA_PEERS", "wrong"),
            ("MIJIA_LOCAL_CONTROL", "yes"),
        ] {
            assert!(
                configured(
                    |k| if k == key { Some(val.into()) } else { env(k) },
                    Some("test")
                )
                .is_err()
            );
        }
    }
    #[tokio::test]
    async fn disabled_writes_stop_before_opening_any_private_file() {
        let camera = DirectCamera {
            settings: Settings {
                primary: "42".into(),
                controls: false,
                peers: vec![],
                path: None,
            },
            state: FileState::new(PathBuf::new()),
            local: None,
        };
        assert!(matches!(
            camera.request("42", true).await,
            Err(Error::Unavailable("MIJIA_LOCAL_CONTROL disabled"))
        ));
        for op in ["goto", "nudge", "update", "add", "delete"] {
            assert!(matches!(
                camera.control("42", &json!({"op":op,"execute":true})).await,
                Err(Error::Unavailable("MIJIA_LOCAL_CONTROL disabled"))
            ));
        }
        assert!(matches!(
            camera.control("42", &json!({"op":"list"})).await,
            Err(Error::Unavailable("local MIPS required"))
        ));
    }
}
