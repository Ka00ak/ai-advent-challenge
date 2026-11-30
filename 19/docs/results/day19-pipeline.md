# День 19 — фактический прогон пайплайна через LLM и MCP

Живой NewsAPI-ключ и DeepSeek для этого прогона не использовались: NewsAPI
подменён локальным HTTP-сервером, а вместо DeepSeek стоит сценарный
`ChatClient`, который берёт инструмент и аргументы из промпта пайплайна. При
этом `lab16 news-mcp`, `lab16 results-mcp` и `Agent` — настоящие.

```sh
cargo test --test pipeline_mcp -- --nocapture
```

```text
running 5 tests
test empty_search_stops_before_summarize_and_save ... ok
test summarize_error_stops_before_save ... ok
test save_error_reports_third_step ... ok
test disabled_tool_is_hidden_and_pipeline_stops_on_it ... ok
test pipeline_runs_llm_and_mcp_search_summarize_save ... ok

test result: ok. 5 passed; 0 failed; 0 ignored
```

## Сценарий 1 — успешная цепочка

Мок NewsAPI вернул две статьи. Пайплайн сделал четыре хода LLM:

```text
шаг 1: LLM → news_search
шаг 2: LLM → news_summarize (статья 1)
шаг 2: LLM → news_summarize (статья 2)
шаг 3: LLM → results_save
```

На каждый шаг пришлось два HTTP-обмена с моделью: запрос → `tool_calls` →
запрос с `tool`-результатом → финальный ответ. `results_read` вернул файл
`pipeline-2026-11-30_12-00-00.md`; в нём оба заголовка, источники, ссылки и
оба саммари. Итог:

```text
пайплайн завершён: саммари 2/2 новостей сохранены в pipeline-2026-11-30_12-00-00.md
```

## Сценарий 2 — пустой поиск

```text
режим news_search: пусто
```

Пайплайн пробует окна 24 часа, 48 часов, «последние доступные» и «любой
язык». Во всех режим `пусто` возвращает `articles: []`, поэтому модель
вызывается четыре раза, но шаг 2 не стартует:

```text
шаг 1: остановлен
причина: поиск вернул пустой список новостей — шаг 2 (саммари) не запускается.
         Проверены окна: последние 24 часа: 0 статей; последние 48 часов: 0 статей; …
шаги 2, 3: ожидают
news_summarize / results_save: не вызывались
```

## Сценарий 3 — ошибка второго инструмента

```text
режим news_summarize: ошибка
```

Результат:

```text
шаг 1: выполнен, найдено 1
шаг 2: остановлен
причина: саммари статьи 1/1 «Новость» не получено:
         искусственная ошибка инструмента «news_summarize» (режим проверки цепочки);
         шаг 3 не запускается
шаг 3: ожидает
results_list: total = 0
```

## Сценарий 4 — ошибка сохранения

```text
режим results_save: ошибка
```

Результат:

```text
шаг 1: выполнен
шаг 2: выполнен
шаг 3: остановлен
причина: сохранение файла завершилось ошибкой:
         искусственная ошибка инструмента «results_save» (режим проверки цепочки)
results_list: total = 0
```

## Сценарий 5 — отключённый инструмент

```text
режим news_summarize: выкл
```

- `ToolCatalog::schemas()` больше не содержит `news_summarize`;
- прямой вызов возвращает ошибку «отключён пользователем»;
- пайплайн останавливается на шаге 2 и не вызывает `results_save`.

## Живой прогон с настоящим DeepSeek

```sh
DEEPSEEK_API_KEY=... cargo test --test pipeline_live -- --ignored --nocapture
```

```text
running 1 test
test live_deepseek_pipeline_with_mock_news ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; finished in 7.91s
```

В этом прогоне модель и MCP-серверы настоящие, NewsAPI подменён локальным
HTTP-сервером. DeepSeek получил четыре промпта, вызвал `news_search`,
`news_summarize` и `results_save`, а `AgentEvent::Exchange` зафиксировал
HTTP-обмены. Файл прочитан обратно через `results_read`; в нём есть заголовок,
саммари и ссылка.

## Ручная проверка в TUI

```sh
cargo run -- tui
```

1. `5` — вкладка «Пайплайн».
2. `r` — запуск; шаги подсвечиваются по мере выполнения.
3. `p` — пауза, повторное `p` — продолжение.
4. `Tab` до «Инструменты», `↑↓` — выбор, `Enter` — режим.
5. После остановки выберите шаг и прочитайте причину в «Деталях шага».
6. `x` — сброс.
7. Перейдите на `2` — в журнале появятся `П` (запуск/финиш) и `М` (каждый
   HTTP-запрос к модели). В `М` видно тело запроса, `tool_calls` и
   `tool`-результаты MCP; в `П` — описание шагов и итог.
