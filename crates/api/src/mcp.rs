//! MCP server: every command is a tool. Commands that change the picture return a preview image.

use std::sync::Arc;

use base64::Engine;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData, Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;

use crate::app::ErrorKind;
use crate::{INSTRUCTIONS, Shared, catalog};

#[derive(Clone)]
pub struct Server {
    app: Shared,
}

impl Server {
    pub fn new(app: Shared) -> Server {
        Server { app }
    }
}

fn tool(t: &catalog::Tool) -> Tool {
    Tool::new(t.name.clone(), t.description.clone(), Arc::new(t.input_schema.clone())).with_annotations(ToolAnnotations::new().read_only(t.read_only).destructive(false).open_world(false))
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("football-notes", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(catalog::tools().iter().map(tool).collect()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        catalog::find(name).map(tool)
    }

    async fn call_tool(&self, request: CallToolRequestParams, _context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let args = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let app = self.app.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut app = app.lock().unwrap_or_else(|e| e.into_inner());
            app.call(&name, args, true)
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        match result {
            Ok(out) => {
                let mut content = vec![ContentBlock::text(serde_json::to_string_pretty(&out.value).unwrap_or_default())];
                if let Some(img) = out.image {
                    content.push(ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(&img.data), img.mime));
                }
                Ok(CallToolResult::success(content).into())
            }
            Err(e) if e.kind == ErrorKind::UnknownCommand => Err(ErrorData::invalid_params(e.message, None)),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e.message)]).into()),
        }
    }
}

/// Serves MCP over standard input/output until the client disconnects.
pub async fn serve_stdio(app: Shared) -> anyhow::Result<()> {
    let running = Server::new(app).serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
