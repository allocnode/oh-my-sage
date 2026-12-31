//! A file client uses an explicitly configured MCP URL. Never consume a new
//! gateway login, transparently recover a session, or retry a mutation.
use mijia_service::language::msg;
use std::time::Duration;

use mijia_service::{Error, Result, ports::Operation};
use rmcp::{
    Peer, RoleClient, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, ClientCapabilities, ClientConfig, Implementation,
        ProtocolVersion,
    },
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;

/// The file client shares an existing session. Keep one-time codes out of
/// command arguments and leave disconnects to the interactive MCP client.
pub fn require_callable(name: &str) -> std::result::Result<(), &'static str> {
    match name {
        "mijia_auth" => Err(msg(
            "请从 MCP 客户端调用 mijia_auth，勿将登录码写入命令行",
            "use mijia_auth in your MCP client, never put a login code on the command line",
        )),
        "mijia_disconnect" => Err(msg(
            "请从 MCP 客户端调用 mijia_disconnect 关闭共享会话",
            "use mijia_disconnect in your MCP client to close the shared session",
        )),
        _ => Ok(()),
    }
}

/// Validate a normalized response from a compatible, older service.
pub fn valid_output(name: &str, value: &Value) -> bool {
    crate::catalog::contract(name).is_ok_and(|s| s.output.is_valid(value))
}

fn checked_contract(name: &str, arguments: &Value) -> Result<&'static crate::catalog::Contract> {
    require_callable(name).map_err(Error::Invalid)?;
    let schema = crate::catalog::contract(name).map_err(|_| Error::Invalid("Mijia tool"))?;
    if !schema.input.is_valid(arguments) {
        return Err(Error::Invalid("arguments or required baseHash"));
    }
    // Full nodes and upserts can carry unchanged positions. Only the service
    // can compare them with the saved graph and check actual moves.
    let moving = arguments["layout"]["mode"] == "full"
        || arguments["positions"]
            .as_object()
            .is_some_and(|p| !p.is_empty())
        || arguments["merge"]
            .as_array()
            .is_some_and(|entries| entries.iter().any(|n| n["cfg"].get("pos").is_some()));
    if moving
        && schema.definition.input_schema["properties"]
            .get("baseLayoutHash")
            .is_some()
        && arguments.get("baseLayoutHash").is_none()
    {
        return Err(Error::Invalid("baseLayoutHash"));
    }
    Ok(schema)
}

pub trait Tools: Send + Sync {
    fn call<'a>(&'a self, name: &'a str, arguments: Value) -> Operation<'a, Value>;
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Recovery {
    Pending,
    Reconcile {
        operation: uuid::Uuid,
    },
    Review {
        operation: uuid::Uuid,
    },
    Keep {
        operation: uuid::Uuid,
        checkpoint: String,
    },
}

impl Recovery {
    pub fn parse(args: &[String]) -> std::result::Result<Self, &'static str> {
        let id = |s: &str| s.parse().map_err(|_| "expected operation UUID");
        match args {
            [] => Ok(Self::Pending),
            [verb, op] if verb == "reconcile" => Ok(Self::Reconcile { operation: id(op)? }),
            [verb, op] if verb == "review" => Ok(Self::Review { operation: id(op)? }),
            [verb, op, key]
                if verb == "keep"
                    && key.len() == 64
                    && key.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Ok(Self::Keep {
                    operation: id(op)?,
                    checkpoint: key.clone(),
                })
            }
            _ => Err("rules recovery [reconcile ID | review ID | keep ID CHECKPOINT]"),
        }
    }

    fn url(endpoint: &str) -> Result<reqwest::Url> {
        let mut url = service_url(endpoint)?;
        let invalid = Error::Invalid("use http://127.0.0.1:PORT/mcp on the service host");
        if !url
            .host_str()
            .is_some_and(|h| matches!(h, "127.0.0.1" | "[::1]"))
            || url.path() != "/mcp"
        {
            return Err(invalid);
        }
        url.set_path("/local/recovery");
        Ok(url)
    }

    pub async fn run(&self, endpoint: &str, token: Option<String>) -> Result<Value> {
        let url = Self::url(endpoint)?;
        let unavailable = || {
            Error::Unavailable(
                "local recovery unavailable; check service and review pending operations before retrying",
            )
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|_| unavailable())?;
        let mut request = http.post(url).json(self);
        if let Some(t) = token {
            request = request.bearer_auth(t);
        }
        let value = request
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|_| unavailable())?
            .json::<Value>()
            .await
            .map_err(|_| unavailable())?;
        match value["error"].as_str() {
            Some(message) => Err(Error::Validation(message.to_owned())),
            None => Ok(value),
        }
    }
}

