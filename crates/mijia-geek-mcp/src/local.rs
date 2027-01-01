//! One pinned reader per server. Never queue controls for reconnect or retry
//! a failed command on another transport. The existing Geek bridge retains its
//! own reviewed bindings and cannot dispatch generic controls.
use std::{path::Path, sync::Arc};

use mijia_gateway::{
    camera::presets,
    mips::{Central, read_private},
    vrf::Vrf,
};
use mijia_mcp::tools::{Binding, LocalHub, Operations};
use mijia_service::{
    Error,
    control::{Address, Command, climate::VrfRoster},
    language::msg,
    ports::{HubIdentity, Operation},
    telemetry::Reader,
};
use serde_json::{Value, json};

pub(crate) struct Local {
    identity: HubIdentity,
    mips: Option<Central>,
    vrf: Option<Vrf>,
    controls: bool,
}

const NO_HUB: Error = Error::Unavailable("native MIPS disabled");
const DISABLED: Error = Error::NotSent("local control disabled or not granted");

fn child(address: &Address) -> bool {
    let (Address::Property { did, .. } | Address::Action { did, .. }) = address;
    did.starts_with("proxy.")
}

impl Local {
    pub async fn presets(
        &self,
        did: &str,
        model: &str,
        op: &str,
        args: &Value,
    ) -> Result<Value, &'static str> {
        let hub = self.mips.as_ref().ok_or("native MIPS disabled")?;
        presets::access_bound(hub, did, model, op, args, self.controls).await
    }
}

impl LocalHub for Local {
    fn identity(&self) -> HubIdentity {
        self.identity
    }

    fn is_current(&self, epoch: &str) -> bool {
        self.mips.as_ref().is_some_and(|hub| hub.is_current(epoch))
    }
    fn fetch(&self, request: Value) -> Operation<'_, Value> {
        Box::pin(async move { self.mips.as_ref().ok_or(NO_HUB)?.fetch(request).await })
    }

    fn set(&self, address: Value, value: Value, epoch: String) -> Operation<'_, Value> {
        Box::pin(async move {
            let address = serde_json::from_value(address)
                .map_err(|_| Error::NotSent("invalid MIPS address"))?;
            self.mips
                .as_ref()
                .ok_or(DISABLED)?
                .set(address, value, &epoch)
                .await
        })
    }
}

impl Reader for Local {
    fn start_native(&self) {
        if let Some(hub) = &self.mips {
            hub.start();
        }
    }
    fn native_hub(&self) -> bool {
        self.mips.is_some()
    }
    fn identity(&self) -> HubIdentity {
        self.identity
    }
    fn native_vrf(&self) -> Option<VrfRoster> {
        self.vrf.as_ref()?.native_vrf()
    }
    fn allows(&self, address: &Address) -> bool {
        self.controls
            && if child(address) {
                self.vrf.as_ref().is_some_and(|bus| bus.allows(address))
            } else {
                self.mips.as_ref().is_some_and(|hub| hub.allows(address))
            }
    }
    fn control_vrf(&self, command: Command, before: Value) -> Operation<'_, Value> {
        match &self.vrf {
            Some(bus) if self.controls => bus.control_vrf(command, before),
            _ => Box::pin(async { Err(DISABLED) }),
        }
    }
    fn control(&self, command: Command) -> Operation<'_, Value> {
        Box::pin(async move {
            let address = command.address();
            if !self.allows(address) {
                return Err(DISABLED);
            }
            if child(address) {
                self.vrf.as_ref().ok_or(DISABLED)?.control(command).await
            } else {
                self.mips.as_ref().ok_or(DISABLED)?.control(command).await
            }
        })
    }
    fn fetch(&self, request: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            match request["op"].as_str() {
                Some("vrf_read") => {
                    self.vrf
                        .as_ref()
                        .ok_or(Error::Unavailable("native VRF disabled"))?
                        .fetch(request)
                        .await
                }
                Some("routes") => {
                    // An unavailable MIPS route must not hide a paired VRF gateway.
                    let mut reply = if self.mips.is_some() {
                        LocalHub::fetch(self,request).await.unwrap_or_else(|_|json!({"providerError":true,"connected":false,"devices":[],"subscriptions":0}))
                    } else {
                        json!({"connected":false,"devices":[],"subscriptions":0})
                    };
                    if let Some(mips) = &self.mips {
                        reply["nativeHub"] = mips.route_info(&reply);
                    }
                    reply["hubTransport"] = json!(if self.mips.is_some() {
                        "native_mips"
                    } else {
                        "disabled"
                    });
                    reply["vrfTransport"] = json!(if self.vrf.is_some() {
                        "native_miio"
                    } else {
                        "disabled"
                    });
                    reply["haAdapterConfigured"] = json!(false);
                    Ok(reply)
                }
                _ => LocalHub::fetch(self, request).await,
            }
        })
    }
}

