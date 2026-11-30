//! Интеграционные проверки оркестрации нескольких MCP-соединений:
//! объединение схем, маршрутизация по имени, разрешение одинаковых имён и
//! изоляция отказа одного сервера.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use lab16::agent::{Agent, AgentEvent};
use lab16::catalog::ToolCatalog;
use lab16::domain::Role;
use lab16::llm::{ChatClient, ChatRequest, ChatResponse, LlmError};
use lab16::mcp::{McpClient, McpConfig};
use lab16::servers::{ServerConfig, ServerManager};
use lab16::settings::Settings;
use lab16::tools::LocalToolRegistry;
use serde_json::{Value, json};

fn fixture(label: &str) -> McpClient {
    McpClient::connect(McpConfig {
        label: label.into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["fixture-mcp".into()],
        env: vec![("FIXTURE_LABEL".into(), label.into())],
        cwd: None,
    })
    .expect("fixture-mcp")
}

#[test]
fn duplicate_tool_names_are_qualified_and_routed_to_owner() {
    let alpha = Arc::new(fixture("alpha"));
    let beta = Arc::new(fixture("beta"));
    let catalog =
        ToolCatalog::with_clients(LocalToolRegistry::day6(), vec![alpha.clone(), beta.clone()]);

    let names: Vec<String> = catalog
        .schemas()
        .into_iter()
        .map(|schema| schema.name)
        .collect();
    assert!(names.contains(&"fixture_echo".to_string()));
    assert!(names.contains(&"beta__fixture_echo".to_string()));
    assert!(names.contains(&"search_repositories".to_string()));
    assert!(names.contains(&"beta__search_repositories".to_string()));

    let first = catalog.execute("fixture_echo", &json!({"value": "one"}));
    assert_eq!(first["server"], "alpha");
    let second = catalog.execute("beta__fixture_echo", &json!({"value": "two"}));
    assert_eq!(second["server"], "beta");
    assert_eq!(second["arguments"]["value"], "two");
    assert_eq!(catalog.server_of("fixture_echo"), Some("alpha"));
    assert_eq!(catalog.server_of("beta__fixture_echo"), Some("beta"));
    assert_eq!(catalog.original_name("beta__fixture_echo"), "fixture_echo");

    let repositories = catalog.execute(
        "beta__search_repositories",
        &json!({"query": "stars:>1000", "perPage": 1}),
    );
    assert_eq!(repositories["items"][0]["owner"]["login"], "beta");
    assert_eq!(repositories["items"][0]["full_name"], "beta/repo-1");
}

#[test]
fn tool_names_are_unique_when_servers_are_distinct() {
    let github = Arc::new(fixture("github"));
    let news = Arc::new(
        McpClient::connect(McpConfig {
            label: "news".into(),
            command: env!("CARGO_BIN_EXE_lab16").into(),
            args: vec!["news-mcp".into()],
            env: vec![("NEWS_API_KEY".into(), "test-key".into())],
            cwd: None,
        })
        .expect("news-mcp"),
    );
    let catalog = ToolCatalog::with_clients(LocalToolRegistry::day6(), vec![github, news]);
    let names: Vec<String> = catalog
        .schemas()
        .into_iter()
        .map(|schema| schema.name)
        .collect();
    assert!(names.contains(&"search_repositories".to_string()));
    assert!(names.contains(&"news_search".to_string()));
    assert!(names.contains(&"calculate".to_string()));
    assert_eq!(catalog.mcp_servers(), vec!["github", "news"]);
    assert_eq!(catalog.server_of("search_repositories"), Some("github"));
    assert_eq!(catalog.server_of("news_summarize"), Some("news"));
}

