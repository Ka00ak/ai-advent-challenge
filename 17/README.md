# День 17 — MCP-серверы в TUI (Rust + ratatui)

Агент Дня 6 получил **MCP-клиент**: приложение поднимает MCP-серверы по
stdio, получает от них список инструментов и передаёт их схемы модели вместе
с локальными инструментами Дня 6. Модель сама выбирает имя и аргументы
инструмента; локальный вызов выполняет Rust-код, внешний — MCP-сервер.

В День 17 добавлена вкладка **`3 MCP`**: список настроенных серверов, их
состояние, команда запуска и инструменты. Сервер можно подключить и отключить
прямо в TUI, а также добавить новый или удалить существующий. Подключённые
серверы сразу попадают в каталог инструментов следующего запроса к модели.

**Стек:** Rust 2024 (1.88+), ratatui + crossterm, официальный Rust MCP SDK
[`rmcp`](https://crates.io/crates/rmcp) 3.11, tokio, reqwest (blocking, rustls),
clap, serde, chrono.

В TUI три вкладки:

```text
1 Чат · 2 API · 3 MCP
```

`1 Чат` — диалог с агентом. `2 API` — журнал HTTP-запросов к модели: слева
список запросов, справа **точное тело запроса** (включая схемы локальных
инструментов и всех подключённых MCP-серверов) и тело ответа. `3 MCP` —
менеджер серверов и их инструментов.

## Быстрый старт

Требуются Rust 1.88+, Node.js 20+ и `npx` (для запуска GitHub MCP-сервера),
а также ключ модели.

```sh
cd 17
cargo build

export DEEPSEEK_API_KEY=...
cargo run -- tui
```

MCP-диагностика:

```sh
# соединение + список инструментов GitHub MCP
cargo run -- mcp tools

# прямой вызов инструмента, который написал не я
cargo run -- mcp call search_repositories '{"query":"repo:rust-lang/rust","perPage":1}'
```

Смешанная задача (MCP + локальный `calculate`) в CLI; печатает тело каждого
запроса к модели:

```sh
cargo run -- chat "Через GitHub MCP найди количество репозиториев по запросу \
'modelcontextprotocol rust' (search_repositories). Возьми total_count и с помощью \
локального calculate посчитай total_count * 3. Ответь коротко."
```

Фактический результат:

```text
→ вызов инструмента search_repositories [mcp] {"query": "modelcontextprotocol rust", "perPage": 1}
← результат search_repositories [mcp] {"incomplete_results":false,...,"total_count":31}
→ вызов инструмента calculate [local] {"expression": "31 * 3"}
← результат calculate [local] {"expression":"31 * 3","result":93.0}

=== Ответ ===
total_count = 31, 31 * 3 = 93.
```

## Что происходит под капотом

```text
GitHub MCP server (npx @modelcontextprotocol/server-github)
        │  stdio JSON-RPC
        ▼
rmcp::TokioChildProcess → McpClient (connect, list_all_tools, call_tool)
        │
        ├── 26 схем MCP ─┐
        │                ├── ToolCatalog.schemas() → ChatRequest.tools[29]
День 6: 3 схемы ─────────┘                             │
                                                       ▼
                                        DeepSeek Chat Completions
                                                       │ tool_calls
                                                       ▼
                             ToolCatalog.execute(name, arguments)
                               ├── local: calculator/time/currency
                               └── mcp:   McpClient.call_tool
                                                       │
                                                       ▼
                                  ChatMessage::tool_result → следующий запрос
```

- `src/mcp.rs` — MCP-клиент на `rmcp`: запуск дочернего процесса, initialize,
  `tools/list`, `tools/call`, `tools`-схемы, корректное закрытие.
- `src/catalog.rs` — единый каталог: 3 локальных инструмента + инструменты MCP,
  исполнение по имени.
- `src/agent.rs` — tool-loop Дня 6: схемы в запросе, выбор модели, результаты
  инструментов обратно в модель; каждый HTTP-обмен сохраняется в `Exchange`.
- `src/llm.rs` — OpenAI-совместимые DTO, `build_body` с точным телом запроса.
- `src/tui.rs` — три вкладки, API-журнал с телом запроса, менеджер MCP.
- `src/servers.rs` — реестр MCP-серверов: JSON-конфигурация, подключение,
  отключение, добавление и удаление.
- `src/tools.rs` — локальные инструменты Дня 6: `calculate`,
  `get_current_time`, `convert_currency`.
- `src/cli.rs` — `tui`, `chat`, `mcp tools`, `mcp call`.

## Настройка

| Переменная / флаг | Назначение |
|---|---|
| `DEEPSEEK_API_KEY`, `KIMI_API_KEY`, `LAB16_API_KEY` | ключ модели |
| `LAB16_BASE_URL`, `LAB16_MODEL` | OpenAI-совместимый endpoint и модель |
| `GITHUB_PERSONAL_ACCESS_TOKEN` / `GITHUB_TOKEN` / `GH_TOKEN` | токен GitHub (необязателен для публичного чтения, расширяет лимиты) |
| `LAB16_MCP_COMMAND`, `LAB16_MCP_ARGS` | перекрыть команду GitHub-сервера в TUI и CLI |
| `LAB17_MCP_CONFIG` | другой путь к JSON-конфигурации серверов |
| `LAB16_MCP_DISABLE=1`, `--no-mcp` | оставить только локальные инструменты |
| `--require-mcp` | завершиться с ошибкой, если MCP не подключился |
| `--api-key-file PATH` | ключ модели из файла |

По умолчанию запускается:

```text
npx -y @modelcontextprotocol/server-github
```

Конфигурация лежит прямо в проекте — [`mcp-servers.json`](mcp-servers.json).
Файл редактируется вкладкой `3 MCP` и перезаписывается при добавлении,
удалении, подключении и отключении сервера:

```json
{
  "version": 1,
  "servers": [
    {
      "label": "github",
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {},
      "auto_connect": true
    }
  ]
}
```

Токены лучше не записывать в файл: сервер наследует окружение процесса,
поэтому достаточно экспортировать `GITHUB_PERSONAL_ACCESS_TOKEN`.
Подключение и отключение сервера в TUI обновляют `auto_connect`, так что
выбор сохраняется между запусками.

Можно подключить официальный бинарник GitHub MCP:

```sh
LAB16_MCP_COMMAND=/path/to/github-mcp-server \
LAB16_MCP_ARGS=stdio \
cargo run -- mcp tools
```

## TUI

| Клавиши | Действие |
|---|---|
| `1`, `2`, `3` | переключить вкладку (Чат / API / MCP) |
| `Tab` | в чате открыть API; в API перейти к телу/списку |
| `i` / `Enter` | начать ввод сообщения |
| `Enter` | отправить; `Esc` — выйти из ввода |
| `↑↓`, `PgUp/PgDn`, `Home/End` | прокрутка чата или списка инструментов MCP |
| `c` | очистить чат или API-журнал текущей вкладки |
| в API: `↑↓` | выбрать запрос |
| в API: `Tab`/`Enter` | перейти к телу |
| в API: `←→` | запрос / ответ |
| в MCP: `↑↓` | выбрать сервер |
| в MCP: `Enter` | подключить / отключить сервер |
| в MCP: `a` | добавить сервер (метка, команда, аргументы) |
| в MCP: `d`, затем `y` | удалить сервер |
| в MCP: `PgUp/PgDn`, `Home/End` | прокрутка инструментов |
| в форме MCP: `Tab`/`↑↓` | перейти к следующему/предыдущему полю |
| в форме MCP: `Enter` | сохранить (на последнем поле); `Esc` — отмена |
| `q`, `Ctrl+C` | выход |

В шапке видно модель, число подключённых серверов и общее число их
инструментов. В API-вкладке тело запроса переносится по ширине и
прокручивается по вертикали. Подключение MCP-сервера идёт в фоновом потоке,
поэтому интерфейс не блокируется.

## Проверка

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build
cargo test
```

- 35 unit-тестов, все без сети;
- тесты реестра серверов: JSON round-trip, добавление/удаление, пустой реестр;
- тесты TUI: три вкладки, форма добавления сервера, отрисовка списка и
  инструментов;
- живая проверка GitHub MCP выполняется вручную:

```sh
cargo run -- mcp tools
```

Фактический живой прогон Дня 16: `github-mcp-server 0.6.2`, протокол
`2024-11-05`, **26 инструментов**, `search_repositories` вернул
`rust-lang/rust`. Подробности: [`docs/16-mcp.md`](docs/16-mcp.md),
[`docs/17-mcp-manager.md`](docs/17-mcp-manager.md),
[`docs/results/day16-live.md`](docs/results/day16-live.md).

## Ограничения

- Пакет `@modelcontextprotocol/server-github` архивный и запускается без
  токена с лимитами GitHub API; для записи/приватных данных нужен токен.
- В запрос уходят схемы всех инструментов всех подключённых серверов: это
  заметный объём (≈5,8 тыс. токенов для одного GitHub MCP). Фильтрация
  набора — следующий шаг.
- MCP-вызов синхронно мостится в tokio-runtime; подключение выполняется в
  worker-потоке TUI, поэтому интерфейс не блокируется.
- Аргументы в форме добавления разделяются по пробелам; кавычки и пробелы
  внутри аргумента пока не поддерживаются.
- В JSON-конфигурации хранятся команда и аргументы, но не токены: сервер
  наследует окружение процесса.
- История чата живёт в памяти процесса; между запусками сохраняется только
  список MCP-серверов.

## Result

https://github.com/user-attachments/assets/5f9700f1-f220-4e87-b544-3eb6fb5dbaed

https://github.com/user-attachments/assets/2d32ad05-db0c-4924-9665-d62e6bc9392e
