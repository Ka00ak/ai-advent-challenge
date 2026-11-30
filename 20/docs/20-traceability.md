# День 20 — трассировка требований

| Требование | Реализация | Проверка |
|---|---|---|
| Минимум 3 MCP-сервера, хотя бы один чужой | `mcp-servers.json`, `ServerConfig::github/news/results`, `default_configs()` | `servers::tests::project_config_is_valid`, `default_config_is_github` |
| Инструменты всех серверов в одном списке | `ToolCatalog::with_clients`, `schemas()` | `orchestration::tool_names_are_unique_when_servers_are_distinct` |
| Маршрутизация по имени в нужное соединение | `ToolCatalog::routes`, `execute_real` | `orchestration::duplicate_tool_names_are_qualified_and_routed_to_owner` |
| Одинаковые имена на разных серверах | `server__tool`, `ToolSchema.server` | тот же тест; `catalog::tests::qualified_name_keeps_original_tool_for_empty_mode` |
| Поднять и закрыть все соединения | `McpClient::connect`, `TokioChildProcess`, `Drop`, `ServerManager::disconnect_all` | `mcp`/`servers` тесты; интеграционные тесты поднимают по 3 сервера |
| Агент выбирает инструмент и ведёт длинный флоу | `system_prompt(catalog)`, `Agent::run`, `pipeline::run_pipeline` | `pipeline_mcp::pipeline_runs_github_news_and_results_over_three_mcp_servers` |
| Ветка 1: 10 репозиториев → 3 issue на репозиторий | `repositories_arguments`, `issues_arguments`, `parse_repositories`, `parse_issues` | `pipeline` unit-тесты, `pipeline_mcp` |
| Ветка 2: новости экономики → саммари | `search_arguments*`, `summarize_arguments` | `pipeline` unit-тесты, `pipeline_mcp` |
| Ветки параллельны, шаг 5 ждёт обе | `std::thread::scope`, `PipelineSink` | `pipeline::tests::success_runs_two_parallel_branches_then_saves` |
| Общий файл с репозиториями/issue и новостями | `build_markdown`, `result_file_name`, `results_save` | `pipeline_mcp::pipeline_runs_...` читает файл через `results_read` |
| Отказ одного сервера не ломает остальные | `connect_auto` продолжает, `execute` возвращает `is_error` | `orchestration::unavailable_server_does_not_hide_working_servers` |
| Агент сообщает о недоступности, не выдумывает | системный промпт, tool-ошибка | `orchestration::agent_reports_missing_server_instead_of_fabricating` |
| Частичный отчёт при падении ветки | `PipelineStatus::Partial`, `warnings`, раздел «Недоступно» | `pipeline_mcp::unavailable_github_server_keeps_news_branch_and_saves_partial_report` |
| Только реальные HTTP-запросы в `2 API` | `TuiPipelineSink` + `PipelineExchange { step }` | `tui::tests::pipeline_model_requests_are_visible_in_api_tab` |
| Пауза, продолжение, сброс | `PipelineControl`, `PipelineState`, поколения | `pipeline`/`tui` тесты |
| Режимы `вкл/выкл/пусто/ошибка` | `ToolMode`, `catalog.execute`, `empty_result` | `catalog` тесты, `pipeline_mcp::disabled_tool...` |
