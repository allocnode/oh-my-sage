//! Wire the optional pinned MIPS client into both transports. Loading private
//! settings never starts discovery or subscribes before the server is ready.
use std::{path::Path, sync::Arc};

use mijia_gateway::mips::{Central, read_private};
use mijia_mcp::tools::{Binding, LocalHub, Operations};
use mijia_service::{
    Error,
    language::msg,
    ports::{HubIdentity, Operation},
};
use serde_json::Value;

pub(crate) struct Local(Central);

impl LocalHub for Local {
    fn identity(&self) -> HubIdentity {
        self.0.identity()
    }

    fn is_current(&self, epoch: &str) -> bool {
        self.0.is_current(epoch)
    }
    fn fetch(&self, request: Value) -> Operation<'_, Value> {
        Box::pin(self.0.fetch(request))
    }

    fn set(&self, address: Value, value: Value, epoch: String) -> Operation<'_, Value> {
        Box::pin(async move {
            let address = serde_json::from_value(address)
                .map_err(|_| Error::NotSent("invalid MIPS address"))?;
            self.0.set(address, value, &epoch).await
        })
    }
}

pub(crate) struct Configured {
    pub hub: Arc<Local>,
    bindings: Option<Vec<Binding>>,
}

impl Configured {
    pub fn start(self, operations: Arc<Operations>) {
        self.hub.0.start();
        if let Some(bindings) = self.bindings {
            tokio::spawn(operations.run_bridge(bindings));
        }
    }
}

pub(crate) fn configure(
    env: impl Fn(&str) -> Option<String>,
    pinned: Option<&str>,
) -> Result<Option<Configured>, &'static str> {
    let dir = env("MIJIA_MIPS_IDENTITY_DIR").filter(|v| !v.is_empty());
    let file = env("MIJIA_LOCAL_BRIDGE_FILE").filter(|v| !v.is_empty());
    if dir.is_none() && file.is_none() {
        return Ok(None);
    }
    let Some((dir, trusted)) = dir.zip(pinned.filter(|id| !id.is_empty())) else {
        return Err(msg(
            "本地直连需要 MIJIA_MIPS_IDENTITY_DIR、MIJIA_LIVE_GATEWAY=1、GATEWAY_URL 和 MIJIA_TRUSTED_HUB_DID",
            "MIPS requires MIJIA_MIPS_IDENTITY_DIR, MIJIA_LIVE_GATEWAY=1, GATEWAY_URL and MIJIA_TRUSTED_HUB_DID",
        ));
    };
    let hub = Central::load(Path::new(&dir), trusted).map_err(|_| {
        msg(
            "无法读取安全的 MIPS 目录或 hub.json 与可信中枢不匹配",
            "invalid private MIPS directory or hub.json does not match the trusted gateway",
        )
    })?;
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
    Ok(Some(Configured {
        hub: Arc::new(Local(hub)),
        bindings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Command, parse};
    use serde_json::json;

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
        assert_eq!(local.hub.0.status(), "starting");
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
