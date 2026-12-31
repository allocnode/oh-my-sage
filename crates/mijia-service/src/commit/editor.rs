use super::{Coordinator, Resource, active_identity};
use crate::{Error, Result, ports::EditorMethod};
use serde_json::{Value, json};
use std::time::Duration;

fn arguments(method: EditorMethod, params: &Value) -> Result<Value> {
    use EditorMethod::*;
    let invalid = Error::Invalid("editor arguments");
    if method == SetVarConfig {
        Resource::variable(params)?;
        let user = &params["userData"];
        if user["name"].as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(invalid);
        }
        return Ok(json!({"id":params["id"],"scope":params["scope"],"userData":user}));
    }
    let p = &params["params"];
    if params["from"] != "fds" || !p.is_object() {
        return Err(invalid);
    }
    let name = |key: &str| {
        p[key]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
    };
    match method {
        SetBackupConfig
            if p["autoBackup"].is_boolean()
                && p.get("autoBackupLimit").is_none_or(Value::is_number) => {}
        CreateBackup if name("fileName") => {}
        DeleteBackup | DownloadBackup | GenerateBackup | LoadBackup
            if name("fileName") && name("did") && name("ts") => {}
        _ => return Err(invalid),
    }
    Ok(json!({"from":"fds","params":p}))
}

impl Coordinator {
    /// Metadata and the gateway's backup jobs share the same writer lane as
    /// normal rules. Graph and variable values go through execute().
    pub async fn editor_operation(&self, method: EditorMethod, params: &Value) -> Result<Value> {
        let params = arguments(method, params)?;
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        let hub = self.hub()?;
        active_identity(hub)?;
        match method {
            EditorMethod::SetVarConfig => {
                self.check_pending(&[Resource::variable(&params)?]).await?
            }
            EditorMethod::LoadBackup if !self.pending().await?.is_empty() => {
                return Err(Error::Busy("pending rule writes"));
            }
            _ => (),
        }
        let outcome = hub.editor(method, params, Duration::from_secs(60)).await;
        if method == EditorMethod::LoadBackup {
            self.inventory.invalidate_all_graphs().await;
        }
        match outcome {
            Err(Error::Timeout(_) | Error::Disconnected | Error::Protocol(_)) => {
                Err(Error::Unknown(method.name().to_owned()))
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_parameters_are_operation_specific() {
        use EditorMethod::*;
        let file = json!({"from":"fds","params":{"did":"d","ts":"1","fileName":"night"}});
        for op in [
            CreateBackup,
            LoadBackup,
            DeleteBackup,
            DownloadBackup,
            GenerateBackup,
        ] {
            assert_eq!(arguments(op, &file).unwrap(), file);
            assert!(arguments(op, &json!({"from":"fds","params":{}})).is_err());
        }
        assert!(arguments(SetBackupConfig, &file).is_err());
        assert!(
            arguments(
                SetBackupConfig,
                &json!({"from":"fds","params":{"autoBackup":false}})
            )
            .is_ok()
        );
        assert!(
            arguments(
                SetVarConfig,
                &json!({"id":"v1","scope":"global","userData":{"name":"Lights"}})
            )
            .is_ok()
        );
        assert!(arguments(SetVarConfig, &file).is_err());
    }
}
