//! DeepSeek Chat Completions: RAG-ответ, ответ без RAG и общий вызов модели.
//! Ключ читается из окружения и никогда не возвращается в HTTP API.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::index::SearchHit;
use crate::llm_log;

#[derive(Clone, Debug)]
pub struct LlmConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
}

impl LlmConfig {
    pub fn from_env() -> Self {
        let api_key = std::env::var("DEEPSEEK_API_KEY")
            .ok()
            .or_else(|| std::env::var("LAB24_API_KEY").ok())
            .filter(|value| !value.trim().is_empty());
        let base_url = std::env::var("DEEPSEEK_BASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "https://api.deepseek.com".to_string());
        let model = std::env::var("DEEPSEEK_MODEL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "deepseek-chat".to_string());
        Self {
            api_key,
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
        }
    }

    pub fn configured(&self) -> bool {
        self.api_key
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RagAnswer {
    pub answer: String,
    pub model: String,
    pub base_url: String,
    pub latency_ms: u128,
    pub usage: Option<Value>,
    pub context_chunks: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Completion {
    pub content: String,
    pub model: String,
    pub latency_ms: u128,
    pub usage: Option<Value>,
}

#[derive(Debug)]
pub enum LlmError {
    MissingKey,
    NoContext,
    Http(String),
    Status { status: u16, body: String },
    Json(String),
    Empty,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::MissingKey => write!(
                formatter,
                "DEEPSEEK_API_KEY не задан: ответы модели недоступны, поиск по индексу работает"
            ),
            LlmError::NoContext => write!(formatter, "по запросу не найдено ни одного чанка"),
            LlmError::Http(message) => write!(formatter, "HTTP-ошибка: {message}"),
            LlmError::Status { status, body } => {
                write!(formatter, "DeepSeek вернул статус {status}: {body}")
            }
            LlmError::Json(message) => write!(formatter, "некорректный ответ DeepSeek: {message}"),
            LlmError::Empty => write!(formatter, "DeepSeek вернул пустой ответ"),
        }
    }
}

impl std::error::Error for LlmError {}

/// Общий вызов chat/completions с двумя повторами на 429/5xx.
pub fn complete(
    config: &LlmConfig,
    system: &str,
    user: &str,
    temperature: f32,
    max_tokens: u32,
    json_mode: bool,
) -> Result<Completion, LlmError> {
    if !config.configured() {
        return Err(LlmError::MissingKey);
    }
    let api_key = config.api_key.as_deref().unwrap_or_default();
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|error| LlmError::Http(error.to_string()))?;
    let endpoint = format!("{}/chat/completions", config.base_url);
    let mut body = json!({
        "model": config.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "temperature": temperature,
        "max_tokens": max_tokens,
        "stream": false
    });
    if json_mode {
        body["response_format"] = json!({"type": "json_object"});
    }

    let started = Instant::now();
    let mut last_error = None;
    for attempt in 0..2 {
        let response = client
            .post(&endpoint)
            .bearer_auth(api_key)
            .json(&body)
            .send();
        match response {
            Ok(response) => {
                let status = response.status();
                let text = response.text().unwrap_or_default();
                let latency_ms = started.elapsed().as_millis();
                if status.is_success() {
                    let (content, usage) = match parse_response(&text) {
                        Ok(parsed) => parsed,
                        Err(error) => {
                            llm_log::record(llm_log::LlmExchange {
                                id: 0,
                                at: String::new(),
                                model: config.model.clone(),
                                endpoint: endpoint.clone(),
                                status: format!(
                                    "{} {}",
                                    status.as_u16(),
                                    status.canonical_reason().unwrap_or("")
                                ),
                                latency_ms,
                                request: body.clone(),
                                response: serde_json::from_str(&text).ok(),
                                response_text: Some(truncate(&text, 4000)),
                                error: Some(error.to_string()),
                            });
                            return Err(error);
                        }
                    };
                    llm_log::record(llm_log::LlmExchange {
                        id: 0,
                        at: String::new(),
                        model: config.model.clone(),
                        endpoint: endpoint.clone(),
                        status: format!(
                            "{} {}",
                            status.as_u16(),
                            status.canonical_reason().unwrap_or("")
                        ),
                        latency_ms,
                        request: body.clone(),
                        response: serde_json::from_str(&text).ok(),
                        response_text: None,
                        error: None,
                    });
                    return Ok(Completion {
                        content,
                        model: config.model.clone(),
                        latency_ms,
                        usage,
                    });
                }
                let status_code = status.as_u16();
                llm_log::record(llm_log::LlmExchange {
                    id: 0,
                    at: String::new(),
                    model: config.model.clone(),
                    endpoint: endpoint.clone(),
                    status: format!(
                        "{} {}",
                        status_code,
                        status.canonical_reason().unwrap_or("")
                    ),
                    latency_ms,
                    request: body.clone(),
                    response: serde_json::from_str(&text).ok(),
                    response_text: Some(truncate(&text, 4000)),
                    error: Some(format!("HTTP {status_code}")),
                });
                let retryable = status_code == 429 || status.is_server_error();
                if retryable && attempt == 0 {
                    std::thread::sleep(Duration::from_millis(700));
                    last_error = Some(LlmError::Status {
                        status: status_code,
                        body: truncate(&text, 700),
                    });
                    continue;
                }
                return Err(LlmError::Status {
                    status: status_code,
                    body: truncate(&text, 700),
                });
            }
            Err(error) => {
                llm_log::record(llm_log::LlmExchange {
                    id: 0,
                    at: String::new(),
                    model: config.model.clone(),
                    endpoint: endpoint.clone(),
                    status: "transport error".to_string(),
                    latency_ms: started.elapsed().as_millis(),
                    request: body.clone(),
                    response: None,
                    response_text: None,
                    error: Some(error.to_string()),
                });
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(700));
                    last_error = Some(LlmError::Http(error.to_string()));
                    continue;
                }
                return Err(LlmError::Http(error.to_string()));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| LlmError::Http("неизвестная ошибка".to_string())))
}

pub fn answer(
    question: &str,
    hits: &[SearchHit],
    config: &LlmConfig,
) -> Result<RagAnswer, LlmError> {
    if hits.is_empty() {
        return Err(LlmError::NoContext);
    }
    let system = "Ты — ассистент по внутренней базе знаний. Отвечай только по предоставленным источникам. \
        Ссылайся на них квадратными скобками: [1], [2]. Если в источниках нет ответа, скажи это прямо \
        и не выдумывай факты. Отвечай кратко, по-русски, сохраняя технические имена, числа и идентификаторы.";
    let completion = complete(
        config,
        system,
        &build_prompt(question, hits),
        0.2,
        900,
        false,
    )?;
    Ok(RagAnswer {
        answer: completion.content,
        model: completion.model,
        base_url: config.base_url.clone(),
        latency_ms: completion.latency_ms,
        usage: completion.usage,
        context_chunks: hits.len(),
    })
}

/// Переформулировка вопроса в поисковый запрос: ключевые термины, синонимы,
/// точные идентификаторы. Модель возвращает только строку запроса.
pub fn rewrite_query(question: &str, config: &LlmConfig) -> Result<String, LlmError> {
    let system = "Ты — поисковый оптимизатор. Перепиши вопрос пользователя в короткий поисковый запрос \
        для гибридного поиска по технической базе. Сохрани точные имена функций, переменных, \
        идентификаторы, номера версий и коды ошибок. Добавь 1–4 синонима или связанных термина, \
        если они помогают поиску. Не отвечай на вопрос. Верни только одну строку запроса без кавычек, \
        markdown и пояснений. Пиши по-русски, технические идентификаторы — как в вопросе.";
    let completion = complete(config, system, question.trim(), 0.0, 160, false)?;
    Ok(clean_rewrite(&completion.content))
}

fn clean_rewrite(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    first
        .trim_matches(|ch| matches!(ch, '"' | '\'' | '`' | '«' | '»'))
        .trim()
        .chars()
        .take(400)
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmCitation {
    #[serde(default)]
    pub source: usize,
    #[serde(default)]
    pub quote: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmStructured {
    pub answer: String,
    pub citations: Vec<LlmCitation>,
    pub refuse: bool,
    pub clarification: Option<String>,
    pub model: String,
    pub latency_ms: u128,
    pub usage: Option<Value>,
    pub parse_error: Option<String>,
}

#[derive(Deserialize)]
struct RawStructured {
    #[serde(default)]
    answer: String,
    #[serde(default)]
    citations: Vec<LlmCitation>,
    #[serde(default)]
    refuse: bool,
    #[serde(default)]
    clarification: Option<String>,
}

/// Ответ строго по источникам в JSON: answer + citations + refuse.
/// Цитаты должны быть дословными фрагментами источников; проверка выполняется
/// уже после ответа модели в модуле `answers`.
pub fn answer_with_citations(
    question: &str,
    hits: &[SearchHit],
    config: &LlmConfig,
) -> Result<LlmStructured, LlmError> {
    answer_with_citations_context(question, hits, "", config)
}

/// Та же структура ответа, но с историей диалога и памятью задачи.
pub fn answer_with_citations_context(
    question: &str,
    hits: &[SearchHit],
    context: &str,
    config: &LlmConfig,
) -> Result<LlmStructured, LlmError> {
    if hits.is_empty() {
        return Err(LlmError::NoContext);
    }
    let system = "Ты — ассистент по внутренней базе знаний. Отвечай ТОЛЬКО по предоставленным источникам. \
        Для каждого факта в ответе приводи цитату — дословный фрагмент источника, скопированный без изменений. \
        Ссылайся на источник номером. Если в источниках нет ответа, установи refuse=true, напиши «Не знаю» и \
        попроси уточнение; не выдумывай факты, имена, числа и ссылки. Учитывай историю диалога и память задачи, \
        но не подменяй ими источники. Не теряй цель диалога. \
        Верни СТРОГО один JSON-объект без markdown: \
        {\"answer\": \"текст ответа\", \"citations\": [{\"source\": 1, \"quote\": \"дословный фрагмент\"}], \
        \"refuse\": false, \"clarification\": \"что уточнить, если refuse\"}. \
        Поле answer всегда заполнено. citations — минимум одна при непустом ответе. Пиши по-русски.";
    let user = build_citation_prompt_context(question, hits, context);
    let completion = complete(config, system, &user, 0.1, 1100, true)?;
    let (parsed, parse_error) = match parse_structured(&completion.content) {
        Ok(parsed) => (parsed, None),
        Err(error) => (
            RawStructured {
                answer: completion.content.trim().to_string(),
                citations: Vec::new(),
                refuse: false,
                clarification: None,
            },
            Some(error),
        ),
    };
    let answer = if parsed.answer.trim().is_empty() {
        if parsed.refuse {
            "Не знаю: в найденных источниках нет ответа. Уточните вопрос.".to_string()
        } else {
            completion.content.trim().to_string()
        }
    } else {
        parsed.answer.trim().to_string()
    };
    Ok(LlmStructured {
        answer,
        citations: parsed.citations,
        refuse: parsed.refuse,
        clarification: parsed.clarification,
        model: completion.model,
        latency_ms: completion.latency_ms,
        usage: completion.usage,
        parse_error,
    })
}

fn build_citation_prompt_context(question: &str, hits: &[SearchHit], context: &str) -> String {
    let mut prompt = String::new();
    if !context.trim().is_empty() {
        prompt.push_str("История диалога и память задачи:\n");
        prompt.push_str(context.trim());
        prompt.push_str("\n\n");
    }
    prompt.push_str("Восстановленный/уточнённый вопрос пользователя:\n");
    prompt.push_str(question.trim());
    prompt.push_str("\n\nИсточники:\n");
    for (index, hit) in hits.iter().enumerate() {
        let chunk = &hit.chunk;
        prompt.push_str(&format!(
            "\n[{}] chunk_id={} | source={} | section={} | score={:.3}\n{}\n",
            index + 1,
            chunk.chunk_id,
            chunk.source,
            if chunk.section.is_empty() {
                "—"
            } else {
                &chunk.section
            },
            hit.score,
            chunk.text.chars().take(3200).collect::<String>()
        ));
    }
    prompt.push_str(
        "\nВерни JSON. Цитаты копируй символ в символ из текста источника. \
         Если ответа нет — refuse=true и не добавляй выдуманные цитаты.",
    );
    prompt
}

fn parse_structured(content: &str) -> Result<RawStructured, String> {
    let trimmed = content.trim();
    let candidate = if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            &trimmed[start..=end]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    serde_json::from_str(candidate).map_err(|error| format!("JSON citations: {error}"))
}

pub fn answer_without_rag(question: &str, config: &LlmConfig) -> Result<RagAnswer, LlmError> {
    let system = "Ты — технический ассистент. Отвечай по своим знаниям, без доступа к внутренней базе \
        и без поиска. Если факт тебе неизвестен или ты не уверен, прямо скажи «не знаю». Не выдумывай \
        названия файлов, функций, переменных и чисел. Отвечай кратко, по-русски.";
    let completion = complete(config, system, question.trim(), 0.2, 700, false)?;
    Ok(RagAnswer {
        answer: completion.content,
        model: completion.model,
        base_url: config.base_url.clone(),
        latency_ms: completion.latency_ms,
        usage: completion.usage,
        context_chunks: 0,
    })
}

pub fn build_prompt(question: &str, hits: &[SearchHit]) -> String {
    let mut prompt = String::new();
    prompt.push_str("Вопрос пользователя:\n");
    prompt.push_str(question.trim());
    prompt.push_str("\n\nИсточники (фрагменты индекса):\n");
    let mut budget = 18_000usize;
    for (index, hit) in hits.iter().enumerate() {
        if budget == 0 {
            break;
        }
        let chunk = &hit.chunk;
        let excerpt: String = chunk.text.chars().take(budget.min(3200)).collect();
        budget = budget.saturating_sub(excerpt.chars().count());
        prompt.push_str(&format!(
            "\n[{}] {}\nДокумент: {} ({})\nРаздел: {}\nСходство: {:.3}\nТекст:\n{}\n",
            index + 1,
            chunk.chunk_id,
            chunk.title,
            chunk.source,
            if chunk.section.is_empty() {
                "—"
            } else {
                &chunk.section
            },
            hit.score,
            excerpt
        ));
    }
    prompt.push_str(
        "\nСформулируй ответ и укажи номера источников. Если источники противоречат друг другу, отметь это.",
    );
    prompt
}

fn parse_response(text: &str) -> Result<(String, Option<Value>), LlmError> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| LlmError::Json(error.to_string()))?;
    if let Some(error) = value.get("error") {
        return Err(LlmError::Json(error.to_string()));
    }
    let content = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .map(|content| content.trim().to_string())
        .filter(|content| !content.is_empty())
        .ok_or(LlmError::Empty)?;
    let usage = value.get("usage").cloned();
    Ok((content, usage))
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::Chunk;

    fn hit() -> SearchHit {
        SearchHit {
            rank: 1,
            score: 0.5,
            matched_terms: vec!["mcp".to_string()],
            chunk: Chunk {
                chunk_id: "structural-0001".to_string(),
                strategy: "structural".to_string(),
                source: "documents/a.md".to_string(),
                title: "A".to_string(),
                section: "Раздел".to_string(),
                section_path: vec!["A".to_string()],
                chunk_index: 1,
                start: 0,
                end: 10,
                text: "Текст про MCP и маршрутизацию инструментов.".to_string(),
                context_prefix: "A → Раздел".to_string(),
                embedded_text: "A → Раздел\n\nТекст".to_string(),
                kind: "prose".to_string(),
                language: "text".to_string(),
                chars: 10,
                words: 5,
                estimated_tokens: 3,
                has_heading_context: true,
                code_has_signature: false,
                starts_mid_sentence: false,
                ends_mid_sentence: false,
                splits_sentence: false,
                splits_function: false,
                splits_table: false,
                splits_list: false,
                is_contextless: false,
                oversize: false,
                tiny: false,
                embedding: vec![0.0; 384],
            },
        }
    }

    #[test]
    fn prompt_contains_numbered_sources() {
        let prompt = build_prompt("Как работает MCP?", &[hit()]);
        assert!(prompt.contains("[1] structural-0001"));
        assert!(prompt.contains("Как работает MCP?"));
    }

    #[test]
    fn structured_json_parsing_tolerates_fences() {
        let raw = parse_structured("```json\n{\"answer\":\"ok\",\"citations\":[{\"source\":1,\"quote\":\"x\"}],\"refuse\":false}\n```").unwrap();
        assert_eq!(raw.answer, "ok");
        assert_eq!(raw.citations.len(), 1);
        assert!(!raw.refuse);
    }

    #[test]
    fn rewrite_is_cleaned() {
        assert_eq!(
            clean_rewrite("`beta__fixture_echo`\nпояснение"),
            "beta__fixture_echo"
        );
    }

    #[test]
    fn missing_key_is_explicit() {
        let config = LlmConfig {
            api_key: None,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(),
        };
        let error = answer("test", &[hit()], &config).unwrap_err();
        assert!(matches!(error, LlmError::MissingKey));
        let error = answer_without_rag("test", &config).unwrap_err();
        assert!(matches!(error, LlmError::MissingKey));
    }
}
