//! Интеграционные проверки оркестрации MCP через настоящие stdio-серверы.
//!
//! Запускаются три сервера:
//! - `lab16 fixture-mcp` с меткой `github` — имитация GitHub MCP
//!   (`search_repositories`, `list_issues`);
//! - `lab16 news-mcp` — настоящий NewsAPI MCP, сеть подменена локальным
//!   HTTP-сервером;
//! - `lab16 results-mcp` — настоящий MCP файлов.
//!
//! Модель подменена сценарным `ChatClient`, который берёт имя инструмента и
//! аргументы из промпта пайплайна. Так проверяется вся цепочка
//! LLM → tool_call → MCP → tool-результат → следующий шаг, включая
//! параллельные ветки и деградацию при недоступном сервере.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use chrono::TimeZone;
use lab16::agent::{Agent, AgentEvent};
use lab16::catalog::{ToolCatalog, ToolMode};
use lab16::domain::{Role, ToolCall};
use lab16::llm::{ChatClient, ChatRequest, ChatResponse, LlmError};
use lab16::mcp::{McpClient, McpConfig};
use lab16::pipeline::{
    self, PipelineAgent, PipelineControl, PipelineEvent, PipelineSink, SAVE_TOOL, SEARCH_TOOL,
    SUMMARIZE_TOOL,
};
use lab16::results_mcp;
use lab16::settings::Settings;
use lab16::tools::LocalToolRegistry;
use serde_json::{Value, json};

fn mock_news_api(articles: Value) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = json!({
        "status": "ok",
        "totalResults": articles.as_array().map(|items| items.len()).unwrap_or(0),
        "articles": articles,
    })
    .to_string();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = [0u8; 8192];
        let read = stream.read(&mut buffer).unwrap();
        let request = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
        assert!(request.starts_with("get /v2/everything?"));
        assert!(request.contains("x-api-key: test-key"));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (format!("http://{address}"), handle)
}

fn fixture_client(label: &str) -> McpClient {
    McpClient::connect(McpConfig {
        label: label.into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["fixture-mcp".into()],
        env: vec![("FIXTURE_LABEL".into(), label.into())],
        cwd: None,
    })
    .expect("fixture-mcp")
}

fn news_client(news_base_url: &str) -> McpClient {
    McpClient::connect(McpConfig {
        label: "news".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["news-mcp".into()],
        env: vec![
            ("NEWS_API_KEY".into(), "test-key".into()),
            ("NEWS_API_BASE_URL".into(), news_base_url.into()),
        ],
        cwd: None,
    })
    .expect("news-mcp")
}

fn results_client(results_dir: &std::path::Path) -> McpClient {
    McpClient::connect(McpConfig {
        label: "results".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["results-mcp".into()],
        env: vec![(
            "LAB18_SCHEDULER_DIR".into(),
            results_dir.display().to_string(),
        )],
        cwd: None,
    })
    .expect("results-mcp")
}

fn catalog(news_base_url: &str, results_dir: &std::path::Path) -> ToolCatalog {
    ToolCatalog::with_clients(
        LocalToolRegistry::day6(),
        vec![
            Arc::new(fixture_client("github")),
            Arc::new(news_client(news_base_url)),
            Arc::new(results_client(results_dir)),
        ],
    )
}

fn catalog_without_github(news_base_url: &str, results_dir: &std::path::Path) -> ToolCatalog {
    ToolCatalog::with_clients(
        LocalToolRegistry::day6(),
        vec![
            Arc::new(news_client(news_base_url)),
            Arc::new(results_client(results_dir)),
        ],
    )
}

fn now() -> chrono::DateTime<chrono::Local> {
    chrono::Local
        .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
        .single()
        .unwrap()
}

/// Сценарная модель: на первый запрос шага возвращает tool_call из промпта,
/// на второй (после tool-результата) — короткий финальный ответ.
struct FakeLlm {
    calls: Mutex<usize>,
    prompts: Mutex<Vec<String>>,
}

impl FakeLlm {
    fn new() -> Self {
        Self {
            calls: Mutex::new(0),
            prompts: Mutex::new(Vec::new()),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl ChatClient for FakeLlm {
    fn complete(&self, request: &ChatRequest) -> Result<ChatResponse, LlmError> {
        *self.calls.lock().unwrap() += 1;
        let last = request
            .messages
            .last()
            .ok_or_else(|| LlmError::Json("пустой запрос".into()))?;
        if last.role == Role::Tool {
            return Ok(ChatResponse {
                content: Some("готово".into()),
                ..ChatResponse::default()
            });
        }
        let prompt = last.text();
        self.prompts.lock().unwrap().push(prompt.to_string());
        let tool = prompt
            .lines()
            .find_map(|line| line.strip_prefix("ИНСТРУМЕНТ: "))
            .ok_or_else(|| LlmError::Json("в промпте нет ИНСТРУМЕНТ".into()))?
            .trim()
            .to_string();
        let arguments = prompt
            .lines()
            .find_map(|line| line.strip_prefix("АРГУМЕНТЫ (JSON): "))
            .ok_or_else(|| LlmError::Json("в промпте нет АРГУМЕНТЫ (JSON)".into()))?;
        let arguments: Value = serde_json::from_str(arguments)
            .map_err(|error| LlmError::Json(format!("аргументы не JSON: {error}")))?;
        Ok(ChatResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: format!("call_{}", *self.calls.lock().unwrap()),
                name: tool,
                arguments: arguments.to_string(),
            }],
            usage: None,
        })
    }
}