pub struct Client {
    service: RunningService<RoleClient, ClientConfig>,
}

fn service_url(endpoint: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(endpoint).map_err(|_| Error::Invalid("OH_MY_SAGE_URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid("OH_MY_SAGE_URL"));
    }
    Ok(url)
}

impl Client {
    pub async fn connect(endpoint: &str, token: Option<String>) -> Result<Self> {
        let url = service_url(endpoint)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Unavailable("HTTP client"))?;
        let mut cfg = StreamableHttpClientTransportConfig::with_uri(url.to_string())
            .reinit_on_expired_session(false);
        if let Some(value) = token.filter(|s| !s.is_empty()) {
            cfg = cfg.auth_header(value);
        }
        let transport = StreamableHttpClientTransport::with_client(http, cfg);
        let info = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("mijia-geek-rules", env!("CARGO_PKG_VERSION")),
        )
        .with_protocol_version(ProtocolVersion::V_2025_06_18);
        let service = tokio::time::timeout(Duration::from_secs(15), info.serve(transport))
            .await
            .map_err(|_| Error::Timeout("MCP initialize"))?
            .map_err(|_| Error::Unavailable("MCP initialize"))?;
        Ok(Self { service })
    }

    /// Interactive desktop login for an existing MCP installation. The owner
    /// account has already matched this address to the chosen Xiaomi hub.
    pub async fn login_once(
        &self,
        ip: std::net::Ipv4Addr,
        code: mijia_service::ports::LoginCode,
    ) -> Result<()> {
        if !ip.is_private() {
            return Err(Error::Invalid("gateway address"));
        }
        let bytes = code.into_bytes();
        let mut args = serde_json::Map::new();
        args.insert(
            "passcode".into(),
            Value::String(bytes.iter().copied().map(char::from).collect()),
        );
        args.insert("gateway_url".into(), Value::String(format!("http://{ip}")));
        let request = CallToolRequestParams::new("mijia_auth").with_arguments(args);
        let result = tokio::time::timeout(
            Duration::from_secs(45),
            self.service.call_tool_once(request),
        )
        .await;
        if let Ok(Ok(CallToolResponse::Complete(reply))) = result
            && reply.is_error != Some(true)
            && reply
                .structured_content
                .is_some_and(|v| v["connected"] == true && v["success"] == true)
        {
            return Ok(());
        }
        Err(Error::Unavailable("hub login not confirmed"))
    }

    async fn advertised(&self) -> Result<Vec<rmcp::model::Tool>> {
        let catalog = tokio::time::timeout(
            Duration::from_secs(10),
            self.service.peer().list_all_tools_with_max_pages(4),
        )
        .await
        .map_err(|_| Error::Timeout("MCP tools/list"))?
        .map_err(|_| Error::Unavailable("MCP tools/list"))?;
        Ok(catalog.items)
    }

    /// Never expose arbitrary descriptions or tools supplied by a remote service.
    pub async fn tool_names(&self) -> Result<Vec<String>> {
        Ok(self.capabilities().await?.0)
    }

    /// Check only the current principal's advertised read capability. No
    /// device read, fallback identity, or raw peer schema is exposed to UI.
    pub async fn supports_device_evidence(&self) -> Result<bool> {
        Ok(self.capabilities().await?.1)
    }

    pub async fn capabilities(&self) -> Result<(Vec<String>, bool)> {
        let catalog = self.advertised().await?;
        let evidence = catalog.iter().any(|tool| {
            tool.name == "mijia_get_device"
                && tool.input_schema.get("properties").is_some_and(|fields| {
                    fields["evidence"]["type"] == "boolean" && fields["dids"]["type"] == "array"
                })
        });
        let names = catalog
            .into_iter()
            .filter(|tool| crate::catalog::contract(&tool.name).is_ok())
            .map(|tool| tool.name.into_owned())
            .collect();
        Ok((names, evidence))
    }

    /// Narrow read-only adapter for a scan against an existing installation
    /// whose result schemas predate this client. No direct gateway session.
    pub fn shared_reader(&self) -> impl Tools + use<> {
        SharedReader(self.service.peer().clone())
    }

    pub async fn close(mut self) {
        let _ = self
            .service
            .close_with_timeout(Duration::from_secs(3))
            .await;
    }
}

