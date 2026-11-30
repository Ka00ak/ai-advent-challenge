//! День 19 — композиция MCP-инструментов поверх агента, планировщика и TUI
//! Дня 18.
//!
//! Локальные инструменты (`calculate`, `get_current_time`, `convert_currency`)
//! и инструменты всех подключённых MCP-серверов попадают в один каталог.
//! Агент получает их схемы в теле запроса к модели, сам выбирает инструмент
//! и аргументы, а исполнение внешнего инструмента уходит в MCP-сервер.
//! Вкладка `3 MCP` показывает серверы и позволяет подключать их в рантайме.
//! Вкладка `4 Планировщик` запускает несколько фоновых задач по расписанию.
//! Вкладка `5 Пайплайн` выполняет автоматическую цепочку
//! `news_search → news_summarize → results_save` и останавливается на пустом
//! результате или ошибке. Каждый инструмент можно перевести в режим
//! «выкл / пусто / ошибка» и проверить поведение цепочки.

pub mod agent;
pub mod catalog;
pub mod cli;
pub mod domain;
pub mod llm;
pub mod mcp;
pub mod news_mcp;
pub mod pipeline;
pub mod results_mcp;
pub mod scheduler;
pub mod servers;
pub mod settings;
pub mod tools;
pub mod tui;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