struct TestAgent<'a> {
    agent: Agent<'a>,
}

impl PipelineAgent for TestAgent<'_> {
    fn has_tool(&self, name: &str) -> bool {
        self.agent.catalog.contains(name)
    }

    fn resolve_tool(&self, name: &str) -> Option<String> {
        self.agent.catalog.exposed_name(name)
    }

    fn run(
        &self,
        prompt: &str,
        on_event: &mut dyn FnMut(AgentEvent),
    ) -> Result<lab16::agent::TurnResult, String> {
        self.agent
            .run(&[], prompt, on_event)
            .map_err(|error| error.to_string())
    }
}

#[derive(Default)]
struct CollectSink {
    events: Mutex<Vec<PipelineEvent>>,
    exchanges: Mutex<usize>,
}

impl PipelineSink for CollectSink {
    fn pipeline_event(&self, event: PipelineEvent) {
        self.events.lock().unwrap().push(event);
    }

    fn agent_event(&self, _step: usize, event: AgentEvent) {
        if matches!(event, AgentEvent::Exchange(_)) {
            *self.exchanges.lock().unwrap() += 1;
        }
    }
}

struct Run {
    outcome: pipeline::PipelineOutcome,
    sink: CollectSink,
}

fn run(catalog: &ToolCatalog, llm: &FakeLlm) -> Run {
    let settings = Settings {
        max_iterations: 4,
        ..Settings::default()
    };
    let agent = Agent {
        settings: &settings,
        client: llm,
        catalog,
    };
    let runner = TestAgent { agent };
    let sink = CollectSink::default();
    let outcome = pipeline::run_pipeline(&runner, &PipelineControl::new(), now(), &sink);
    Run { outcome, sink }
}

fn read_file(catalog: &ToolCatalog, name: &str) -> String {
    results_mcp::read_via_mcp(catalog, name)
        .expect("results_read")
        .content
}

#[test]
fn pipeline_runs_github_news_and_results_over_three_mcp_servers() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([
        {
            "source": {"name": "Мок"},
            "title": "ВВП вырос",
            "description": "Экономика выросла на 3% за квартал. Инфляция замедлилась до 4%.",
            "url": "https://example.com/gdp",
            "publishedAt": "2026-11-30T10:00:00Z",
            "content": "Подробности о росте экономики."
        },
        {
            "source": {"name": "Мок"},
            "title": "Рынок вырос",
            "description": "Индекс вырос на 2% за день. Инвесторы довольны.",
            "url": "https://example.com/market",
            "publishedAt": "2026-11-30T11:00:00Z",
            "content": "Подробности о рынке."
        }
    ]));
    let catalog = catalog(&base_url, directory.path());
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    server.join().unwrap();
    assert!(run.outcome.ok, "{:?}", run.outcome);
    assert!(!run.outcome.partial, "{:?}", run.outcome);
    assert_eq!(run.outcome.repositories, 2);
    assert_eq!(run.outcome.issues, 6);
    assert_eq!(run.outcome.articles, 2);
    assert_eq!(run.outcome.summarized, 2);

    let prompts = llm.prompts();
    let count = |tool: &str| {
        prompts
            .iter()
            .filter(|prompt| prompt.contains(&format!("ИНСТРУМЕНТ: {tool}")))
            .count()
    };
    assert_eq!(count("search_repositories"), 1, "{prompts:#?}");
    assert_eq!(count("list_issues"), 2);
    assert_eq!(count("news_search"), 1);
    assert_eq!(count("news_summarize"), 2);
    assert_eq!(count("results_save"), 1);
    let position = |tool: &str| {
        prompts
            .iter()
            .position(|prompt| prompt.contains(&format!("ИНСТРУМЕНТ: {tool}")))
            .unwrap_or(usize::MAX)
    };
    assert!(
        position("search_repositories") < position("list_issues"),
        "ветка GitHub: сначала поиск репозиториев, затем issue"
    );
    assert!(
        position("news_search") < position("news_summarize"),
        "ветка новостей: сначала поиск, затем саммари"
    );
    assert!(
        position("list_issues") < position("results_save")
            && position("news_summarize") < position("results_save"),
        "сохранение идёт после обеих веток"
    );
    assert!(llm.calls() >= 14, "каждый ход — минимум два HTTP-обмена");
    assert!(
        *run.sink.exchanges.lock().unwrap() >= 14,
        "API-журнал должен получить HTTP-обмены"
    );

    let file = run.outcome.file.clone().expect("имя файла");
    let content = read_file(&catalog, &file);
    assert!(content.contains("Fixture repo"), "{content}");
    assert!(content.contains("свежая issue"), "{content}");
    assert!(content.contains("ВВП вырос"), "{content}");
    assert!(content.contains("Экономика выросла на 3%"), "{content}");
    assert!(content.contains("Индекс вырос на 2%"), "{content}");
}