pub(crate) struct Configured {
    pub hub: Arc<Local>,
    pub reader: Arc<dyn Reader>,
    bindings: Option<Vec<Binding>>,
    pub automation: Option<(String, String)>,
}

impl Configured {
    pub fn start(self, operations: Arc<Operations>) {
        if self.automation.is_some() {
            tokio::spawn(operations.clone().watch_automation());
        }
        tokio::spawn(operations.clone().watch_properties());
        if let Some(bindings) = self.bindings {
            tokio::spawn(operations.run_bridge(bindings));
        }
    }
}

pub(crate) fn control_enabled(env: &impl Fn(&str) -> Option<String>) -> Result<bool, &'static str> {
    match env("MIJIA_LOCAL_CONTROL").as_deref() {
        Some("1") => Ok(true),
        None | Some("" | "0") => Ok(false),
        _ => Err(msg(
            "MIJIA_LOCAL_CONTROL 仅支持 0 或 1",
            "MIJIA_LOCAL_CONTROL must be 0 or 1",
        )),
    }
}

pub(crate) fn configure(
    env: impl Fn(&str) -> Option<String>,
    pinned: Option<&str>,
) -> Result<Option<Configured>, &'static str> {
    let dir = env("MIJIA_MIPS_IDENTITY_DIR").filter(|v| !v.is_empty());
    let file = env("MIJIA_LOCAL_BRIDGE_FILE").filter(|v| !v.is_empty());
    let vrf = env("MIJIA_VRF_FILE").filter(|v| !v.is_empty());
    let controls = control_enabled(&env)?;
    if dir.is_none() && file.is_none() && vrf.is_none() {
        return Ok(None);
    }
    let trusted = pinned.filter(|id| !id.is_empty()).ok_or_else(|| {
        msg(
            "本地直连需要 MIJIA_LIVE_GATEWAY=1、GATEWAY_URL 和 MIJIA_TRUSTED_HUB_DID",
            "Local access requires MIJIA_LIVE_GATEWAY=1, GATEWAY_URL and MIJIA_TRUSTED_HUB_DID",
        )
    })?;
    if dir.is_none() && file.is_some() {
        return Err(msg(
            "极客桥接需要 MIJIA_MIPS_IDENTITY_DIR",
            "The Geek bridge requires MIJIA_MIPS_IDENTITY_DIR",
        ));
    }
    let renew = env("MIJIA_MIPS_AUTO_RENEW").as_deref() == Some("1");
    let mips = dir
        .map(|dir| {
            Central::load(Path::new(&dir), trusted).map(|hub| hub.with_auto_renew(renew)).map_err(|_| {
                msg(
                    "无法读取安全的 MIPS 目录或 hub.json 与可信中枢不匹配",
                    "invalid private MIPS directory or hub.json does not match the trusted gateway",
                )
            })
        })
        .transpose()?;
    let vrf = vrf
        .map(|path| {
            let invalid = msg(
                "MIJIA_VRF_FILE 权限、设备列表或中枢绑定无效",
                "invalid MIJIA_VRF_FILE permissions, device list or gateway binding",
            );
            let data = read_private(Path::new(&path)).map_err(|_| invalid)?;
            Vrf::new(&data, trusted).map_err(|_| invalid)
        })
        .transpose()?;
    let identity = mips
        .as_ref()
        .map(Central::identity)
        .or_else(|| vrf.as_ref().map(Reader::identity))
        .ok_or("missing native transport")?;
    if vrf.as_ref().is_some_and(|bus| bus.identity() != identity) {
        return Err("local gateway mismatch");
    }
    let bindings = file
        .map(|path| {
            let invalid = msg(
                "MIJIA_LOCAL_BRIDGE_FILE 文件权限、绑定内容或中枢无效",
                "invalid MIJIA_LOCAL_BRIDGE_FILE permissions, bindings or gateway",
            );
            let raw = read_private(Path::new(&path)).map_err(|_| invalid)?;
            let list = serde_json::from_slice::<Vec<Binding>>(&raw).map_err(|_| invalid)?;
            Binding::validate_all(&list, trusted).map_err(|_| invalid)?;
            Ok::<_, &'static str>(list)
        })
        .transpose()?;
    let hub = Arc::new(Local {
        identity,
        mips,
        vrf,
        controls,
    });
    Ok(Some(Configured {
        reader: hub.clone(),
        hub,
        bindings,
        automation: env("MIJIA_AUTOMATION_FILE")
            .filter(|p| !p.is_empty())
            .map(|p| (p, trusted.to_owned())),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Command, parse};
    use serde_json::json;

    #[tokio::test]
    async fn native_vrf_is_pinned_and_has_no_implicit_write_or_mips_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("vrf.json");
        let cfg = json!({"hub_did":"42","parent":"123","host":"192.168.1.9","token":"11".repeat(16),
            "units":[{"did":"proxy.123.1","name":"West","roomName":"Room"}],
            "controls":[{"did":"proxy.123.1","siid":2,"piid":4}]});
        std::fs::write(&file, cfg.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let config = |pin, mode: &str| {
            configure(
                |key| match key {
                    "MIJIA_VRF_FILE" => Some(file.to_str().unwrap().to_owned()),
                    "MIJIA_LOCAL_CONTROL" => Some(mode.to_owned()),
                    _ => None,
                },
                pin,
            )
        };
        assert!(config(None, "1").is_err());
        assert!(config(Some("41"), "1").is_err());
        assert!(config(Some("42"), "yes").is_err());
        let address = |piid| Address::Property {
            did: "proxy.123.1".into(),
            siid: 2,
            piid,
        };
        for mode in ["", "0", "1"] {
            let local = config(Some("42"), mode).unwrap().unwrap();
            let reader = local.reader;
            assert!(!reader.native_hub());
            assert_eq!(reader.native_vrf().unwrap().parent, "123");
            assert_eq!(reader.allows(&address(4)), mode == "1");
            assert!(!reader.allows(&address(1)));
            assert!(
                reader
                    .fetch(json!({"op":"vrf_read","did":"proxy.123.2"}))
                    .await
                    .is_err()
            );
            assert!(reader.fetch(json!({"op":"signals"})).await.is_err());
            let routes = reader.fetch(json!({"op":"routes"})).await.unwrap();
            assert_eq!(routes["hubTransport"], "disabled");
            assert_eq!(routes["vrfTransport"], "native_miio");
            assert!(
                local
                    .hub
                    .presets("1", "xiaomi.camera.pc02", "list", &json!({}))
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn local_client_and_bridge_require_matching_explicit_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let hub = root.join("hub.json");
        let file = root.join("bridge.json");
        let preset = json!({"hub":"12345","did":"lamp","urn":"test","graph":"g",
            "hash":"abcdef0123456789","variable":"request","siid":2,"piid":1,"value":true});
        let write = |cfg: &Value| std::fs::write(&file, cfg.to_string()).unwrap();
        std::fs::write(
            &hub,
            json!({"interface":"10.0.0.1","host":"10.0.0.2","port":8883,
            "group_id":"0101010101010101","hub_did":"12345","server_cert_sha256":"11".repeat(32),
            "controls":[{"did":"lamp","siid":2,"piid":1}]})
            .to_string(),
        )
        .unwrap();
        write(&json!([preset]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
            for path in [&file, &hub] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let env = |key: &str| match key {
            "MIJIA_LIVE_GATEWAY" => Some("1".to_owned()),
            "GATEWAY_URL" => Some("10.0.0.2".to_owned()),
            "MIJIA_TRUSTED_HUB_DID" => Some("12345".to_owned()),
            "MIJIA_MIPS_IDENTITY_DIR" => Some(root.to_str().unwrap().to_owned()),
            "MIJIA_LOCAL_BRIDGE_FILE" => Some(file.to_str().unwrap().to_owned()),
            _ => None,
        };
        for missing in [
            "MIJIA_LIVE_GATEWAY",
            "GATEWAY_URL",
            "MIJIA_TRUSTED_HUB_DID",
            "MIJIA_MIPS_IDENTITY_DIR",
        ] {
            assert!(parse(&[], |key| env(key).filter(|_| key != missing)).is_err());
        }
        let Command::Stdio(gateway) = parse(&[], env).unwrap() else {
            panic!()
        };
        let local = gateway.local.unwrap();
        assert_eq!(local.bindings.unwrap().len(), 1);
        assert_eq!(local.hub.mips.as_ref().unwrap().status(), "starting");
        let Command::Http(_, gateway) = parse(&["--http".into()], |key| {
            env(key).filter(|_| key != "MIJIA_LOCAL_BRIDGE_FILE")
        })
        .unwrap() else {
            panic!()
        };
        assert!(gateway.local.unwrap().bindings.is_none());
        let mut other = preset.clone();
        other["hub"] = json!("67890");
        write(&json!([other]));
        assert!(parse(&[], env).is_err());
        write(&json!({}));
        assert!(parse(&[], env).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write(&json!([preset]));
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(parse(&[], env).is_err());
        }
    }
}