impl Tools for Client {
    fn call<'a>(&'a self, name: &'a str, arguments: Value) -> Operation<'a, Value> {
        Box::pin(async move {
            let schema = checked_contract(name, &arguments)?;
            invoke(self.service.peer(), name, arguments, Some(schema)).await
        })
    }
}

struct SharedReader(Peer<RoleClient>);

fn shared_request(name: &str, args: &Value) -> Result<()> {
    match name {
        "mijia_status" if args == &serde_json::json!({"verify":true}) => return Ok(()),
        "mijia_get_data_sources" if args == &serde_json::json!({}) => return Ok(()),
        "mijia_get_log" if args["graph"].as_str().is_some_and(|s| !s.is_empty()) => {
            checked_contract(name, args)?;
            return Ok(());
        }
        "mijia_get_devices" | "mijia_get_device" | "mijia_get_graphs" | "mijia_get_graph" => {
            if args.get("local").is_none() && args.get("evidence").is_none() {
                checked_contract(name, args)?;
                return Ok(());
            }
        }
        "mijia_get_properties"
            if args.as_object().is_some_and(|a| a.len() == 4)
                && args["device"]
                    .as_str()
                    .is_some_and(|v| !v.trim().is_empty())
                && (args["allProperties"] == true
                    || args["properties"].as_array().is_some_and(|props| {
                        (1..=32).contains(&props.len())
                            && props.iter().all(|p| {
                                p.as_str()
                                    .and_then(|s| s.split_once('/'))
                                    .is_some_and(|(s, p)| {
                                        [s, p].iter().all(|n| {
                                            n.bytes().all(|b| b.is_ascii_digit())
                                                && n.parse::<u32>().is_ok_and(|v| v > 0)
                                        })
                                    })
                            })
                    }))
                && args["allowHa"] == false
                && args["maxAgeSeconds"].as_u64() == Some(0) =>
        {
            return Ok(());
        }
        _ => {}
    }
    Err(Error::Invalid("shared read request"))
}

impl Tools for SharedReader {
    fn call<'a>(&'a self, name: &'a str, arguments: Value) -> Operation<'a, Value> {
        Box::pin(async move {
            shared_request(name, &arguments)?;
            invoke(&self.0, name, arguments, None).await
        })
    }
}

async fn invoke(
    service: &Peer<RoleClient>,
    name: &str,
    arguments: Value,
    schema: Option<&crate::catalog::Contract>,
) -> Result<Value> {
    let mutating = schema.is_some_and(|s| s.mutating(&arguments));
    let Value::Object(args) = arguments else {
        return Err(Error::Invalid("tool arguments"));
    };
    let request = CallToolRequestParams::new(name.to_owned()).with_arguments(args);
    let result =
        tokio::time::timeout(Duration::from_secs(125), service.call_tool_once(request)).await;
    let Ok(Ok(CallToolResponse::Complete(response))) = result else {
        return Err(if mutating {
            Error::Unknown(format!("MCP {name}"))
        } else {
            Error::Unavailable("MCP read response")
        });
    };
    let text = response
        .content
        .first()
        .and_then(|v| v.as_text())
        .map(|t| t.text.as_str())
        .unwrap_or_default();
    if response.is_error == Some(true) {
        return Err(Error::Validation(text.to_owned()));
    }
    let data = response
        .structured_content
        .or_else(|| serde_json::from_str(text).ok());
    let mut value = data
        .filter(|value| {
            schema.map_or_else(|| value.is_object(), |s| s.output.is_valid(value))
                && value.to_string().len() <= crate::result::STRUCTURED_LIMIT
        })
        .ok_or_else(|| {
            if mutating {
                Error::Unknown(format!("MCP {name}: incomplete receipt"))
            } else {
                Error::Protocol("incomplete MCP read response")
            }
        })?;
    // Closed legacy schemas carry recovery notices only in the first display
    // line. Preserve those notices after checking the original wire receipt.
    if mutating {
        attach_notices(&mut value, text);
    }
    Ok(value)
}

