//! Интеграция локального NewsAPI MCP-сервера с настоящим stdio-протоколом.
//! Сеть не нужна: проверяются initialize и tools/list.

use lab16::mcp::{McpClient, McpConfig};

fn connect() -> McpClient {
    let exe = env!("CARGO_BIN_EXE_lab16");
    McpClient::connect(McpConfig::command(
        "news",
        exe,
        vec!["news-mcp".to_string()],
    ))
    .expect("News MCP должен запускаться как lab16 news-mcp")
}

#[test]
fn news_mcp_lists_three_tools() {
    let client = connect();
    assert_eq!(client.server().name, "news-mcp");
    let names: Vec<&str> = client
        .tools()
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["news_search", "news_top_headlines", "news_sources"]
    );
    assert!(client.has_tool("news_search"));
    assert_eq!(client.schemas().len(), 3);
}
