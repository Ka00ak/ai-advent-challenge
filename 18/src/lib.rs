//! День 18 — планировщик фоновых задач поверх агента и MCP Дня 17.
//!
//! Локальные инструменты (`calculate`, `get_current_time`, `convert_currency`)
//! и инструменты всех подключённых MCP-серверов попадают в один каталог.
//! Агент получает их схемы в теле запроса к модели, сам выбирает инструмент
//! и аргументы, а исполнение внешнего инструмента уходит в MCP-сервер.
//! Вкладка `3 MCP` показывает серверы и позволяет подключать их в рантайме.
//! Вкладка `4 Планировщик` запускает несколько фоновых задач по расписанию,
//! а файлы результатов сохраняет и читает локальный MCP-сервер `results-mcp`.

pub mod agent;
pub mod catalog;
pub mod cli;
pub mod domain;
pub mod llm;
pub mod mcp;
pub mod news_mcp;
pub mod results_mcp;
pub mod scheduler;
pub mod servers;
pub mod settings;
pub mod tools;
pub mod tui;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