fn attach_notices(value: &mut Value, text: &str) {
    if value.get("warnings").is_none()
        && let Some((first, _)) = text.split_once('\n')
        && let Ok(warnings) = serde_json::from_str::<Vec<String>>(first)
        && !warnings.is_empty()
    {
        value["warnings"] = Value::from(warnings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_display_only_warnings_from_legacy_write_receipts() {
        let mut response = json!({"success":true});
        attach_notices(
            &mut response,
            "[\"check hub before resubmitting\"]\n{\"success\":true}",
        );
        assert_eq!(
            response["warnings"],
            json!(["check hub before resubmitting"])
        );
        attach_notices(&mut response, "[\"duplicate\"]\n{}");
        assert_eq!(
            response["warnings"],
            json!(["check hub before resubmitting"])
        );
    }

    #[test]
    fn recovery_only_uses_local_service_urls_and_explicit_review_keys() {
        assert!(Recovery::url("http://127.0.0.1:3790/mcp").is_ok());
        for bad in [
            "http://host/mcp",
            "http://10.0.0.2/mcp",
            "http://127.0.0.1/path",
            "http://localhost/mcp",
        ] {
            assert!(Recovery::url(bad).is_err());
        }
        let id = uuid::Uuid::nil().to_string();
        assert!(Recovery::parse(&["keep".into(), id.clone()]).is_err());
        assert!(Recovery::parse(&["keep".into(), id, "1".repeat(64)]).is_ok());
    }

    const BASE: &str = "eff114b7f6403aad";
    const LAYOUT: &str = "9631aae30524fd11";

    #[test]
    fn compatibility_reads_are_explicit_and_cannot_write_or_request_cached_ha_state() {
        let properties = "mijia_get_properties";
        let request = json!({"device":"d","allProperties":true,"allowHa":false,"maxAgeSeconds":0});
        assert!(shared_request(properties, &request).is_ok());
        assert!(checked_contract(properties, &request).is_ok());
        let mut forbidden = request.clone();
        forbidden["allowHa"] = json!(true);
        assert!(checked_contract(properties, &forbidden).is_err());
        let mut exact =
            json!({"device":"d","properties":["13/14"],"allowHa":false,"maxAgeSeconds":0});
        assert!(shared_request(properties, &exact).is_ok());
        for bad in [
            json!([]),
            json!(["2/"]),
            json!(["0/1"]),
            json!(["2/3/4"]),
            json!(vec!["1/1"; 33]),
        ] {
            exact["properties"] = bad;
            assert!(shared_request(properties, &exact).is_err());
        }
        assert!(shared_request("mijia_status", &json!({"verify":true})).is_ok());
        assert!(shared_request("mijia_get_data_sources", &json!({"allowHa":true})).is_err());
        assert!(shared_request("mijia_get_log", &json!({})).is_err());
        for key in ["allowHa", "refresh", "maxAgeSeconds"] {
            let mut malformed = request.clone();
            malformed[key] = json!(true);
            assert!(shared_request(properties, &malformed).is_err());
        }
        for name in [
            "mijia_set_variable",
            "mijia_call_api",
            "mijia_auth",
            "mijia_disconnect",
        ] {
            assert!(shared_request(name, &json!({})).is_err());
        }
    }

    #[test]
    fn file_client_cannot_change_the_shared_session() {
        for name in ["mijia_auth", "mijia_disconnect"] {
            assert!(
                matches!(checked_contract(name, &json!({})), Err(Error::Invalid(message)) if message.contains(name))
            );
        }
        assert!(checked_contract("mijia_status", &json!({})).is_ok());
    }

    #[test]
    fn saved_coordinates_in_full_nodes_defer_to_the_server() {
        let node = json!({
            "id":"a","type":"onLoad","cfg":{"pos":{"x":0,"y":10}},
            "props":{},"inputs":{},"outputs":{"output":[]}
        });
        for (name, mut args) in [
            ("mijia_update_graph", json!({"id":"demo","nodes":[node]})),
            (
                "mijia_patch_graph",
                json!({"id":"demo","upsert":[node],"positions":{}}),
            ),
        ] {
            assert!(checked_contract(name, &args).is_err());
            args["baseHash"] = json!(BASE);
            assert!(checked_contract(name, &args).is_ok());
            args["baseLayoutHash"] = json!("bad");
            assert!(checked_contract(name, &args).is_err());
        }
    }

    #[test]
    fn explicit_layout_requests_require_both_revisions_even_in_previews() {
        for mut args in [
            json!({"positions":{"a":{"x":1,"y":2}}}),
            json!({"merge":[{"id":"a","cfg":{"pos":{"x":1,"y":2}}}]}),
            json!({"merge":[{"id":"a","cfg":{"pos":null}}]}),
            json!({"layout":{"mode":"full"}}),
        ] {
            args["id"] = json!("demo");
            args["baseHash"] = json!(BASE);
            args["dryRun"] = json!(true);
            assert!(matches!(
                checked_contract("mijia_patch_graph", &args),
                Err(Error::Invalid("baseLayoutHash"))
            ));
            args["baseLayoutHash"] = json!(LAYOUT);
            assert!(checked_contract("mijia_patch_graph", &args).is_ok());
        }
    }
}