#[test]
fn unavailable_github_server_keeps_news_branch_and_saves_partial_report() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Экономика выросла",
        "description": "ВВП вырос на 3% за квартал. Инфляция замедлилась.",
        "url": "https://example.com/gdp",
        "publishedAt": "2026-11-30T10:00:00Z",
        "content": "Подробности."
    }]));
    let catalog = catalog_without_github(&base_url, directory.path());
    assert!(!catalog.contains("search_repositories"));
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    server.join().unwrap();
    assert!(run.outcome.ok, "{:?}", run.outcome);
    assert!(run.outcome.partial, "{:?}", run.outcome);
    assert_eq!(run.outcome.repositories, 0);
    assert_eq!(run.outcome.articles, 1);
    assert!(
        run.outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("search_repositories"))
    );

    let file = run.outcome.file.clone().expect("файл");
    let content = read_file(&catalog, &file);
    assert!(content.contains("Ветка GitHub"), "{content}");
    assert!(content.contains("Недоступно"), "{content}");
    assert!(content.contains("Экономика выросла"), "{content}");
    assert!(content.contains("ВВП вырос"), "{content}");
    assert!(!content.contains("Fixture repo"), "данные не выдуманы");
}

#[test]
fn empty_news_search_keeps_github_branch_and_marks_news_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let mut catalog = catalog("http://127.0.0.1:9", directory.path());
    catalog.set_mode(SEARCH_TOOL, ToolMode::Empty);
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    assert!(run.outcome.ok, "{:?}", run.outcome);
    assert!(run.outcome.partial, "{:?}", run.outcome);
    assert_eq!(run.outcome.repositories, 2);
    assert_eq!(run.outcome.articles, 0);
    assert!(
        run.outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("пустой список новостей"))
    );
    assert!(
        !run.sink
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, PipelineEvent::StepStarted { index: 3, .. }))
    );
    let file = run.outcome.file.clone().expect("файл");
    let content = read_file(&catalog, &file);
    assert!(content.contains("свежая issue"), "{content}");
    assert!(content.contains("Ветка новостей"), "{content}");
    assert!(content.contains("Недоступно"), "{content}");
}

#[test]
fn summarize_error_keeps_github_branch_and_saves_partial_report() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Новость",
        "description": "Текст новости для саммари.",
        "url": "https://example.com/news",
        "publishedAt": "2026-11-30T10:00:00Z"
    }]));
    let mut catalog = catalog(&base_url, directory.path());
    catalog.set_mode(SUMMARIZE_TOOL, ToolMode::Error);
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    server.join().unwrap();
    assert!(run.outcome.ok, "{:?}", run.outcome);
    assert!(run.outcome.partial, "{:?}", run.outcome);
    assert!(
        run.outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("искусственная ошибка"))
    );
    let file = run.outcome.file.clone().expect("файл");
    let content = read_file(&catalog, &file);
    assert!(content.contains("Fixture repo"), "{content}");
    assert!(content.contains("Ветка новостей"), "{content}");
    assert!(content.contains("Недоступно"), "{content}");
}

#[test]
fn save_error_reports_fifth_step_and_writes_no_file() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Новость",
        "description": "Текст новости для саммари.",
        "url": "https://example.com/news",
        "publishedAt": "2026-11-30T10:00:00Z"
    }]));
    let mut catalog = catalog(&base_url, directory.path());
    catalog.set_mode(SAVE_TOOL, ToolMode::Error);
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    server.join().unwrap();
    assert!(!run.outcome.ok);
    assert!(run.outcome.message.contains("шаге 5"));
    assert!(run.outcome.message.contains("искусственная ошибка"));
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn disabled_tool_is_hidden_and_news_branch_stops() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Новость",
        "description": "Текст новости для саммари.",
        "url": "https://example.com/news",
        "publishedAt": "2026-11-30T10:00:00Z"
    }]));
    let mut catalog = catalog(&base_url, directory.path());
    catalog.set_mode(SUMMARIZE_TOOL, ToolMode::Disabled);
    assert!(
        !catalog
            .schemas()
            .iter()
            .any(|schema| schema.name == SUMMARIZE_TOOL)
    );
    assert!(catalog.contains(SUMMARIZE_TOOL));
    let llm = FakeLlm::new();
    let run = run(&catalog, &llm);
    server.join().unwrap();
    assert!(run.outcome.ok, "{:?}", run.outcome);
    assert!(run.outcome.partial, "{:?}", run.outcome);
    assert!(
        run.outcome
            .warnings
            .iter()
            .any(|warning| warning.contains("отключён"))
    );
}
