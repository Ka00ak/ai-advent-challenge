# День 17 — живой прогон GitHub MCP + NewsAPI MCP + local calculate

Дата: 2026-11-30. Ключи не печатались; `NEWS_API_KEY` взят из окружения
пользователя, GitHub MCP запущен без токена.

Запрос:

> Через `news_search` найди 2 свежие новости про Rust (language=ru,
> page_size=2). Через GitHub MCP найди total_count репозиториев по запросу
> rust (`search_repositories`, perPage=1). С помощью `calculate` посчитай
> total_count * 2. Ответь коротко: заголовки новостей, ссылки и результат
> вычисления.

Фактический ход:

```text
GitHub MCP Server running on stdio
→ вызов инструмента news_search [mcp] {"query": "Rust", "language": "ru", "page_size": 2, "sort_by": "publishedAt"}
← результат news_search [mcp] {"articles":[... 2 статьи ...]}

→ вызов инструмента search_repositories [mcp] {"query": "rust", "perPage": 1}
← результат search_repositories [mcp] {"incomplete_results":false,...,"total_count":731196}

→ вызов инструмента calculate [local] {"expression": "731196 * 2"}
← результат calculate [local] {"expression":"731196 * 2","result":1462392.0}

=== Ответ ===
**Новости про Rust (ru, 2 свежие):**
1. «Я сделал игру про селекцию гуппи...» — Pikabu.ru, 28.11.2026
2. «ArtCraft Launcher: 17 бесплатных альтернатив...» — Comss.ru, 28.11.2026

**GitHub:** total_count по запросу `rust` = 731 196 репозиториев.
**Вычисление:** 731196 × 2 = 1 462 392.
```

Итог: в одном ходе агент вызвал инструменты **двух разных MCP-серверов**
(`news_search` из News MCP и `search_repositories` из GitHub MCP) и локальный
`calculate`. Схемы всех серверов были в одном запросе к модели.

Отдельный живой тест NewsAPI:

```sh
NEWS_API_KEY=... cargo test news_mcp::tests::live_news_search -- --ignored --nocapture
# test result: ok. 1 passed
```
