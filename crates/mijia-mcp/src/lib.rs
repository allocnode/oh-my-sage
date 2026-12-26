//! MCP contract, request routing and transport adapters.
use mijia_rules::language::msg;

mod catalog;
pub mod client;
pub mod http;
pub mod locale;
pub mod result;
pub mod stdio;
pub mod tools;

use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
        PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::Value;
use std::{borrow::Cow, sync::Arc};

#[derive(Clone)]
pub struct Handler {
    operations: Arc<tools::Operations>,
    tools: Arc<[Tool]>,
}

impl Handler {
    pub fn with_operations(operations: Arc<tools::Operations>) -> Result<Self, ErrorData> {
        Ok(Self {
            operations,
            tools: catalog::tools()?,
        })
    }

    pub fn connected(&self) -> bool {
        self.operations
            .connections()
            .active()
            .is_some_and(|lease| lease.hub.is_connected())
    }
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("oh-my-sage", env!("CARGO_PKG_VERSION")))
            .with_protocol_version(ProtocolVersion::V_2025_06_18)
            .with_instructions(msg("先用 mijia_status 检查连接。已连接时直接复用，优先读取结构化结果。", "Check mijia_status first. Reuse an active connection and prefer structured results."))
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        const VERSIONS: &[ProtocolVersion] =
            &[ProtocolVersion::V_2025_03_26, ProtocolVersion::V_2025_06_18];
        Cow::Borrowed(VERSIONS)
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        catalog::contract(name).ok().map(|c| c.definition.clone())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.to_vec()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        catalog::contract(&request.name)?;
        let args = Value::Object(request.arguments.unwrap_or_default());
        Ok(self.operations.invoke(&request.name, args).await.into())
    }
}