#[test]
fn unavailable_server_does_not_hide_working_servers() {
    let exe = env!("CARGO_BIN_EXE_lab16");
    let mut manager = ServerManager::empty();
    manager
        .add(ServerConfig {
            label: "github".into(),
            command: "/definitely/missing-lab20-github".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            auto_connect: true,
        })
        .unwrap();
    manager
        .add(ServerConfig {
            label: "fixture".into(),
            command: exe.into(),
            args: vec!["fixture-mcp".into()],
            env: BTreeMap::from([("FIXTURE_LABEL".to_string(), "fixture".to_string())]),
            auto_connect: true,
        })
        .unwrap();
    manager
        .add(ServerConfig {
            label: "news".into(),
            command: exe.into(),
            args: vec!["news-mcp".into()],
            env: BTreeMap::from([("NEWS_API_KEY".to_string(), "test-key".to_string())]),
            auto_connect: true,
        })
        .unwrap();
    let errors = manager.connect_auto();
    assert!(
        errors.iter().any(|error| error.contains("github")),
        "{errors:?}"
    );
    assert_eq!(manager.connected_count(), 2);

    let catalog = manager.catalog();
    assert!(!catalog.contains("create_issue"));
    assert!(catalog.contains("fixture_echo"));
    assert!(catalog.contains("news_summarize"));

    let missing = catalog.execute("create_issue", &json!({"title": "rust"}));
    assert_eq!(missing["is_error"], true);
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("неизвестный инструмент")
    );
    let summary = catalog.execute(
        "news_summarize",
        &json!({"title": "Новость", "description": "Текст новости."}),
    );
    assert!(
        summary.get("summary").and_then(Value::as_str).is_some(),
        "{summary}"
    );
}

/// Сценарная модель: пробует вызвать инструмент недоступного GitHub MCP,
/// получает tool-ошибку и сообщает о недоступности.
struct MissingServerLlm {
    requests: Mutex<usize>,
}

impl ChatClient for MissingServerLlm {
    fn complete(&self, request: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let mut requests = self.requests.lock().unwrap();
        *requests += 1;
        if *requests == 1 {
            return Ok(ChatResponse {
                content: None,
                tool_calls: vec![lab16::domain::ToolCall {
                    id: "call_missing".into(),
                    name: "search_repositories".into(),
                    arguments: json!({"query": "rust", "perPage": 1}).to_string(),
                }],
                usage: None,
            });
        }
        let last = request
            .messages
            .last()
            .ok_or_else(|| LlmError::Json("пустой запрос".into()))?;
        assert_eq!(last.role, Role::Tool);
        let tool_result: Value =
            serde_json::from_str(last.text()).map_err(|error| LlmError::Json(error.to_string()))?;
        assert_eq!(tool_result["is_error"], true);
        assert!(
            tool_result["error"]
                .as_str()
                .unwrap()
                .contains("неизвестный инструмент")
        );
        Ok(ChatResponse {
            content: Some(
                "GitHub MCP недоступен: инструмент search_repositories не подключён. \
                 Данные не выдумываю."
                    .into(),
            ),
            ..ChatResponse::default()
        })
    }
}

#[test]
fn agent_reports_missing_server_instead_of_fabricating() {
    let mut manager = ServerManager::empty();
    manager
        .add(ServerConfig {
            label: "github".into(),
            command: "/definitely/missing-lab20-github".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            auto_connect: true,
        })
        .unwrap();
    let errors = manager.connect_auto();
    assert!(!errors.is_empty());
    let catalog = manager.catalog();

    let client = MissingServerLlm {
        requests: Mutex::new(0),
    };
    let settings = Settings {
        max_iterations: 3,
        ..Settings::default()
    };
    let mut events = Vec::new();
    let result = Agent {
        settings: &settings,
        client: &client,
        catalog: &catalog,
    }
    .run(&[], "найди репозитории rust", &mut |event| {
        events.push(event)
    })
    .unwrap();
    assert!(result.final_text.contains("недоступен"));
    assert!(result.history.iter().any(|message| {
        message.role == Role::Tool
            && message
                .name
                .as_deref()
                .is_some_and(|name| name == "search_repositories")
    }));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolResult { name, ok: false, .. } if name == "search_repositories"
    )));
    assert!(catalog.execute("search_repositories", &json!({}))["is_error"] == true);
}
