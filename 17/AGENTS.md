# AGENTS.md — реализация Дня 17

Ты работаешь над **Днём 17: управление MCP-серверами** на **Rust + ratatui**.
Источник истины — `README.md`, `docs/16-mcp.md`, `docs/17-mcp-manager.md`,
`docs/17-news-mcp.md`.

## 1. Жёсткие требования

- MCP-клиент — официальный Rust SDK `rmcp` (stdio, `TokioChildProcess`).
- MCP-серверы — GitHub MCP (`@modelcontextprotocol/server-github`) и
  локальный NewsAPI MCP (`lab16 news-mcp`, три инструмента `news_*`).
- NewsAPI-ключ берётся только из `NEWS_API_KEY`; не писать его в
  `mcp-servers.json`, аргументы процесса и логи.
- Локальные инструменты — из Дня 6: `calculate`, `get_current_time`,
  `convert_currency`.
- Схемы локальных и MCP-инструментов уходят в один запрос к модели; модель
  сама выбирает инструмент и аргументы.
- Вызов MCP-инструмента выполняется через MCP, результат возвращается модели
  как `tool`-сообщение.
- Тело запроса к модели печатается в CLI и показывается на вкладке API.
- В TUI **ровно три вкладки**: `1 Чат`, `2 API` и `3 MCP`. Не добавлять
  другие экраны.
- Вкладка `3 MCP` умеет показывать серверы, их статус и инструменты,
  подключать/отключать сервер, добавлять и удалять записи. Список серверов
  хранится прямо в проекте — `mcp-servers.json` (или `LAB17_MCP_CONFIG`).
- UI и сообщения — на русском.
- Тесты не должны требовать сети по умолчанию. Живой NewsAPI-тест —
  `#[ignore]`; GitHub/News MCP вручную проверяются через `cargo run -- tui`
  (вкладка `3 MCP`) и `cargo run -- mcp tools`.

## 2. Гейт

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build
cargo test
```

## 3. Полезные команды

```sh
cargo run -- tui
cargo run -- mcp tools
cargo run -- mcp call search_repositories '{"query":"repo:rust-lang/rust","perPage":1}'
cargo run -- chat "..."
cargo run -- news-mcp           # локальный NewsAPI MCP по stdio
NEWS_API_KEY=... cargo test news_mcp::tests::live_news_search -- --ignored --nocapture
LAB16_MCP_DISABLE=1 cargo run -- tui
```

## 4. Перед изменениями

1. Прочитай `docs/16-mcp.md`, `docs/17-mcp-manager.md`,
   `docs/17-news-mcp.md`.
2. Проверь, что новые инструменты попадают и в `schemas()`, и в `execute()`.
3. Не логируй API-ключи, `NEWS_API_KEY` и GitHub-токены в request body/логи.
4. Добавь unit/integration-тест вместе с изменением.
5. Обнови трассировку и, при необходимости, `docs/results/`.
