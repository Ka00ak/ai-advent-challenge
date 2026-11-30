//! Живая проверка: настоящий DeepSeek + настоящие MCP-серверы, NewsAPI
//! подменён локальным HTTP-сервером. GitHub MCP подменён fixture-сервером,
//! чтобы тест не зависел от сети и лимитов GitHub. Требует
//! DEEPSEEK_API_KEY/LAB16_API_KEY и сеть, поэтому помечен `#[ignore]`.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use chrono::TimeZone;
use lab16::agent::{Agent, AgentEvent};
use lab16::catalog::ToolCatalog;
use lab16::llm::ReqwestClient;
use lab16::mcp::{McpClient, McpConfig};
use lab16::pipeline::{self, PipelineAgent, PipelineControl, PipelineEvent, PipelineSink};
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

fn client(label: &str, args: &[&str], env: Vec<(String, String)>) -> McpClient {
    McpClient::connect(McpConfig {
        label: label.into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env,
        cwd: None,
    })
    .expect("MCP-сервер")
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
    finished: Mutex<usize>,
    exchanges: Mutex<usize>,
}

impl PipelineSink for CollectSink {
    fn pipeline_event(&self, event: PipelineEvent) {
        if matches!(event, PipelineEvent::StepFinished { .. }) {
            *self.finished.lock().unwrap() += 1;
        }
    }

    fn agent_event(&self, _step: usize, event: AgentEvent) {
        if matches!(event, AgentEvent::Exchange(_)) {
            *self.exchanges.lock().unwrap() += 1;
        }
    }
}

#[test]
#[ignore = "требует DEEPSEEK_API_KEY/LAB16_API_KEY и сеть"]
fn live_deepseek_pipeline_with_three_mcp_servers() {
    let Some(key) = load_api_key(None) else {
        eprintln!("API-ключ не задан — живой тест пропущен");
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let (base_url, server) = mock_news_api();
    let github = client(
        "github",
        &["fixture-mcp"],
        vec![("FIXTURE_LABEL".into(), "github".into())],
    );
    let news = client(
        "news",
        &["news-mcp"],
        vec![
            ("NEWS_API_KEY".into(), "test-key".into()),
            ("NEWS_API_BASE_URL".into(), base_url),
        ],
    );
    let results = client(
        "results",
        &["results-mcp"],
        vec![(
            "LAB18_SCHEDULER_DIR".into(),
            directory.path().display().to_string(),
        )],
    );
    let catalog = ToolCatalog::with_clients(
        LocalToolRegistry::day6(),
        vec![Arc::new(github), Arc::new(news), Arc::new(results)],
    );
    let settings = Settings::default();
    let model = ReqwestClient::new(&settings.base_url, Some(key)).unwrap();
    let agent = Agent {
        settings: &settings,
        client: &model,
        catalog: &catalog,
    };
    let runner = TestAgent { agent };
    let now = chrono::Local
        .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
        .single()
        .unwrap();
    let sink = CollectSink::default();
    let outcome = pipeline::run_pipeline(&runner, &PipelineControl::new(), now, &sink);
    server.join().unwrap();
    assert!(outcome.ok, "{outcome:?}");
    assert!(!outcome.partial, "{outcome:?}");
    assert!(*sink.finished.lock().unwrap() >= 2);
    assert!(
        *sink.exchanges.lock().unwrap() >= 10,
        "должны быть HTTP-обмены с DeepSeek"
    );
    let file = outcome.file.expect("файл");
    let read = results_mcp::read_via_mcp(&catalog, &file).expect("results_read");
    assert!(read.content.contains("Fixture repo"));
    assert!(read.content.contains("свежая issue"));
    assert!(read.content.contains("Экономика выросла"));
    assert!(read.content.contains("ВВП вырос"));
}
