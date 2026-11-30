//! Живая проверка: настоящий DeepSeek + настоящие MCP-серверы, NewsAPI
//! подменён локальным HTTP-сервером. Требует DEEPSEEK_API_KEY/LAB16_API_KEY
//! и сеть, поэтому помечен `#[ignore]`.

use std::io::{Read, Write};
use std::sync::Arc;

use chrono::TimeZone;
use lab16::agent::{Agent, AgentEvent};
use lab16::catalog::ToolCatalog;
use lab16::llm::ReqwestClient;
use lab16::mcp::{McpClient, McpConfig};
use lab16::pipeline::{self, PipelineAgent, PipelineControl, PipelineEvent};
use lab16::results_mcp;
use lab16::settings::{Settings, load_api_key};
use lab16::tools::LocalToolRegistry;
use serde_json::json;

fn mock_news_api() -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = json!({
        "status": "ok",
        "totalResults": 1,
        "articles": [{
            "source": {"name": "Мок"},
            "title": "Экономика выросла",
            "description": "ВВП вырос на 3% за квартал. Инфляция замедлилась до 4%.",
            "url": "https://example.com/gdp",
            "publishedAt": "2026-11-30T10:00:00Z",
            "content": "Подробности о росте экономики."
        }]
    })
    .to_string();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = [0u8; 8192];
        let read = stream.read(&mut buffer).unwrap();
        let request = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
        assert!(request.starts_with("get /v2/everything?"));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (format!("http://{address}"), handle)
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

#[test]
#[ignore = "требует DEEPSEEK_API_KEY/LAB16_API_KEY и сеть"]
fn live_deepseek_pipeline_with_mock_news() {
    let Some(key) = load_api_key(None) else {
        eprintln!("API-ключ не задан — живой тест пропущен");
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api();
    let exe = env!("CARGO_BIN_EXE_lab16");
    let news = McpClient::connect(McpConfig {
        label: "news".into(),
        command: exe.into(),
        args: vec!["news-mcp".into()],
        env: vec![
            ("NEWS_API_KEY".into(), "test-key".into()),
            ("NEWS_API_BASE_URL".into(), base_url),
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
            directory.path().display().to_string(),
        )],
        cwd: None,
    })
    .expect("results-mcp");
    let catalog = ToolCatalog::with_clients(
        LocalToolRegistry::day6(),
        vec![Arc::new(news), Arc::new(results)],
    );
    let settings = Settings::default();
    let client = ReqwestClient::new(&settings.base_url, Some(key)).unwrap();
    let agent = Agent {
        settings: &settings,
        client: &client,
        catalog: &catalog,
    };
    let runner = TestAgent { agent };
    let now = chrono::Local
        .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
        .single()
        .unwrap();
    let mut events = Vec::new();
    let mut exchanges = 0usize;
    let outcome = pipeline::run_pipeline(
        &runner,
        &PipelineControl::new(),
        now,
        &mut |event| {
            if matches!(event, PipelineEvent::StepFinished { .. }) {
                events.push(event);
            }
        },
        &mut |event| {
            if matches!(event, AgentEvent::Exchange(_)) {
                exchanges += 1;
            }
        },
    );
    server.join().unwrap();
    assert!(outcome.ok, "{outcome:?}");
    assert!(!events.is_empty());
    assert!(exchanges >= 2, "должны быть HTTP-обмены с DeepSeek");
    let file = outcome.file.expect("файл");
    let read = results_mcp::read_via_mcp(&catalog, &file).expect("results_read");
    assert!(read.content.contains("Экономика выросла"));
    assert!(read.content.contains("ВВП вырос"));
}
