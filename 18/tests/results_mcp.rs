//! Живой тест локального `results-mcp` без сети: поднимает настоящий
//! stdio-сервер и проверяет сохранение, чтение и список файлов.

use lab16::mcp::{McpClient, McpConfig};
use lab16::results_mcp;
use lab16::servers::{ServerConfig, ServerManager};
use serde_json::json;
use std::collections::BTreeMap;

fn results_server_config(directory: &std::path::Path) -> ServerConfig {
    ServerConfig {
        label: "results".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["results-mcp".into()],
        env: BTreeMap::from([(
            "LAB18_SCHEDULER_DIR".to_string(),
            directory.display().to_string(),
        )]),
        auto_connect: true,
    }
}

#[test]
fn results_mcp_saves_and_reads_through_stdio() {
    let directory = tempfile::tempdir().unwrap();
    let config = McpConfig {
        label: "results".into(),
        command: env!("CARGO_BIN_EXE_lab16").into(),
        args: vec!["results-mcp".into()],
        env: vec![(
            "LAB18_SCHEDULER_DIR".into(),
            directory.path().display().to_string(),
        )],
        cwd: None,
    };
    let client = McpClient::connect(config).expect("results-mcp должен подключиться");

    let names: Vec<String> = client
        .tools()
        .iter()
        .map(|tool| tool.name.clone())
        .collect();
    assert!(names.contains(&"results_save".to_string()));
    assert!(names.contains(&"results_read".to_string()));
    assert!(names.contains(&"results_list".to_string()));

    let saved = client
        .call_tool(
            "results_save",
            &json!({
                "name": "2026-11-30_12-00-00.md",
                "content": "# Результат\n\nТекст"
            }),
        )
        .expect("results_save");
    assert_eq!(saved["name"], "2026-11-30_12-00-00.md");

    let read = client
        .call_tool("results_read", &json!({"name": "2026-11-30_12-00-00.md"}))
        .expect("results_read");
    assert_eq!(read["content"], "# Результат\n\nТекст");

    let listed = client
        .call_tool("results_list", &json!({}))
        .expect("results_list");
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["files"][0]["name"], "2026-11-30_12-00-00.md");

    assert!(directory.path().join("2026-11-30_12-00-00.md").exists());

    let rejected = client
        .call_tool(
            "results_save",
            &json!({"name": "../escape.md", "content": "нельзя"}),
        )
        .expect("MCP-ответ");
    assert_eq!(
        rejected["is_error"], true,
        "выход за пределы каталога запрещён"
    );
}

#[test]
fn server_manager_and_catalog_use_results_mcp() {
    let directory = tempfile::tempdir().unwrap();
    let mut manager = ServerManager::with_path(directory.path().join("mcp.json"));
    manager
        .add(results_server_config(directory.path()))
        .expect("конфигурация results");
    let errors = manager.connect_auto();
    assert!(errors.is_empty(), "errors: {errors:?}");

    let catalog = manager.catalog();
    assert!(results_mcp::is_ready(&catalog));
    let saved = results_mcp::save_via_mcp(&catalog, "run.md", "# Ответ\n\nтекст")
        .expect("save через каталог");
    assert_eq!(saved.name, "run.md");
    let read = results_mcp::read_via_mcp(&catalog, &saved.name).expect("read через каталог");
    assert_eq!(read.content, "# Ответ\n\nтекст");
    assert!(results_mcp::read_via_mcp(&catalog, "missing.md").is_err());
}
