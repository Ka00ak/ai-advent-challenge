# День 20 — результаты проверки оркестрации

Проверки без внешней сети: три настоящих stdio MCP-сервера
(`lab16 fixture-mcp` вместо GitHub, `lab16 news-mcp`, `lab16 results-mcp`),
NewsAPI подменён локальным HTTP-сервером, модель — сценарный `ChatClient`.

```sh
cargo test --test orchestration --test pipeline_mcp
```

Фактический результат:

```text
tests/orchestration.rs: 4 passed
  - duplicate_tool_names_are_qualified_and_routed_to_owner
  - tool_names_are_unique_when_servers_are_distinct
  - unavailable_server_does_not_hide_working_servers
  - agent_reports_missing_server_instead_of_fabricating

tests/pipeline_mcp.rs: 6 passed
  - pipeline_runs_github_news_and_results_over_three_mcp_servers
  - unavailable_github_server_keeps_news_branch_and_saves_partial_report
  - empty_news_search_keeps_github_branch_and_marks_news_unavailable
  - summarize_error_keeps_github_branch_and_saves_partial_report
  - save_error_reports_fifth_step_and_writes_no_file
  - disabled_tool_is_hidden_and_news_branch_stops
```

## Что подтверждено

1. **Единый список инструментов.** В каталоге одновременно находятся локальные
   `calculate`, `convert_currency`, `get_current_time`, инструменты GitHub
   (`search_repositories`, `list_issues`), NewsAPI (`news_*`) и Results
   (`results_*`).
2. **Маршрутизация по имени.** Два fixture-сервера с одинаковым
   `fixture_echo` дают имена `fixture_echo` и `beta__fixture_echo`. Вызов
   первого возвращает `server=alpha`, второго — `server=beta`; вызов
   `beta__search_repositories` возвращает репозитории `beta`.
3. **Длинный флоу.** Пайплайн делает `search_repositories` → два вызова
   `list_issues` (по числу fixture-репозиториев), параллельно `news_search` →
   два `news_summarize`, затем `results_save`. В сохранённом файле есть
   `Fixture repo`, `свежая issue`, `ВВП вырос` и `Экономика выросла на 3%`.
4. **Отказ сервера.** Без GitHub MCP ветка новостей доходит до конца, файл
   сохраняется со статусом «завершён с предупреждением» и разделом
   «Ветка GitHub · Недоступно». Слово `Fixture repo` в файле отсутствует —
   данные не выдуманы.
5. **Агент сообщает о недоступности.** Сценарная модель вызывает
   `search_repositories` при неподключённом GitHub; каталог возвращает
   `is_error=true` и «неизвестный инструмент», модель отвечает
   «GitHub MCP недоступен… Данные не выдумываю».
6. **Остальные инструменты работают.** При упавшем GitHub `news_summarize`
   по-прежнему возвращает саммари, а `fixture_echo` — ответ fixture-сервера.

## Живой прогон

С настоящим DeepSeek (ключ в `DEEPSEEK_API_KEY`, NewsAPI подменён, GitHub —
fixture, news/results — настоящие stdio MCP):

```sh
DEEPSEEK_API_KEY=... cargo test --test pipeline_live -- --ignored --nocapture
```

Фактический результат:

```text
running 1 test
test live_deepseek_pipeline_with_three_mcp_servers ... ok
test result: ok. 1 passed; 0 failed; ... finished in 14.19s
```

Тест проверяет пять инструментов, общий файл и HTTP-обмены в
`PipelineSink`. В обычном `cargo test` он помечен `#[ignore]` и не требует
сети.

## Проверка настоящего GitHub MCP

```sh
cargo run -- mcp tools
cargo run -- mcp call search_repositories '{"query":"stars:>1000","perPage":2,"page":1}'
cargo run -- mcp call list_issues '{"owner":"rust-lang","repo":"rust","state":"open","sort":"updated","direction":"desc","per_page":3}'
```

Фактически: `github-mcp-server 0.6.2`, протокол `2024-11-05`, 26 инструментов,
включая `search_repositories` и `list_issues`. `search_repositories` вернул
`total_count = 66863` и массив `items` (`codecrafters-io/build-your-own-x`,
`sindresorhus/awesome`), `list_issues` — массив настоящих issue с `number`,
`title`, `updated_at` и `pull_request` у PR. Парсеры пайплайна читают именно
эти поля, а PR отфильтровывают.
