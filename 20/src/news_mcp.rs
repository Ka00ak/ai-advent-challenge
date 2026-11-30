//! Локальный MCP-сервер для NewsAPI (https://newsapi.org).
//!
//! Запускается по stdio командой `lab16 news-mcp`. Приложение подключает его
//! так же, как GitHub MCP, и получает четыре инструмента:
//! `news_search`, `news_top_headlines`, `news_sources` и `news_summarize`.
//!
//! Ключ читается только из `NEWS_API_KEY` и уходит в NewsAPI заголовком
//! `X-Api-Key`; в конфигурацию, аргументы и логи он не попадает.

use std::sync::Arc;
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, JsonObject,
    ListToolsResult, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};

const NEWS_BASE_URL: &str = "https://newsapi.org";
const DEFAULT_PAGE_SIZE: u32 = 10;
const MAX_PAGE_SIZE: u32 = 100;

pub struct NewsMcpServer {
    api_key: Option<String>,
    base_url: String,
    client: reqwest::Client,
}

impl NewsMcpServer {
    pub fn new(api_key: Option<String>, base_url: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(25))
            .user_agent(concat!(
                "lab17-news-mcp/",
                env!("CARGO_PKG_VERSION"),
                " (MCP stdio server)"
            ))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            api_key: api_key
                .map(|key| key.trim().to_string())
                .filter(|key| !key.is_empty()),
            base_url: base_url.into(),
            client,
        }
    }

    pub fn from_env() -> Self {
        let api_key = std::env::var("NEWS_API_KEY").ok();
        let base_url = std::env::var("NEWS_API_BASE_URL")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| NEWS_BASE_URL.into());
        Self::new(api_key, base_url)
    }

    pub fn tool_specs() -> Vec<Tool> {
        vec![
            Tool::new(
                "news_search",
                "Поиск новостей и статей через NewsAPI (/v2/everything). \
                 Возвращает заголовки, описания, ссылки, источники и даты. \
                 Используй для конкретных тем и ключевых слов.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Ключевые слова или фраза, например: \"Rust programming\""
                        },
                        "language": {
                            "type": "string",
                            "description": "Язык статей в ISO 639-1: ru, en, de и т.п."
                        },
                        "sort_by": {
                            "type": "string",
                            "enum": ["relevancy", "popularity", "publishedAt"],
                            "description": "Сортировка результатов"
                        },
                        "from": {
                            "type": "string",
                            "description": "Начало периода в ISO 8601, например 2026-11-01"
                        },
                        "to": {
                            "type": "string",
                            "description": "Конец периода в ISO 8601, например 2026-11-30"
                        },
                        "page_size": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": MAX_PAGE_SIZE,
                            "default": DEFAULT_PAGE_SIZE,
                            "description": "Сколько статей вернуть (1..100)"
                        },
                        "page": {
                            "type": "integer",
                            "minimum": 1,
                            "default": 1,
                            "description": "Номер страницы"
                        }
                    },
                    "required": ["query"]
                })),
            )
            .with_title("Поиск новостей"),
            Tool::new(
                "news_top_headlines",
                "Главные новости через NewsAPI (/v2/top-headlines). \
                 Можно выбрать страну, категорию или поисковый запрос.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "country": {
                            "type": "string",
                            "description": "Код страны из двух букв: ru, us, gb и т.п."
                        },
                        "category": {
                            "type": "string",
                            "enum": [
                                "business", "entertainment", "general", "health",
                                "science", "sports", "technology"
                            ],
                            "description": "Категория новостей"
                        },
                        "query": {
                            "type": "string",
                            "description": "Дополнительные ключевые слова"
                        },
                        "page_size": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": MAX_PAGE_SIZE,
                            "default": DEFAULT_PAGE_SIZE,
                            "description": "Сколько статей вернуть (1..100)"
                        },
                        "page": {
                            "type": "integer",
                            "minimum": 1,
                            "default": 1,
                            "description": "Номер страницы"
                        }
                    }
                })),
            )
            .with_title("Главные новости"),
            Tool::new(
                "news_sources",
                "Список доступных источников NewsAPI (/v2/sources). \
                 Помогает узнать id источников для фильтрации.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "category": {
                            "type": "string",
                            "enum": [
                                "business", "entertainment", "general", "health",
                                "science", "sports", "technology"
                            ],
                            "description": "Категория источников"
                        },
                        "language": {
                            "type": "string",
                            "description": "Язык источников: ru, en, de и т.п."
                        },
                        "country": {
                            "type": "string",
                            "description": "Код страны из двух букв: ru, us, gb и т.п."
                        }
                    }
                })),
            )
            .with_title("Источники новостей"),
            Tool::new(
                "news_summarize",
                "Сделать краткое саммари одной новости без обращения к сети. \
                 Принимает заголовок и текст статьи и возвращает 1–5 предложений \
                 на русском. Используй после news_search для каждой статьи перед \
                 сохранением результата.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "title": {
                            "type": "string",
                            "description": "Заголовок новости"
                        },
                        "description": {
                            "type": "string",
                            "description": "Краткое описание или лид новости"
                        },
                        "content": {
                            "type": "string",
                            "description": "Основной текст новости, если он есть"
                        },
                        "url": {
                            "type": "string",
                            "description": "Ссылка на источник"
                        },
                        "source": {
                            "type": "string",
                            "description": "Название источника"
                        },
                        "published_at": {
                            "type": "string",
                            "description": "Дата публикации в ISO 8601"
                        },
                        "max_sentences": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 5,
                            "default": 3,
                            "description": "Сколько предложений оставить в саммари"
                        }
                    },
                    "required": ["title"]
                })),
            )
            .with_title("Саммари новости"),
        ]
    }

    async fn run_tool(&self, name: &str, args: &JsonObject) -> CallToolResult {
        match name {
            "news_search" => match self.search(args).await {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            "news_top_headlines" => match self.top_headlines(args).await {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            "news_sources" => match self.sources(args).await {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            "news_summarize" => match self.summarize(args) {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            other => tool_error(format!("неизвестный инструмент «{other}»")),
        }
    }

    async fn search(&self, args: &JsonObject) -> Result<Value, String> {
        let params = search_params(args)?;
        let value = self.fetch("everything", params).await?;
        Ok(compact_articles(&value))
    }

    /// Локальное extractive-саммари: без сети и без модели. Берёт описание,
    /// затем текст статьи, очищает разметку и оставляет несколько первых
    /// содержательных предложений. Пустой текст — ошибка, чтобы пайплайн
    /// не сохранял выдуманное саммари.
    fn summarize(&self, args: &JsonObject) -> Result<Value, String> {
        let title = required_string(args, "title")?;
        let max_sentences = optional_u32(args, "max_sentences")?.unwrap_or(3);
        if !(1..=5).contains(&max_sentences) {
            return Err("max_sentences должен быть в диапазоне 1..5".into());
        }
        let description = optional_string(args, "description");
        let content = optional_string(args, "content");
        let source_text = match (description, content) {
            (Some(description), Some(content)) => {
                if content
                    .to_ascii_lowercase()
                    .contains(&description.to_ascii_lowercase())
                {
                    content
                } else {
                    format!("{description} {content}")
                }
            }
            (Some(description), None) => description,
            (None, Some(content)) => content,
            (None, None) => {
                return Err(
                    "недостаточно текста для саммари: передайте description или content".into(),
                );
            }
        };
        let summary = summarize_text(&source_text, max_sentences as usize);
        if summary.is_empty() {
            return Err("не удалось построить саммари: текст статьи пустой".into());
        }
        let sentences = summary.matches(['.', '!', '?', '。']).count().max(1);
        Ok(json!({
            "title": title,
            "summary": summary,
            "sentences": sentences,
            "characters": summary.chars().count(),
            "source": args.get("source").cloned().unwrap_or(Value::Null),
            "url": args.get("url").cloned().unwrap_or(Value::Null),
            "published_at": args.get("published_at").cloned().unwrap_or(Value::Null),
        }))
    }

    async fn top_headlines(&self, args: &JsonObject) -> Result<Value, String> {
        let params = top_headlines_params(args)?;
        let value = self.fetch("top-headlines", params).await?;
        Ok(compact_articles(&value))
    }

    async fn sources(&self, args: &JsonObject) -> Result<Value, String> {
        let params = sources_params(args)?;
        let value = self.fetch("sources", params).await?;
        Ok(compact_sources(&value))
    }

    async fn fetch(
        &self,
        endpoint: &str,
        params: Vec<(&'static str, String)>,
    ) -> Result<Value, String> {
        let key = self.api_key.as_deref().ok_or_else(|| {
            "NEWS_API_KEY не задан: экспортируйте ключ NewsAPI в окружение \
             перед запуском assistant"
                .to_string()
        })?;
        let url = format!("{}/v2/{}", self.base_url.trim_end_matches('/'), endpoint);
        let response = self
            .client
            .get(&url)
            .header("X-Api-Key", key)
            .query(&params)
            .send()
            .await
            .map_err(|error| format!("не удалось запросить NewsAPI: {error}"))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| format!("не удалось прочитать ответ NewsAPI: {error}"))?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            format!(
                "NewsAPI вернул не JSON (HTTP {status}): {error}; начало ответа: {}",
                truncate(&text, 240)
            )
        })?;
        if !status.is_success() || value.get("status").and_then(Value::as_str) == Some("error") {
            let code = value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("без описания");
            return Err(format!("NewsAPI: {message} (код {code}, HTTP {status})"));
        }
        Ok(value)
    }
}

impl ServerHandler for NewsMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("news-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Локальный MCP-сервер NewsAPI. Инструменты: news_search \
                 (/v2/everything), news_top_headlines (/v2/top-headlines), \
                 news_sources (/v2/sources), news_summarize (локальное саммари \
                 одной статьи). Ключ берётся из NEWS_API_KEY.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(Self::tool_specs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = request.arguments.unwrap_or_default();
        Ok(self.run_tool(&request.name, &args).await.into())
    }
}

