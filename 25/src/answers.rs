//! Структурированный ответ Дня 24: источники, цитаты и проверка цитат.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::index::{IndexStore, SearchHit};
use crate::llm::{self, LlmConfig};
use crate::retrieval::{RetrievalConfig, RetrievedItem, retrieve};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceRef {
    pub chunk_id: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub rank: usize,
    pub score: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Citation {
    pub source_index: usize,
    pub chunk_id: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub quote: String,
    pub verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StructuredAnswer {
    pub question: String,
    pub answer: String,
    pub refused: bool,
    pub refusal_reason: Option<String>,
    pub clarification: Option<String>,
    pub sources: Vec<SourceRef>,
    pub citations: Vec<Citation>,
    pub context: Vec<RetrievedItem>,
    pub max_score: f32,
    pub threshold: f32,
    pub retrieval_ms: u128,
    pub latency_ms: u128,
    pub model: String,
    pub usage: Option<Value>,
    pub parse_error: Option<String>,
}

impl StructuredAnswer {
    pub fn has_sources(&self) -> bool {
        !self.sources.is_empty()
    }
    pub fn has_citations(&self) -> bool {
        !self.citations.is_empty()
    }
    pub fn verified_quotes(&self) -> usize {
        self.citations
            .iter()
            .filter(|citation| citation.verified)
            .count()
    }
    pub fn unverified_quotes(&self) -> usize {
        self.citations
            .iter()
            .filter(|citation| !citation.verified)
            .count()
    }
    pub fn verified_quote_text(&self) -> String {
        self.citations
            .iter()
            .filter(|citation| citation.verified)
            .map(|citation| citation.quote.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn answer_question(
    store: &IndexStore,
    strategy: &str,
    question: &str,
    variant: &str,
    config: &RetrievalConfig,
    llm_config: &LlmConfig,
) -> Result<StructuredAnswer, String> {
    answer_question_with_context(store, strategy, question, variant, config, llm_config, "")
}

pub fn answer_question_with_context(
    store: &IndexStore,
    strategy: &str,
    question: &str,
    variant: &str,
    config: &RetrievalConfig,
    llm_config: &LlmConfig,
    context_note: &str,
) -> Result<StructuredAnswer, String> {
    let started = std::time::Instant::now();
    let retrieval = retrieve(store, strategy, question, variant, config)?;
    let retrieval_ms = started.elapsed().as_millis();
    let max_score = retrieval
        .results
        .first()
        .map(|item| item.final_score)
        .unwrap_or(0.0);

    if retrieval.results.is_empty() || max_score < retrieval.config.threshold {
        let reason = if retrieval.results.is_empty() {
            "no_context"
        } else {
            "below_threshold"
        };
        return Ok(refusal(
            question,
            &retrieval,
            max_score,
            reason,
            retrieval_ms,
            llm_config,
        ));
    }

    let hits: Vec<SearchHit> = retrieval
        .results
        .iter()
        .filter_map(|item| {
            store
                .find_chunk(strategy, &item.chunk.chunk_id)
                .map(|chunk| SearchHit {
                    rank: item.rank,
                    score: item.final_score,
                    matched_terms: item.matched_terms.clone(),
                    chunk: chunk.clone(),
                })
        })
        .collect();

    let raw = llm::answer_with_citations_context(question, &hits, context_note, llm_config)
        .map_err(|error| error.to_string())?;
    let refused = raw.refuse || looks_like_refusal(&raw.answer);
    let mut sources: Vec<SourceRef> = Vec::new();
    let mut citations = Vec::new();
    for citation in &raw.citations {
        let index = citation.source.saturating_sub(1);
        let item = retrieval.results.get(index);
        let (chunk_id, source, title, section, verified) = match item {
            Some(item) => (
                item.chunk.chunk_id.clone(),
                item.chunk.source.clone(),
                item.chunk.title.clone(),
                item.chunk.section.clone(),
                verify_quote(&item.chunk.text, &citation.quote),
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                false,
            ),
        };
        if let Some(item) = item
            && !sources
                .iter()
                .any(|existing| existing.chunk_id == item.chunk.chunk_id)
        {
            sources.push(SourceRef {
                chunk_id: item.chunk.chunk_id.clone(),
                source: item.chunk.source.clone(),
                title: item.chunk.title.clone(),
                section: item.chunk.section.clone(),
                rank: item.rank,
                score: item.final_score,
            });
        }
        citations.push(Citation {
            source_index: citation.source,
            chunk_id,
            source,
            title,
            section,
            quote: citation.quote.clone(),
            verified,
        });
    }
    if refused {
        sources.clear();
        citations.clear();
    }

    Ok(StructuredAnswer {
        question: question.to_string(),
        answer: raw.answer,
        refused,
        refusal_reason: if refused {
            Some("model_refused".to_string())
        } else {
            None
        },
        clarification: raw.clarification,
        sources,
        citations,
        context: retrieval.results.clone(),
        max_score,
        threshold: retrieval.config.threshold,
        retrieval_ms,
        latency_ms: raw.latency_ms,
        model: raw.model,
        usage: raw.usage,
        parse_error: raw.parse_error,
    })
}

fn refusal(
    question: &str,
    retrieval: &crate::retrieval::RetrievalResult,
    max_score: f32,
    reason: &str,
    retrieval_ms: u128,
    llm_config: &LlmConfig,
) -> StructuredAnswer {
    StructuredAnswer {
        question: question.to_string(),
        answer: format!(
            "Не знаю: релевантность найденного контекста ниже порога ({:.2}), в базе нет достаточного ответа. \
             Уточните вопрос или назовите документ/раздел.",
            retrieval.config.threshold
        ),
        refused: true,
        refusal_reason: Some(reason.to_string()),
        clarification: Some("Уточните вопрос или назовите документ/раздел.".to_string()),
        sources: Vec::new(),
        citations: Vec::new(),
        context: retrieval.results.clone(),
        max_score,
        threshold: retrieval.config.threshold,
        retrieval_ms,
        latency_ms: 0,
        model: llm_config.model.clone(),
        usage: None,
        parse_error: None,
    }
}

/// Дословная проверка с точностью до регистра и переносов строк.
/// Markdown-обёртки из ответа модели снимаются, пробелы схлопываются.
pub fn verify_quote(chunk_text: &str, quote: &str) -> bool {
    let quote = normalize_quote(quote);
    if quote.chars().count() < 8 {
        return false;
    }
    normalize_quote(chunk_text).contains(&quote)
}

pub fn normalize_quote(value: &str) -> String {
    value
        .trim()
        .trim_matches(|ch| matches!(ch, '`' | '"' | '«' | '»'))
        .to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn looks_like_refusal(text: &str) -> bool {
    let text = normalize_quote(text);
    [
        "не знаю",
        "нет информации",
        "не содержится",
        "не могу ответить",
        "не удалось найти",
        "недостаточно информации",
        "уточните",
        "нет ответа",
        "нет указания",
        "не приводится",
        "не указан",
        "не описано",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_verification_tolerates_line_breaks_and_case() {
        let source = "Планировщик сохраняет результаты\nв каталог scheduler-results/.";
        assert!(verify_quote(source, "сохраняет результаты в каталог"));
        assert!(!verify_quote(source, "сохраняет результаты в базу"));
    }

    #[test]
    fn short_quotes_are_not_verified() {
        assert!(!verify_quote("abcdefghij", "abc"));
    }

    #[test]
    fn refusal_detection() {
        assert!(looks_like_refusal("Не знаю, в источниках нет информации."));
        assert!(!looks_like_refusal(
            "Планировщик хранит результаты в scheduler-results."
        ));
    }
}
