//! Локальный MCP-сервер для интеграционных тестов оркестрации.
//!
//! Запускается скрытой командой `lab16 fixture-mcp` и имитирует GitHub MCP:
//! отдаёт `search_repositories`, `list_issues` и `fixture_echo`. Последний
//! инструмент нужен, чтобы проверить маршрутизацию одинаковых имён на двух
//! серверах: ответ содержит метку сервера из `FIXTURE_LABEL`.
//!
//! Сервер не используется в обычной работе приложения.

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, JsonObject,
    ListToolsResult, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct FixtureMcpServer {
    label: String,
}

impl FixtureMcpServer {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(
            std::env::var("FIXTURE_LABEL")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "fixture".into()),
        )
    }

    pub fn tool_specs() -> Vec<Tool> {
        vec![
            Tool::new(
                "search_repositories",
                "Тестовый поиск репозиториев (fixture MCP).",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "page": {"type": "integer"},
                        "perPage": {"type": "integer"}
                    },
                    "required": ["query"]
                })),
            ),
            Tool::new(
                "list_issues",
                "Тестовый список issue репозитория (fixture MCP).",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "owner": {"type": "string"},
                        "repo": {"type": "string"},
                        "state": {"type": "string"},
                        "sort": {"type": "string"},
                        "direction": {"type": "string"},
                        "per_page": {"type": "integer"}
                    },
                    "required": ["owner", "repo"]
                })),
            ),
            Tool::new(
                "fixture_echo",
                "Возвращает метку fixture-сервера и переданные аргументы.",
                input_schema(json!({
                    "type": "object",
                    "properties": {"value": {"type": "string"}}
                })),
            ),
        ]
    }

    fn run_tool(&self, name: &str, args: &JsonObject) -> Result<Value, String> {
        match name {
            "search_repositories" => {
                let page = args.get("page").and_then(Value::as_u64).unwrap_or(1);
                let per_page = args
                    .get("perPage")
                    .and_then(Value::as_u64)
                    .unwrap_or(2)
                    .min(2);
                let items: Vec<Value> = (1..=per_page)
                    .map(|index| {
                        json!({
                            "full_name": format!("{}/repo-{index}", self.label),
                            "name": format!("repo-{index}"),
                            "owner": {"login": self.label},
                            "html_url": format!(
                                "https://example.com/{}/repo-{index}",
                                self.label
                            ),
                            "description": format!("Fixture repo {index}"),
                            "language": "Rust",
                            "stargazers_count": 100 + index,
                            "page": page,
                        })
                    })
                    .collect();
                Ok(json!({
                    "total_count": items.len(),
                    "incomplete_results": false,
                    "items": items,
                }))
            }
            "list_issues" => {
                let owner = args.get("owner").and_then(Value::as_str).unwrap_or("owner");
                let repo = args.get("repo").and_then(Value::as_str).unwrap_or("repo");
                Ok(json!([
                    {
                        "number": 11,
                        "title": format!("{owner}/{repo}: свежая issue"),
                        "state": "open",
                        "html_url": format!("https://example.com/{owner}/{repo}/issues/11"),
                        "updated_at": "2026-11-30T11:00:00Z",
                        "user": {"login": "alice"},
                    },
                    {
                        "number": 12,
                        "title": format!("{owner}/{repo}: вторая issue"),
                        "state": "open",
                        "html_url": format!("https://example.com/{owner}/{repo}/issues/12"),
                        "updated_at": "2026-11-29T11:00:00Z",
                        "user": {"login": "bob"},
                    },
                    {
                        "number": 13,
                        "title": format!("{owner}/{repo}: pull request"),
                        "state": "open",
                        "html_url": format!("https://example.com/{owner}/{repo}/pull/13"),
                        "updated_at": "2026-11-28T11:00:00Z",
                        "pull_request": {"url": "https://example.com/pull/13"},
                        "user": {"login": "carol"},
                    },
                    {
                        "number": 14,
                        "title": format!("{owner}/{repo}: третья issue"),
                        "state": "open",
                        "html_url": format!("https://example.com/{owner}/{repo}/issues/14"),
                        "updated_at": "2026-11-27T11:00:00Z",
                        "user": {"login": "dave"},
                    }
                ]))
            }
            "fixture_echo" => Ok(json!({
                "server": self.label,
                "arguments": args,
            })),
            other => Err(format!("неизвестный fixture-инструмент «{other}»")),
        }
    }
}

impl ServerHandler for FixtureMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "fixture-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Тестовый MCP-сервер: search_repositories, list_issues, fixture_echo.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(Self::tool_specs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = request.arguments.unwrap_or_default();
        Ok(match self.run_tool(&request.name, &args) {
            Ok(value) => CallToolResult::structured(value).into(),
            Err(error) => CallToolResult::structured_error(json!({"error": error})).into(),
        })
    }
}

pub fn serve() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("lab20-fixture-mcp")
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let server = FixtureMcpServer::from_env();
        let service = server
            .serve(rmcp::transport::stdio_pipes())
            .await
            .map_err(|error| error.to_string())?;
        service.waiting().await.map_err(|error| error.to_string())?;
        Ok(())
    })
}

fn input_schema(value: Value) -> Arc<JsonObject> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => Arc::new(JsonObject::new()),
    }
}
