//! Tool implementations shared by stdio and HTTP with injected adapters.
use mijia_rules::language::msg;
use mijia_rules::localized_format;
mod automation;
pub use automation::lint_automation;
mod devices;
mod display;
mod editor;
mod observe;
mod schedule;
mod standby;
pub use mijia_rules::GraphId;
use mijia_service::{
    commit::camera::Camera,
    telemetry::{Reader, Telemetry},
};
mod local;
pub use local::{Binding, LocalHub};
mod read;
mod write;

use mijia_rules::text::{self, Context};
use mijia_service::{
    Error, Result,
    commit::Coordinator,
    drafts::Drafts,
    inventory::Inventory,
    ports::{Clock, Connections, IdSource, LoginCode, LoginDiagnostic, LoginStage, Models, State},
};
use rmcp::model::CallToolResult;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, atomic::AtomicU64},
    time::{Duration, Instant},
};

use crate::{catalog, result};

struct Connected {
    inventory: Arc<Inventory>,
    writer: Coordinator,
    state: Arc<dyn State>,
    telemetry: Telemetry,
}

pub struct Operations {
    connections: Arc<dyn Connections>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    models: Arc<dyn Models>,
    state: Arc<dyn State>,
    drafts: Drafts,
    automation: automation::Automation,
    native: standby::Native,
    reader: Option<Arc<dyn Reader>>,
    camera: Option<Camera>,
    camera_window: AtomicU64,
    local: Option<Arc<dyn LocalHub>>,
    address: Option<String>,
    cache: Mutex<Option<Arc<Connected>>>,
}

fn decode<T: DeserializeOwned>(value: Value, field: &'static str) -> Result<T> {
    serde_json::from_value(value).map_err(|_| Error::Invalid(field))
}

fn string<'a>(value: &'a Value, field: &'static str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid(field))
}

fn array(value: &Value, field: &'static str) -> Vec<Value> {
    value[field].as_array().cloned().unwrap_or_default()
}

/// Validate both sources before handing a single-use code to the connector.
pub fn gateway_url(input: &str) -> Result<String> {
    mijia_service::gateway_url::parse(input).map(|(address, _)| address)
}

async fn status(connections: &dyn Connections, verify: bool) -> Value {
    let lease = connections.active().filter(|l| l.hub.is_connected());
    if !verify {
        return json!({"connected":lease.is_some()});
    }
    let Some(lease) = lease else {
        return json!({"connected":false,"responsive":false});
    };
    let now = Instant::now();
    let result = lease.probe().await;
    let mut value = json!({"connected":lease.hub.is_connected(),"responsive":result.is_ok(),"latencyMs":now.elapsed().as_millis()});
    if let Err(error) = result {
        value["error"] = json!(error.user_message());
        value["loginDiagnostic"] = json!(LoginDiagnostic::failure(
            LoginStage::Verify,
            &error,
            now.elapsed()
        ));
    }
    value
}

impl Operations {
    pub(crate) fn connections(&self) -> &dyn Connections {
        self.connections.as_ref()
    }

    pub fn new(
        connections: Arc<dyn Connections>,
        models: Arc<dyn Models>,
        state: Arc<dyn State>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdSource>,
        address: Option<String>,
    ) -> Self {
        let drafts = Drafts::new(state.clone(), clock.clone(), ids.clone());
        Self {
            connections,
            models,
            state,
            clock,
            ids,
            address,
            drafts,
            local: None,
            native: Default::default(),
            automation: automation::Automation::default(),
            reader: None,
            camera: None,
            camera_window: AtomicU64::new(0),
            cache: Mutex::new(None),
        }
    }

    pub(crate) async fn recover(&self, request: &crate::client::Recovery) -> Result<Value> {
        use crate::client::Recovery::*;
        let session = self.connected()?;
        let writer = &session.writer;
        match request {
            Pending => Ok(
                json!({"pending":writer.pending().await?.iter().map(|r|json!({"operation":r.operation,"detail":r.description()})).collect::<Vec<_>>()}),
            ),
            Reconcile { operation } => {
                writer.reconcile(*operation).await?;
                Ok(json!({"released":true}))
            }
            Review { operation } => writer.review_deletion(*operation, None).await,
            Keep {
                operation,
                checkpoint,
            } => writer.review_deletion(*operation, Some(checkpoint)).await,
        }
    }

