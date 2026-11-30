# День 17 — MCP-серверы в TUI (Rust + ratatui)

Агент Дня 6 получил **MCP-клиент**: приложение поднимает MCP-серверы по
stdio, получает от них список инструментов и передаёт их схемы модели вместе
с локальными инструментами Дня 6. Модель сама выбирает имя и аргументы
инструмента; локальный вызов выполняет Rust-код, внешний — MCP-сервер.

В День 17 добавлена вкладка **`3 MCP`**: список настроенных серверов, их
состояние, команда запуска и инструменты. Сервер можно подключить и отключить
прямо в TUI, а также добавить новый или удалить существующий. Подключённые
серверы сразу попадают в каталог инструментов следующего запроса к модели.

По умолчанию одновременно работают два MCP-сервера:

- **GitHub MCP** — репозитории, файлы, issue, коммиты;
- **NewsAPI MCP** — локальный stdio-сервер `lab16 news-mcp`, который даёт
  `news_search`, `news_top_headlines` и `news_sources` через
  [newsapi.org](https://newsapi.org). Ключ читается из `NEWS_API_KEY`.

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
export NEWS_API_KEY=...        # ключ с https://newsapi.org
cargo run -- tui
```

`NEWS_API_KEY` нужен только NewsAPI MCP-серверу. Если ключ не задан, сервер
всё равно подключается и показывает инструменты, но их вызовы возвращают
понятную ошибку.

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

## NewsAPI MCP

Локальный сервер запускается той же командой `lab16`, но в режиме
`news-mcp`; в `mcp-servers.json` это записывается так:

```json
{
  "label": "news",
  "command": "{exe}",
  "args": ["news-mcp"],
  "env": {},
  "auto_connect": true
}
```

`{exe}` подставляется в путь текущего бинарника, поэтому не нужно вручную
указывать `target/debug/lab16`.

Инструменты:

| Инструмент | NewsAPI endpoint | Назначение |
|---|---|---|
| `news_search` | `/v2/everything` | поиск по ключевым словам, языку, датам, сортировке |
| `news_top_headlines` | `/v2/top-headlines` | главные новости по стране, категории или запросу |
| `news_sources` | `/v2/sources` | список источников и их id |

Пример смешанной задачи GitHub + NewsAPI:

```sh
cargo run -- chat "Через news_search найди 3 свежие новости про Rust \
(language=ru, page_size=3). Через GitHub MCP найди total_count репозиториев \
по запросу 'rust'. С помощью calculate посчитай, во сколько раз total_count \
больше числа новостей. Ответь коротко."
```

Ключ уходит в NewsAPI только заголовком `X-Api-Key`; он не печатается,
не попадает в аргументы процесса и не сохраняется в `mcp-servers.json`.

Живой тест сервера:

```sh
NEWS_API_KEY=... cargo test news_mcp::tests::live_news_search -- --ignored --nocapture
```

Фактический смешанный прогон: `news_search` + `search_repositories` +
`calculate` в одном ходе, `total_count = 731196`, `731196 * 2 = 1462392`.
Подробности: [`docs/results/day17-news-live.md`](docs/results/day17-news-live.md).

## Что происходит под капотом

```text
GitHub MCP (npx @modelcontextprotocol/server-github)   News MCP (lab16 news-mcp)
        │ stdio JSON-RPC                                      │ stdio JSON-RPC
        └──────────────┬──────────────────────────────────────┘
                       ▼
        rmcp::TokioChildProcess → два McpClient
                       │
        ├── GitHub: 26 схем ─┐
        ├── News:    3 схемы ├── ToolCatalog.schemas() → ChatRequest.tools[32]
День 6: 3 схемы ────────────┘                              │
                                                           ▼
                                            DeepSeek Chat Completions
                                                           │ tool_calls
                                                           ▼
                                 ToolCatalog.execute(name, arguments)
                                   ├── local: calculator/time/currency
                                   ├── github: GitHub MCP call_tool
                                   └── news:   News MCP call_tool
                                                           │
                                                           ▼
                                      ChatMessage::tool_result → следующий запрос
```

- `src/mcp.rs` — MCP-клиент на `rmcp`: запуск дочернего процесса, initialize,
  `tools/list`, `tools/call`, `tools`-схемы, корректное закрытие.
- `src/news_mcp.rs` — локальный NewsAPI MCP-сервер: три инструмента,
  HTTP-клиент NewsAPI, ключ из `NEWS_API_KEY`.
- `src/catalog.rs` — единый каталог: 3 локальных инструмента + инструменты всех
  подключённых MCP-серверов, исполнение по имени.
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
| `NEWS_API_KEY` | ключ [NewsAPI](https://newsapi.org) для локального `news-mcp` |
| `NEWS_API_BASE_URL` | другой base URL NewsAPI (по умолчанию `https://newsapi.org`) |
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
    },
    {
      "label": "news",
      "command": "{exe}",
      "args": ["news-mcp"],
      "env": {},
      "auto_connect": true
    }
  ]
}
```

`{exe}` заменяется на путь текущего бинарника `lab16`; так локальный
NewsAPI-сервер запускается без привязки к `target/debug`.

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
| `↑↓`, `PgUp/PgDn`, `Home/End` | прокрутка чата, инструментов или JSON-конфига MCP |
| `c` | очистить чат или API-журнал текущей вкладки |
| в API: `↑↓` | выбрать запрос |
| в API: `Tab`/`Enter` | перейти к телу |
| в API: `←→` | запрос / ответ |
| в MCP: `↑↓` | выбрать сервер (фокус на списке) или прокрутить активную панель |
| в MCP: `Enter` | подключить / отключить сервер |
| в MCP: `a` | добавить сервер (метка, команда, аргументы) |
| в MCP: `d`, затем `y` | удалить сервер |
| в MCP: `Tab` | переключить фокус: список → инструменты → JSON-конфиг |
| в MCP: `PgUp/PgDn`, `Home/End` | прокрутка активной панели; из списка — инструменты |
| в MCP: `Esc` | вернуть фокус на список серверов |
| колесо мыши | прокрутка чата, API-тела или активной панели MCP |
| в форме MCP: `Tab`/`↑↓` | перейти к следующему/предыдущему полю |
| в форме MCP: `Enter` | сохранить (на последнем поле); `Esc` — отмена |
| `q`, `Ctrl+C` | выход |

В шапке видно модель, число подключённых серверов и общее число их
инструментов. В API-вкладке тело запроса и ответ показаны с подсветкой
JSON: ключи, строки, числа и литералы различаются по цвету; длинные строки
переносятся по ширине и прокручиваются по вертикали. В MCP-вкладке справа
внизу виден текущий `mcp-servers.json` (тоже с подсветкой), поэтому
добавление, удаление и переключение `auto_connect` сразу отражаются в JSON.
Фокус переключается по `Tab`; когда он на инструментах или конфиге, `↑↓` и
`PgUp/PgDn` прокручивают панель, а на списке серверов — выбирают запись.
Колесо мыши прокручивает активную панель. Подключение MCP-сервера идёт в
фоновом потоке, поэтому интерфейс не блокируется.

## Проверка

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build
cargo test
```

- 51 unit-тест и 1 интеграционный тест без внешней сети; 1 живой тест
  NewsAPI помечен `#[ignore]`;
- интеграционный тест `tests/news_mcp.rs` поднимает настоящий
  `lab16 news-mcp` и проверяет `initialize` + `tools/list`;
- тесты реестра серверов: JSON round-trip, добавление/удаление, пустой реестр,
  подстановка `{exe}`;
- тесты News MCP: схемы трёх инструментов, параметры запросов, компактные
  ответы, заголовок `X-Api-Key`, ошибка без ключа, локальный HTTP-mock;
- тесты TUI: три вкладки, форма добавления сервера, отрисовка списка и
  инструментов, подсветка JSON и панель конфигурации MCP;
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
- NewsAPI Developer-план ограничен по числу запросов в сутки и отдаёт
  новости с задержкой; для production нужен подходящий тариф.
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
