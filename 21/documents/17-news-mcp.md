# День 17 — локальный NewsAPI MCP-сервер

## 1. Задача

Добавить к ассистенту второй MCP-сервер рядом с GitHub MCP:

- локальный stdio-сервер внутри проекта;
- доступ к [NewsAPI](https://newsapi.org) по ключу `NEWS_API_KEY`;
- инструменты для поиска новостей, главных новостей, источников и саммари
  одной статьи;
- одновременная работа GitHub MCP и News MCP в одном запросе к модели.

## 2. Почему сервер запускается как `lab16 news-mcp`

Сервер реализован на том же бинарнике, что и TUI, отдельной подкомандой:

```sh
cargo run -- news-mcp        # stdio MCP-сервер, вручную обычно не нужен
```

В `mcp-servers.json` используется подстановка `{exe}`:

```json
{
  "label": "news",
  "command": "{exe}",
  "args": ["news-mcp"],
  "env": {},
  "auto_connect": true
}
```

`{exe}` заменяется на путь текущего бинарника (`target/debug/lab16` при
`cargo run` или установленный бинарник). Поэтому:

- не нужно отдельно собирать второй executable;
- не нужно прописывать абсолютный путь к `target/debug`;
- сервер наследует окружение родительского процесса, включая `NEWS_API_KEY`.

Подкоманда скрыта из `--help`, чтобы не путать пользователя.

## 3. Инструменты

| Инструмент | NewsAPI endpoint | Параметры |
|---|---|---|
| `news_search` | `/v2/everything` | `query` (обязателен), `language`, `sort_by`, `from`, `to`, `page_size`, `page` |
| `news_top_headlines` | `/v2/top-headlines` | `country`, `category`, `query`, `page_size`, `page` |
| `news_sources` | `/v2/sources` | `category`, `language`, `country` |
| `news_summarize` | без сети | `title` (обязателен), `description`, `content`, `url`, `source`, `published_at`, `max_sentences` |

`news_summarize` — extractive-саммари одной новости. Он не вызывает модель и
не ходит в NewsAPI: очищает HTML и маркер `[+… chars]`, делит текст на
предложения и оставляет 1–5 (по умолчанию 3). Если ни `description`, ни
`content` не переданы или текст пустой, инструмент возвращает ошибку — это
важно для пайплайна Дня 19, который не должен сохранять выдуманные саммари.

Ограничения, проверяемые сервером:

- `page_size` — 1..100, по умолчанию 10;
- `page` — >= 1;
- `sort_by` — `relevancy`, `popularity`, `publishedAt`;
- для `top-headlines` нужен хотя бы один из `country`, `category`, `query`.

Ответы сжимаются, чтобы не раздувать контекст модели: у статей остаются
`title`, `description`, `url`, `published_at`, `source`, `author`, `content`;
у источников — `id`, `name`, `description`, `url`, `category`, `language`,
`country`.

## 4. Безопасность ключа

- ключ читается только из `NEWS_API_KEY`;
- в NewsAPI уходит заголовком `X-Api-Key`, не query-параметром;
- ключ не пишется в `mcp-servers.json`, аргументы процесса и логи;
- при отсутствии ключа сервер всё равно отвечает на `tools/list`, а вызовы
  возвращают `isError: true` с понятным сообщением.

Если нужен другой endpoint (например, mock для тестов), используется
`NEWS_API_BASE_URL`.

## 5. Архитектура

```text
lab16 news-mcp (NewsMcpServer)
  ServerHandler:
    get_info      → serverInfo {name: "news-mcp", version}
    list_tools    → news_search, news_top_headlines, news_sources, news_summarize
    call_tool     → run_tool → fetch → reqwest::Client → NewsAPI
                              → summarize (локально, без сети)
```

Клиентская сторона не менялась: `ServerManager` запускает оба процесса,
`ToolCatalog` собирает схемы GitHub MCP + News MCP + локальные инструменты.
Модель видит единый список и сама выбирает, какой сервер вызвать.

## 6. Проверка

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build
cargo test
```

Тесты News MCP без внешней сети:

- список и схемы четырёх инструментов;
- обязательный `query`, проверка `sort_by`, `page_size`, `page`;
- `top-headlines` требует фильтр;
- компактные ответы статей и источников;
- extractive-саммари: предложения, HTML, лимит, пустой текст;
- ошибка без `NEWS_API_KEY`;
- локальный HTTP-mock: проверка `X-Api-Key` и разбора ответа;
- интеграционный тест `tests/news_mcp.rs`: реальный процесс
  `lab16 news-mcp`, `initialize`, `tools/list` и `news_summarize` по stdio;
- интеграционный тест `tests/pipeline_mcp.rs`: реальные процессы
  `lab16 news-mcp` и `lab16 results-mcp`, `initialize`, `tools/list`,
  `tools/call` и весь пайплайн через `McpClient`.

Живой тест (нужны ключ и сеть):

```sh
NEWS_API_KEY=... cargo test news_mcp::tests::live_news_search -- --ignored --nocapture
```

Ручная проверка протокола:

```sh
cargo run -- news-mcp
# клиент TUI: вкладка 3 MCP → news → Enter
```

Фактический живой прогон двух серверов и локального `calculate`:
[`results/day17-news-live.md`](results/day17-news-live.md).

## 7. Трассировка

| # | Требование | Реализация | Проверка |
|---|---|---|---|
| 1 | Локальный MCP-сервер | `src/news_mcp.rs`, подкоманда `news-mcp` | stdio-проба init/tools/list; `cargo test news_mcp` |
| 2 | Доступ к NewsAPI | `reqwest::Client`, endpoints `/v2/everything`, `/v2/top-headlines`, `/v2/sources` | HTTP-mock-тест |
| 3 | Ключ из `NEWS_API_KEY` | `NewsMcpServer::from_env`, заголовок `X-Api-Key` | `missing_key_returns_tool_error_without_network` |
| 4 | Работа рядом с GitHub MCP | `ServerManager` подключает два клиента, `ToolCatalog` объединяет схемы | конфиг `mcp-servers.json`; тест `{exe}` |
| 5 | Параллельная доступность в одном запросе | обе записи `auto_connect: true`, общий `ToolCatalog` | смешанный запрос GitHub + News + `calculate` |
| 6 | Ошибки не ломают диалог | `CallToolResult::structured_error`, `is_error` | тесты News MCP; tool-loop агента |
| 7 | Саммари одной новости | `news_summarize` → `summarize_text`, без сети | `summarize_returns_short_text_without_network`, `summarize_rejects_empty_article_text`, `tests/news_mcp.rs`, `tests/pipeline_mcp.rs` |