    fn connected(&self) -> Result<Arc<Connected>> {
        let lease = self.connections.active().ok_or(Error::Disconnected)?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| Error::Unavailable("inventory cache"))?;
        if let Some(current) = cache.as_ref()
            && current.inventory.generation() == lease.generation
            && Arc::ptr_eq(&current.inventory.lease().hub, &lease.hub)
        {
            return Ok(current.clone());
        }
        let active = self.session_for(lease, self.models.clone());
        *cache = Some(active.clone());
        Ok(active)
    }

    fn session_for(
        &self,
        lease: mijia_service::ports::Lease,
        models: Arc<dyn Models>,
    ) -> Arc<Connected> {
        let inventory = Arc::new(Inventory::new(lease, self.clock.clone(), models));
        let writer = Coordinator::new(
            self.connections.clone(),
            inventory.clone(),
            self.state.clone(),
            self.clock.clone(),
        );
        Arc::new(Connected {
            telemetry: Telemetry::new(
                self.clock.clone(),
                self.reader.clone(),
                inventory.lease().hub.identity(),
            )
            .with_archive(self.state.archive()),
            inventory,
            writer,
            state: self.state.clone(),
        })
    }

    async fn auth(&self, args: &mut Value) -> Result<Value> {
        // 在所有提前返回路径中也清除由本层拥有的登录码。
        let Value::String(input) = args["passcode"].take() else {
            return Err(Error::Invalid("passcode"));
        };
        let code = LoginCode::parse(input)?;
        let replace = args["reconnect"] == true;
        if self.connections.active().is_some() && !replace {
            return Err(Error::Conflict(msg(
                "网关已连接且可直接使用",
                "The hub is already connected and ready",
            )));
        }
        let address = args["gateway_url"]
            .as_str()
            .or(self.address.as_deref())
            .ok_or(Error::Invalid("missing gateway_url"))?;
        let normalized = gateway_url(address)?;
        self.connections
            .login(normalized.clone(), code, replace)
            .await?;
        Ok(json!({"success":true,"connected":true,"gateway_url":normalized}))
    }

    /// The adapter checks schema declarations without printing rejected values.
    /// This method does not register additional names with either transport.
    pub async fn invoke(&self, name: &str, mut args: Value) -> CallToolResult {
        let Ok(contract) = catalog::contract(name) else {
            return result::error(msg("Error: 未知工具", "Error: unknown tool"));
        };
        if !contract.input.is_valid(&args) {
            if name == "mijia_auth"
                && let Some(Value::String(code)) = args.get_mut("passcode")
            {
                use zeroize::Zeroize;
                code.zeroize();
            }
            let revision = contract
                .definition
                .input_schema
                .get("required")
                .and_then(Value::as_array)
                .is_some_and(|keys| keys.iter().any(|key| key == "baseHash"));
            return result::error(if revision {
                msg(
                    "Error: 请核对参数，必须传入读取规则时的 baseHash，挪动卡片还需 baseLayoutHash",
                    "Error: check arguments. Pass baseHash from the last read and baseLayoutHash when moving cards.",
                )
            } else {
                msg("Error: 工具参数无效", "Error: invalid tool arguments")
            });
        }
        if let Some(fields) = contract.definition.input_schema["properties"].as_object() {
            for (key, field) in fields {
                // A bare conditional read uses the legacy compact receipt.
                // Leave absent projection fields distinguishable from explicit ones.
                if name == "mijia_get_graph" && matches!(key.as_str(), "detail" | "format") {
                    continue;
                }
                if args.get(key).is_none()
                    && let Some(default) = field.get("default")
                {
                    args[key] = default.clone();
                }
            }
        }
        let limit = args["max_bytes"]
            .as_u64()
            .unwrap_or(result::DISPLAY_LIMIT as u64) as usize;
        let markdown = args["response_format"] == "markdown";
        let mutating = contract.mutating(&args);
        let outcome = match name {
            "mijia_auth" => self.auth(&mut args).await,
            "mijia_status" => {
                let mut value = status(self.connections.as_ref(), args["verify"] == true).await;
                if let Some(automatic) = self.connections.automatic_login() {
                    value["autoLogin"] = json!(automatic);
                    if matches!(automatic, "pending" | "stopped")
                        && let Some(failure) = self.connections.login_diagnostic()
                    {
                        value["loginDiagnostic"] = json!(failure);
                    }
                    if automatic == "pending"
                        && let Some(seconds) = self.connections.retry_after_seconds()
                    {
                        value["retryAfterSeconds"] = json!(seconds);
                    }
                }
                Ok(value)
            }
            "mijia_disconnect" => self
                .connections
                .disconnect()
                .await
                .map(|()| json!({"success":true,"connected":false})),
            "mijia_graph_draft_begin"
            | "mijia_graph_draft_append"
            | "mijia_graph_draft_edit"
            | "mijia_graph_draft_status"
            | "mijia_graph_draft_commit"
            | "mijia_graph_draft_discard" => self.draft(name, &args).await,
            "mijia_climate" if args.get("automation").is_some() => self.climate_policy(&args).await,
            "mijia_control" | "mijia_control_capabilities" | "mijia_climate" => {
                self.device_control(name, &args).await
            }
            "mijia_device_preferences" => self.preferences(&args).await,
            "mijia_calibrate_camera" => self.calibrate_camera(&args).await,
            "mijia_camera_ptz" | "mijia_camera_presets" => self.camera_control(&args).await,
            _ if contract.write => self.write(name, args).await,
            "mijia_get_device" if args["local"] == true => self.local_evidence(&args).await,
            _ => self.read(name, &args).await,
        };
        let mut value = match outcome {
            Ok(value) => value,
            Err(error) => return self.failure(name, error),
        };
        // Older write tools have a closed success schema. Keep the warning
        // in display text without changing that object.
        let notice = if mutating
            && contract
                .definition
                .output_schema
                .as_ref()
                .is_some_and(|s| s["properties"].get("warnings").is_none())
        {
            value
                .as_object_mut()
                .and_then(|map| map.shift_remove("warnings"))
        } else {
            None
        };
        if !contract.output.is_valid(&value) {
            if !mutating {
                return result::error(msg(
                    "Error: 网关返回的数据不完整",
                    "Error: incomplete response from the hub",
                ));
            }
            return result::confirmed_receipt(&value);
        }
        let display = notice
            .map(|warnings| format!("{warnings}\n{value}"))
            .or_else(|| markdown.then(|| display::markdown(name, &value)).flatten());
        result::reply(value, mutating, display.as_deref(), limit)
    }

    fn failure(&self, name: &str, error: Error) -> CallToolResult {
        if name == "mijia_auth" {
            let detail = json!({
                "success": false, "connected": self.connections.active().is_some(),
                "error": error.user_message()
            });
            return result::error(&detail.to_string());
        }
        let tool = name.trim_start_matches("mijia_");
        let message = match error {
            Error::Invalid(message)
                if message == msg("必须提供 id 或 graph 之一", "Provide either id or graph") =>
            {
                format!("Error: {message} ({tool})")
            }
            Error::Disconnected => localized_format!(
                "Error: 网关未连接。请先调用 mijia_auth 进行认证。原始错误: 网关未连接，请先调用 mijia_auth ({tool})",
                "Error: hub disconnected. Check mijia_status. Use mijia_auth for manual sign-in ({tool})."
            ),
            failed @ (Error::Reconciled(_)
            | Error::Blocked(_)
            | Error::Unknown(_)
            | Error::Partial(_)) => failed.user_message(),
            other => format!("Error: {} ({tool})", other.user_message()),
        };
        result::error(&message)
    }
}

impl Connected {
    async fn context(&self, id: &GraphId, text: &str, nodes: &[Value]) -> Result<Context> {
        let mut tokens = text::device_tokens(text);
        tokens.extend(
            nodes
                .iter()
                .filter_map(|n| n["props"]["did"].as_str().map(str::to_owned)),
        );
        let mut ctx = Context::empty(id.scope());
        if tokens.is_empty() {
            return Ok(ctx);
        }
        ctx.devices = self.inventory.devices(&tokens).await?.as_ref().clone();
        let mut ids = HashSet::new();
        for token in tokens {
            let did = ctx.resolve(&token).map_err(Error::Invalid)?;
            ids.insert(did);
        }
        let ids = ids.into_iter().collect::<Vec<_>>();
        let details = self.inventory.detail(&ids).await?;
        for (did, record) in ids.into_iter().zip(details) {
            if record["found"] == true {
                ctx.devices.insert(did, record);
            }
        }
        Ok(ctx)
    }
}
