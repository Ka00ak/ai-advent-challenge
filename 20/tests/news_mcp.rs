//! Проверка News MCP по настоящему stdio: список четырёх инструментов и
//! локальное саммари без сети.

use lab16::mcp::{McpClient, McpConfig};
use serde_json::json;

#[test]
fn news_mcp_exposes_summarize_over_stdio() {
    let client = McpClient::connect(McpConfig {
        label: "news".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["news-mcp".into()],
        // Ключ не нужен для news_summarize, но сервер проверяет его только
        // при сетевых вызовах.
        env: vec![("NEWS_API_KEY".into(), "test-key".into())],
        cwd: None,
    })
    .expect("news-mcp");

    let names: Vec<String> = client
        .tools()
        .iter()
        .map(|tool| tool.name.clone())
        .collect();
    assert_eq!(
        names,
        vec![
            "news_search",
            "news_top_headlines",
            "news_sources",
            "news_summarize"
        ]
    );

    let result = client
        .call_tool(
            "news_summarize",
            &json!({
                "title": "Экономика растёт",
                "description": "ВВП вырос на 3% за квартал. Инфляция замедлилась до 4%.",
                "content": "Подробности: <b>рынок</b> отреагировал ростом. [+999 chars]",
                "max_sentences": 2
            }),
        )
        .expect("news_summarize");
    assert_eq!(result["is_error"], serde_json::Value::Null);
    let summary = result["summary"].as_str().expect("summary");
    assert!(summary.contains("ВВП вырос"));
    assert!(summary.contains("Инфляция замедлилась"));
    assert!(!summary.contains("<b>"));
    assert!(!summary.contains("[+999"));
}

#[test]
fn news_summarize_rejects_empty_text_over_stdio() {
    let client = McpClient::connect(McpConfig {
        label: "news".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["news-mcp".into()],
        env: Vec::new(),
        cwd: None,
    })
    .expect("news-mcp");
    let result = client
        .call_tool("news_summarize", &json!({"title": "Только заголовок"}))
        .expect("ответ");
    assert_eq!(result["is_error"], true);
}
