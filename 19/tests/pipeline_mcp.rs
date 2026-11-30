//! Интеграционные проверки пайплайна через настоящие MCP-серверы по stdio
//! и `Agent`. Модель подменена сценарным `ChatClient`, который берёт имя
//! инструмента и аргументы из промпта пайплайна: так проверяется вся цепочка
//! LLM → tool_call → MCP → tool-результат → следующий шаг.
//!
//! NewsAPI подменяется локальным HTTP-сервером на 127.0.0.1, поэтому тест
//! не требует сети и ключа.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use chrono::TimeZone;
use lab16::agent::{Agent, AgentEvent};
use lab16::catalog::{ToolCatalog, ToolMode};
use lab16::domain::{Role, ToolCall};
use lab16::llm::{ChatClient, ChatRequest, ChatResponse, LlmError};
use lab16::mcp::{McpClient, McpConfig};
use lab16::pipeline::{
    self, PipelineAgent, PipelineControl, PipelineEvent, SAVE_TOOL, SEARCH_TOOL, SUMMARIZE_TOOL,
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

fn catalog(news_base_url: &str, results_dir: &std::path::Path) -> ToolCatalog {
    let exe = env!("CARGO_BIN_EXE_lab16");
    let news = McpClient::connect(McpConfig {
        label: "news".into(),
        command: exe.into(),
        args: vec!["news-mcp".into()],
        env: vec![
            ("NEWS_API_KEY".into(), "test-key".into()),
            ("NEWS_API_BASE_URL".into(), news_base_url.into()),
        ],
        cwd: None,
    })
    .expect("news-mcp");
    let results = McpClient::connect(McpConfig {
        label: "results".into(),
        command: exe.into(),
        args: vec!["results-mcp".into()],
        env: vec![(
            "LAB18_SCHEDULER_DIR".into(),
            results_dir.display().to_string(),
        )],
        cwd: None,
    })
    .expect("results-mcp");
    ToolCatalog::with_clients(
        LocalToolRegistry::day6(),
        vec![Arc::new(news), Arc::new(results)],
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

struct Run {
    outcome: pipeline::PipelineOutcome,
    events: Vec<PipelineEvent>,
    agent_events: Vec<AgentEvent>,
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
    let mut events = Vec::new();
    let mut agent_events = Vec::new();
    let outcome = pipeline::run_pipeline(
        &runner,
        &PipelineControl::new(),
        now(),
        &mut |event| events.push(event),
        &mut |event| agent_events.push(event),
    );
    Run {
        outcome,
        events,
        agent_events,
    }
}

#[test]
fn pipeline_runs_llm_and_mcp_search_summarize_save() {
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
    assert_eq!(run.outcome.articles, 2);
    assert_eq!(run.outcome.summarized, 2);
    assert_eq!(llm.prompts().len(), 4);
    assert!(
        llm.prompts()
            .iter()
            .filter(|prompt| prompt.contains("ИНСТРУМЕНТ: news_search"))
            .count()
            == 1
    );
    assert!(
        llm.prompts()
            .iter()
            .filter(|prompt| prompt.contains("ИНСТРУМЕНТ: news_summarize"))
            .count()
            == 2
    );
    assert!(
        llm.prompts()
            .iter()
            .filter(|prompt| prompt.contains("ИНСТРУМЕНТ: results_save"))
            .count()
            == 1
    );
    assert!(llm.calls() >= 8, "каждый шаг — минимум два HTTP-обмена");

    let exchanges = run
        .agent_events
        .iter()
        .filter(|event| matches!(event, AgentEvent::Exchange(_)))
        .count();
    assert!(exchanges >= 8, "API-журнал должен получить HTTP-обмены");
    assert!(run.events.iter().any(|event| matches!(
        event,
        PipelineEvent::StepFinished {
            index: 2,
            ok: true,
            ..
        }
    )));

    let file = run.outcome.file.expect("имя файла");
    let read = results_mcp::read_via_mcp(&catalog, &file).expect("results_read");
    assert!(read.content.contains("ВВП вырос"));
    assert!(read.content.contains("Рынок вырос"));
    assert!(read.content.contains("Экономика выросла на 3%"));
    assert!(read.content.contains("Индекс вырос на 2%"));
}

#[test]
fn empty_search_stops_before_summarize_and_save() {
    let directory = tempfile::tempdir().unwrap();
    let mut catalog = catalog("http://127.0.0.1:9", directory.path());
    catalog.set_mode(SEARCH_TOOL, ToolMode::Empty);
    let llm = FakeLlm::new();

    let run = run(&catalog, &llm);
    assert!(!run.outcome.ok);
    assert!(run.outcome.message.contains("пустой список"));
    assert_eq!(run.outcome.articles, 0);
    assert_eq!(run.outcome.summarized, 0);
    assert_eq!(llm.prompts().len(), 4);
    assert!(
        !llm.prompts()
            .iter()
            .any(|prompt| prompt.contains("ИНСТРУМЕНТ: news_summarize"))
    );
    assert!(
        !run.events
            .iter()
            .any(|event| matches!(event, PipelineEvent::StepStarted { index: 1, .. }))
    );
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn summarize_error_stops_before_save() {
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
    assert!(!run.outcome.ok);
    assert!(run.outcome.message.contains("шаге 2"));
    assert!(run.outcome.message.contains("искусственная ошибка"));
    assert_eq!(llm.prompts().len(), 2);
    assert!(
        !llm.prompts()
            .iter()
            .any(|prompt| prompt.contains("ИНСТРУМЕНТ: results_save"))
    );
    assert!(
        !run.events
            .iter()
            .any(|event| matches!(event, PipelineEvent::StepStarted { index: 2, .. }))
    );
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn save_error_reports_third_step() {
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
    assert!(run.outcome.message.contains("шаге 3"));
    assert!(run.outcome.message.contains("искусственная ошибка"));
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn disabled_tool_is_hidden_and_pipeline_stops_on_it() {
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
    assert!(!run.outcome.ok);
    assert!(run.outcome.message.contains("отключён"));
    assert_eq!(llm.prompts().len(), 2);
}
