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

pub struct Schedule {
    pub graph: mijia_mcp::tools::GraphId,
    pub hour: u8,
    pub minute: u8,
    pub extra: Option<(u8, u8)>,
}

fn schedule(
    env: &impl Fn(&str) -> Option<String>,
) -> std::result::Result<Option<Schedule>, &'static str> {
    const INVALID: &str =
        "MIJIA_CAMERA_CALIBRATION requires graph_id@HH:MM in UTC+8 and a configured camera";
    let Some(value) = env("MIJIA_CAMERA_CALIBRATION").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let (graph, hm) = value.split_once('@').ok_or(INVALID)?;
    let graph = graph.parse().map_err(|_| INVALID)?;
    let (hm, extra) = hm.split_once(',').map_or((hm, None), |(a, b)| (a, Some(b)));
    let parse_time = |hm: &str| -> std::result::Result<(u8, u8), &'static str> {
        let (h, m) = hm.split_once(':').ok_or(INVALID)?;
        if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit()) {
            return Err(INVALID);
        }
        let hour = h.parse::<u8>().map_err(|_| INVALID)?;
        let minute = m.parse::<u8>().map_err(|_| INVALID)?;
        if hour > 23 || minute > 59 {
            return Err(INVALID);
        }
        Ok((hour, minute))
    };
    let (hour, minute) = parse_time(hm)?;
    let extra = extra.map(parse_time).transpose()?;
    if extra == Some((hour, minute)) {
        return Err(INVALID);
    }
    Ok(Some(Schedule {
        extra,
        graph,
        hour,
        minute,
    }))
}

pub struct Settings {
    pub schedule: Option<Schedule>,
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
    let schedule = schedule(&env)?;
    let file = get("MIJIA_CAMERA_FILE").or_else(|| get("MIJIA_CAMERA_CREDENTIALS"));
    if schedule.is_some() && (file.is_none() || !control_enabled(&env)?) {
        return Err("Scheduled calibration requires camera credentials and MIJIA_LOCAL_CONTROL=1");
    }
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
        schedule,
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
    fn strict_schedule() {
        assert!(schedule(&|_| None).unwrap().is_none());
        assert_eq!(
            schedule(&|_| Some("demo@04:10,16:10".into()))
                .unwrap()
                .unwrap()
                .extra,
            Some((16, 10))
        );
        let entry = schedule(&|_| Some("graph_demo@04:10".into()))
            .unwrap()
            .unwrap();
        assert_eq!(
            (entry.graph.as_str(), entry.hour, entry.minute),
            ("graph_demo", 4, 10)
        );
        for input in [
            "@04:10",
            "demo@24:00",
            "demo@04:60",
            "demo@4:5",
            "demo@04:10:00",
            "demo@04:10@05:15",
        ] {
            assert!(schedule(&|_| Some(input.to_string())).is_err());
        }
    }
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
                schedule: None,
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
