# День 19 — трассировка требований

| # | Требование | Реализация | Проверка |
|---|---|---|---|
| 1 | Ещё один инструмент News MCP `summarize` | `news_mcp::NewsMcpServer::summarize`, `news_summarize`, `summarize_text` | `exposes_four_news_tools`, `summarize_*`, `tests/pipeline_mcp.rs` |
| 2 | Вкладка пайплайна | `tui::Tab::Pipeline`, `draw_pipeline*` | `five_tabs_exist`, `render_shows_five_tabs`, `pipeline_events_render_steps_tools_and_details` |
| 3 | Запуск пайплайна | `App::begin_pipeline`, `start_pipeline`, `pipeline::run_pipeline` | `pipeline_tab_switches_modes_and_controls`, `tests/pipeline_mcp.rs` |
| 4 | Пауза и продолжение | `PipelineControl`, `PipelineState::set_paused`, `App::toggle_pipeline_pause` | `pipeline_begin_pause_resume_and_reset`, `pipeline_events_render_steps_tools_and_details` |
| 5 | Видны выполненные, текущий и будущие шаги | `PipelineStep::status`, `PipelineState::apply`, панель «Шаги пайплайна» | `state_tracks_current_step_and_pause`, `pipeline_events_render_steps_tools_and_details` |
| 6 | Детали шагов | `PipelineStep::{detail, log, error, duration_ms}`, `draw_pipeline_details` | `pipeline_events_render_steps_tools_and_details` |
| 7 | Шаг 1: новости по экономике за сутки | `pipeline::search_arguments`, `PIPELINE_QUERY`, `from/to` | `search_arguments_cover_last_24_hours`, `tests/pipeline_mcp.rs` |
| 8 | Шаг 2: саммари каждой новости | `run_pipeline` цикл по `articles`, `news_summarize` | `success_runs_three_tools_in_order_and_passes_summaries`, `tests/pipeline_mcp.rs` |
| 9 | Шаг 3: все саммари в один файл | `build_markdown`, `results_save` | `success_*`, чтение файла через `results_read` в `tests/pipeline_mcp.rs` |
| 10 | Все шаги через MCP | `ToolInvoker for ToolCatalog`, реальные `McpClient` в интеграционном тесте | `tests/pipeline_mcp.rs` |
| 11 | Пустой результат не запускает следующий шаг | проверки `articles.is_empty()`, `summary.is_empty()`, `name/bytes` | `empty_search_stops_before_summarize_and_save`, `empty_summary_stops_before_save`, `empty_save_result_is_not_success`, `tests/pipeline_mcp.rs` |
| 12 | Ошибка средней цепочки | `Err` из `ToolInvoker`, `fail(1, …)` | `summarize_error_stops_before_save`, `tests/pipeline_mcp.rs` |
| 13 | Понятно, где и почему остановились | `PipelineOutcome.message`, `PipelineStep.error`, статус `Failed` | `state_tracks_current_step_and_pause`, `tests/pipeline_mcp.rs` |
| 14 | Искусственно отключить/включить инструмент | `ToolMode::{Enabled,Disabled,Empty,Error}`, `ToolCatalog::set_mode`, вкладка `5 Пайплайн` | `disabled_tool_is_hidden_and_cannot_be_called`, `empty_and_error_modes_replace_real_call`, `disabled_tool_is_hidden_from_model_schema` |
| 15 | Режимы влияют и на чат | `ToolCatalog::schemas`, `ToolCatalog::execute` | `disabled_tool_is_hidden_and_cannot_be_called`, `empty_and_error_modes_replace_real_call` |
| 16 | UI на русском, клавиши | подписи, подсказки, `handle_pipeline_key` | TUI-тесты пайплайна |
| 17 | Нет сети в тестах по умолчанию | локальный HTTP-mock, `#[ignore]` для живого NewsAPI | `tests/pipeline_mcp.rs`, `live_news_search` |
| 18 | Пайплайн виден во вкладке `2 API` | `PipelineToolLogger`, `AppEvent::PipelineApi`, записи `П`/`М`, старт/финиш | `pipeline_calls_are_visible_in_api_tab`, `pipeline_tool_logger_sends_exchange_to_api_journal`, `failed_pipeline_call_exchange_has_error_status` |