/// Запускает stdio MCP-сервер до закрытия соединения клиентом.
pub fn serve() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("lab17-news-mcp")
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let server = NewsMcpServer::from_env();
        let service = server
            .serve(rmcp::transport::stdio_pipes())
            .await
            .map_err(|error| error.to_string())?;
        service.waiting().await.map_err(|error| error.to_string())?;
        Ok(())
    })
}

fn input_schema(value: Value) -> Arc<JsonObject> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => Arc::new(JsonObject::new()),
    }
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": message.into() }))
}

fn search_params(args: &JsonObject) -> Result<Vec<(&'static str, String)>, String> {
    let query = required_string(args, "query")?;
    let mut params = vec![("q", query)];
    if let Some(language) = optional_string(args, "language") {
        params.push(("language", language));
    }
    if let Some(sort_by) = optional_string(args, "sort_by") {
        if !matches!(sort_by.as_str(), "relevancy" | "popularity" | "publishedAt") {
            return Err("sort_by должен быть relevancy, popularity или publishedAt".into());
        }
        params.push(("sortBy", sort_by));
    }
    if let Some(from) = optional_string(args, "from") {
        params.push(("from", from));
    }
    if let Some(to) = optional_string(args, "to") {
        params.push(("to", to));
    }
    push_paging(args, &mut params)?;
    Ok(params)
}

