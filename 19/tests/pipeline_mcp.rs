//! Интеграционные проверки пайплайна через настоящие MCP-серверы по stdio.
//!
//! NewsAPI подменяется локальным HTTP-сервером на 127.0.0.1, поэтому тест
//! не требует сети и ключа. `news-mcp` и `results-mcp` запускаются как
//! дочерние процессы тем же `McpClient`, что и в TUI.

use std::io::{Read, Write};
use std::sync::Arc;

use chrono::TimeZone;
use lab16::catalog::{ToolCatalog, ToolMode};
use lab16::mcp::{McpClient, McpConfig};
use lab16::pipeline::{self, PipelineControl, PipelineEvent, SEARCH_TOOL, ToolInvoker};
use lab16::results_mcp;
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

fn run(catalog: &ToolCatalog) -> (pipeline::PipelineOutcome, Vec<PipelineEvent>) {
    let mut events = Vec::new();
    let outcome = pipeline::run_pipeline(catalog, &PipelineControl::new(), now(), &mut |event| {
        events.push(event)
    });
    (outcome, events)
}

#[test]
fn pipeline_runs_search_summarize_and_save_through_real_mcp() {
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
    assert!(catalog.contains(SEARCH_TOOL));
    assert!(catalog.contains("news_summarize"));
    assert!(catalog.contains("results_save"));

    let (outcome, events) = run(&catalog);
    server.join().unwrap();
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(outcome.articles, 2);
    assert_eq!(outcome.summarized, 2);
    let file = outcome.file.expect("имя файла");
    assert!(file.starts_with("pipeline-2026-11-30_12-00-00"));

    let read = results_mcp::read_via_mcp(&catalog, &file).expect("results_read");
    assert!(read.content.contains("ВВП вырос"));
    assert!(read.content.contains("Рынок вырос"));
    assert!(read.content.contains("Экономика выросла на 3%"));
    assert!(read.content.contains("Индекс вырос на 2%"));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, PipelineEvent::Finished(outcome) if outcome.ok))
    );
}

#[test]
fn empty_search_through_mcp_stops_before_summarize() {
    let directory = tempfile::tempdir().unwrap();
    let mut catalog = catalog("http://127.0.0.1:9", directory.path());
    catalog.set_mode(SEARCH_TOOL, ToolMode::Empty);

    let (outcome, events) = run(&catalog);
    assert!(!outcome.ok);
    assert!(outcome.message.contains("пустой список"));
    assert_eq!(outcome.articles, 0);
    assert_eq!(outcome.summarized, 0);
    assert!(events.iter().any(|event| matches!(
        event,
        PipelineEvent::StepFinished {
            index: 0,
            ok: false,
            ..
        }
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PipelineEvent::StepStarted { index: 1, .. }))
    );
}

#[test]
fn summarize_error_through_mcp_stops_before_save() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Новость",
        "description": "Текст новости для саммари.",
        "url": "https://example.com/news",
        "publishedAt": "2026-11-30T10:00:00Z"
    }]));
    let mut catalog = catalog(&base_url, directory.path());
    catalog.set_mode("news_summarize", ToolMode::Error);

    let (outcome, events) = run(&catalog);
    server.join().unwrap();
    assert!(!outcome.ok);
    assert!(outcome.message.contains("шаге 2"));
    assert!(outcome.message.contains("искусственная ошибка"));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PipelineEvent::StepStarted { index: 2, .. }))
    );
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn save_error_through_mcp_reports_third_step() {
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api(json!([{
        "source": {"name": "Мок"},
        "title": "Новость",
        "description": "Текст новости для саммари.",
        "url": "https://example.com/news",
        "publishedAt": "2026-11-30T10:00:00Z"
    }]));
    let mut catalog = catalog(&base_url, directory.path());
    catalog.set_mode("results_save", ToolMode::Error);

    let (outcome, _events) = run(&catalog);
    server.join().unwrap();
    assert!(!outcome.ok);
    assert!(outcome.message.contains("шаге 3"));
    assert!(outcome.message.contains("искусственная ошибка"));
    let listed = catalog.execute("results_list", &json!({}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn disabled_tool_is_hidden_from_model_schema() {
    let directory = tempfile::tempdir().unwrap();
    let mut catalog = catalog("http://127.0.0.1:9", directory.path());
    catalog.set_mode("news_summarize", ToolMode::Disabled);
    assert!(
        !catalog
            .schemas()
            .iter()
            .any(|schema| schema.name == "news_summarize")
    );
    assert!(catalog.contains("news_summarize"));
    let result = catalog.invoke("news_summarize", &json!({"title": "x"}));
    assert!(result.is_err());
}