fn top_headlines_params(args: &JsonObject) -> Result<Vec<(&'static str, String)>, String> {
    let mut params = Vec::new();
    if let Some(country) = optional_string(args, "country") {
        params.push(("country", country));
    }
    if let Some(category) = optional_string(args, "category") {
        params.push(("category", category));
    }
    if let Some(query) = optional_string(args, "query") {
        params.push(("q", query));
    }
    if params.is_empty() {
        return Err("укажите country, category или query для top-headlines".into());
    }
    push_paging(args, &mut params)?;
    Ok(params)
}

fn sources_params(args: &JsonObject) -> Result<Vec<(&'static str, String)>, String> {
    let mut params = Vec::new();
    if let Some(category) = optional_string(args, "category") {
        params.push(("category", category));
    }
    if let Some(language) = optional_string(args, "language") {
        params.push(("language", language));
    }
    if let Some(country) = optional_string(args, "country") {
        params.push(("country", country));
    }
    Ok(params)
}

fn push_paging(args: &JsonObject, params: &mut Vec<(&'static str, String)>) -> Result<(), String> {
    let page_size = optional_u32(args, "page_size")?.unwrap_or(DEFAULT_PAGE_SIZE);
    if !(1..=MAX_PAGE_SIZE).contains(&page_size) {
        return Err(format!(
            "page_size должен быть в диапазоне 1..{MAX_PAGE_SIZE}"
        ));
    }
    params.push(("pageSize", page_size.to_string()));
    let page = optional_u32(args, "page")?.unwrap_or(1);
    if page == 0 {
        return Err("page должен быть >= 1".into());
    }
    params.push(("page", page.to_string()));
    Ok(())
}

fn required_string(args: &JsonObject, key: &str) -> Result<String, String> {
    optional_string(args, key).ok_or_else(|| format!("параметр «{key}» обязателен"))
}

fn optional_string(args: &JsonObject, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn optional_u32(args: &JsonObject, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| format!("параметр «{key}» должен быть целым числом")),
    }
}

fn compact_articles(value: &Value) -> Value {
    let items: Vec<Value> = value
        .get("articles")
        .and_then(Value::as_array)
        .map(|articles| {
            articles
                .iter()
                .map(|article| {
                    json!({
                        "title": article.get("title").cloned().unwrap_or(Value::Null),
                        "description": article.get("description").cloned().unwrap_or(Value::Null),
                        "url": article.get("url").cloned().unwrap_or(Value::Null),
                        "published_at": article.get("publishedAt").cloned().unwrap_or(Value::Null),
                        "source": article
                            .get("source")
                            .and_then(|source| source.get("name"))
                            .cloned()
                            .unwrap_or(Value::Null),
                        "author": article.get("author").cloned().unwrap_or(Value::Null),
                        "content": article.get("content").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "status": value.get("status").cloned().unwrap_or_else(|| json!("ok")),
        "total_results": value
            .get("totalResults")
            .cloned()
            .unwrap_or_else(|| json!(items.len())),
        "articles": items,
    })
}

fn compact_sources(value: &Value) -> Value {
    let items: Vec<Value> = value
        .get("sources")
        .and_then(Value::as_array)
        .map(|sources| {
            sources
                .iter()
                .map(|source| {
                    json!({
                        "id": source.get("id").cloned().unwrap_or(Value::Null),
                        "name": source.get("name").cloned().unwrap_or(Value::Null),
                        "description": source.get("description").cloned().unwrap_or(Value::Null),
                        "url": source.get("url").cloned().unwrap_or(Value::Null),
                        "category": source.get("category").cloned().unwrap_or(Value::Null),
                        "language": source.get("language").cloned().unwrap_or(Value::Null),
                        "country": source.get("country").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "status": value.get("status").cloned().unwrap_or_else(|| json!("ok")),
        "sources": items,
    })
}

/// Очищает текст новости от HTML/NewsAPI-маркеров, режет на предложения
/// и склеивает первые `max_sentences`, ограничивая длину 900 символами.
fn summarize_text(text: &str, max_sentences: usize) -> String {
    let cleaned = clean_news_text(text);
    let mut sentences: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in cleaned.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | '。') {
            let sentence = current.trim().to_string();
            if sentence.chars().filter(|ch| ch.is_alphanumeric()).count() >= 6 {
                sentences.push(sentence);
            }
            current.clear();
            if sentences.len() >= max_sentences {
                break;
            }
        }
    }
    let tail = current.trim();
    if sentences.len() < max_sentences
        && tail.chars().filter(|ch| ch.is_alphanumeric()).count() >= 6
    {
        sentences.push(if tail.ends_with(['.', '!', '?']) {
            tail.to_string()
        } else {
            format!("{tail}.")
        });
    }
    let mut summary = sentences.join(" ");
    if summary.chars().count() > 900 {
        summary = truncate(&summary, 900);
    }
    summary
}

fn clean_news_text(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if in_tag => {}
            _ => result.push(ch),
        }
    }
    let cut = result
        .find("[+")
        .or_else(|| result.find("[…"))
        .unwrap_or(result.len());
    result[..cut]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate(text: &str, limit: usize) -> String {
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> JsonObject {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn exposes_four_news_tools() {
        let names: Vec<String> = NewsMcpServer::tool_specs()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "news_search",
                "news_top_headlines",
                "news_sources",
                "news_summarize"
            ]
        );
    }

    #[test]
    fn summarize_returns_short_text_without_network() {
        let server = NewsMcpServer::new(None, NEWS_BASE_URL);
        let result = server
            .summarize(&args(json!({
                "title": "Экономика растёт",
                "description": "ВВП вырос на 3% за квартал. Инфляция замедлилась до 4%.",
                "content": "Подробности: <b>рынок</b> отреагировал ростом. [+1234 chars]",
                "max_sentences": 2
            })))
            .unwrap();
        let summary = result["summary"].as_str().unwrap();
        assert!(summary.contains("ВВП вырос"));
        assert!(summary.contains("Инфляция замедлилась"));
        assert!(!summary.contains("<b>"));
        assert!(!summary.contains("[+1234"));
        assert_eq!(result["title"], "Экономика растёт");
        assert!(result["characters"].as_u64().unwrap() > 20);
    }

    #[test]
    fn summarize_rejects_empty_article_text() {
        let server = NewsMcpServer::new(None, NEWS_BASE_URL);
        let error = server
            .summarize(&args(json!({"title": "Только заголовок"})))
            .unwrap_err();
        assert!(error.contains("description или content"));
        assert!(
            server
                .summarize(&args(
                    json!({"title": "x", "content": "  ", "description": ""})
                ))
                .is_err()
        );
    }

    #[test]
    fn summarize_respects_sentence_limit() {
        let server = NewsMcpServer::new(None, NEWS_BASE_URL);
        let result = server
            .summarize(&args(json!({
                "title": "Новость",
                "description": "Первое предложение про экономику. Второе предложение про рынок. Третье предложение про инфляцию.",
                "max_sentences": 1
            })))
            .unwrap();
        let summary = result["summary"].as_str().unwrap();
        assert!(summary.contains("Первое"));
        assert!(!summary.contains("Второе"));
    }

    #[test]
    fn search_requires_query_and_builds_params() {
        assert!(search_params(&args(json!({}))).is_err());
        let params = search_params(&args(json!({
            "query": "Rust",
            "language": "ru",
            "sort_by": "publishedAt",
            "page_size": 3,
            "page": 2
        })))
        .unwrap();
        assert!(params.contains(&("q", "Rust".into())));
        assert!(params.contains(&("language", "ru".into())));
        assert!(params.contains(&("sortBy", "publishedAt".into())));
        assert!(params.contains(&("pageSize", "3".into())));
        assert!(params.contains(&("page", "2".into())));
    }

    #[test]
    fn search_rejects_bad_sort_and_page_size() {
        assert!(search_params(&args(json!({"query": "x", "sort_by": "new"}))).is_err());
        assert!(search_params(&args(json!({"query": "x", "page_size": 101}))).is_err());
    }

    #[test]
    fn top_headlines_needs_a_filter() {
        assert!(top_headlines_params(&args(json!({}))).is_err());
        let params = top_headlines_params(&args(json!({
            "country": "ru",
            "category": "technology",
            "page_size": 5
        })))
        .unwrap();
        assert!(params.contains(&("country", "ru".into())));
        assert!(params.contains(&("category", "technology".into())));
        assert!(params.contains(&("pageSize", "5".into())));
    }

    #[test]
    fn compact_articles_keeps_useful_fields() {
        let value = json!({
            "status": "ok",
            "totalResults": 1,
            "articles": [{
                "source": {"id": "rust", "name": "Rust Blog"},
                "author": "Alice",
                "title": "Rust 2027",
                "description": "Новая версия",
                "url": "https://example.com/rust",
                "publishedAt": "2026-11-30T10:00:00Z",
                "content": "текст"
            }]
        });
        let compact = compact_articles(&value);
        assert_eq!(compact["total_results"], 1);
        assert_eq!(compact["articles"][0]["source"], "Rust Blog");
        assert_eq!(
            compact["articles"][0]["published_at"],
            "2026-11-30T10:00:00Z"
        );
        assert_eq!(compact["articles"][0]["author"], "Alice");
    }

    #[test]
    fn compact_sources_keeps_source_fields() {
        let value = json!({
            "status": "ok",
            "sources": [{
                "id": "bbc-news",
                "name": "BBC News",
                "description": "Новости",
                "url": "https://bbc.co.uk",
                "category": "general",
                "language": "en",
                "country": "gb"
            }]
        });
        let compact = compact_sources(&value);
        assert_eq!(compact["sources"][0]["id"], "bbc-news");
        assert_eq!(compact["sources"][0]["country"], "gb");
    }

    #[tokio::test]
    async fn missing_key_returns_tool_error_without_network() {
        let server = NewsMcpServer::new(None, NEWS_BASE_URL);
        let result = server
            .run_tool("news_search", &args(json!({"query": "Rust"})))
            .await;
        assert_eq!(result.is_error, Some(true));
        let error = result.structured_content.unwrap();
        assert!(error["error"].as_str().unwrap().contains("NEWS_API_KEY"));
    }

    #[tokio::test]
    async fn fetch_sends_api_key_header_and_compacts_response() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 8192];
            let read = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
            assert!(request.starts_with("get /v2/everything?"));
            assert!(request.contains("x-api-key: test-key"));
            let body = r#"{
                "status": "ok",
                "totalResults": 1,
                "articles": [{
                    "source": {"name": "Mock News"},
                    "title": "Rust",
                    "url": "https://example.com/rust",
                    "publishedAt": "2026-11-30T10:00:00Z"
                }]
            }"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let server = NewsMcpServer::new(Some("test-key".into()), format!("http://{address}"));
        let result = server
            .run_tool(
                "news_search",
                &args(json!({"query": "Rust", "page_size": 1})),
            )
            .await;
        assert_eq!(result.is_error, Some(false));
        let value = result.structured_content.unwrap();
        assert_eq!(value["articles"][0]["source"], "Mock News");
        handle.join().unwrap();
    }

    #[tokio::test]
    async fn unknown_tool_returns_error() {
        let server = NewsMcpServer::new(Some("test".into()), NEWS_BASE_URL);
        let result = server.run_tool("nope", &JsonObject::new()).await;
        assert_eq!(result.is_error, Some(true));
    }

    #[tokio::test]
    #[ignore = "требует NEWS_API_KEY и сеть"]
    async fn live_news_search() {
        let server = NewsMcpServer::from_env();
        if server.api_key.is_none() {
            eprintln!("NEWS_API_KEY не задан — живой тест пропущен");
            return;
        }
        let result = server
            .run_tool(
                "news_search",
                &args(json!({"query": "Rust programming", "page_size": 1})),
            )
            .await;
        assert_eq!(
            result.is_error,
            Some(false),
            "NewsAPI вернул ошибку: {:?}",
            result.content
        );
    }
}
