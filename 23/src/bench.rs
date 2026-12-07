//! Контрольный набор Дня 23 и сравнение вариантов retrieval на двух индексах.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::index::IndexStore;
use crate::llm::{self, LlmConfig};
use crate::retrieval::{
    self, RetrievalConfig, RetrievalResult, RetrievedItem, VARIANTS, heuristic_rewrite,
};

pub const DEFAULT_TOP_K_BEFORE: usize = 20;
pub const DEFAULT_TOP_K_AFTER: usize = 5;
pub const DEFAULT_THRESHOLD: f32 = 0.42;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ControlQuestion {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub gold_terms: Vec<String>,
    pub expected_terms: Vec<String>,
    pub exact: bool,
}

fn q(
    id: &str,
    question: &str,
    expected: &str,
    expected_source: &str,
    gold_terms: &[&str],
    expected_terms: &[&str],
    exact: bool,
) -> ControlQuestion {
    ControlQuestion {
        id: id.to_string(),
        question: question.to_string(),
        expected: expected.to_string(),
        expected_source: expected_source.to_string(),
        gold_terms: gold_terms.iter().map(|value| value.to_string()).collect(),
        expected_terms: expected_terms
            .iter()
            .map(|value| value.to_string())
            .collect(),
        exact,
    }
}

/// 10 вопросов: часть сформулирована «по смыслу», часть требует точного
/// совпадения идентификатора. Exact-вопросы — там, где вектор обычно промахивается.
pub fn questions() -> Vec<ControlQuestion> {
    vec![
        q(
            "q01",
            "Какая функция собирает документ результата планировщика?",
            "scheduler::build_result.",
            "documents/18-scheduler.md",
            &["build_result"],
            &["build_result"],
            true,
        ),
        q(
            "q02",
            "В каком поле JSON приходит ошибка инструмента MCP?",
            "В поле is_error: true, рядом с error.",
            "documents/20-orchestration.md",
            &["is_error"],
            &["is_error"],
            true,
        ),
        q(
            "q03",
            "Какая версия rmcp и какой feature нужны для stdio MCP-клиента?",
            "rmcp 3.11, feature transport-child-process.",
            "documents/16-mcp.md",
            &["rmcp", "3.11"],
            &["rmcp", "3.11", "transport-child-process"],
            true,
        ),
        q(
            "q04",
            "Как называется квалифицированное имя второго инструмента fixture_echo?",
            "beta__fixture_echo.",
            "documents/20-orchestration.md",
            &["beta__fixture_echo"],
            &["beta__fixture_echo"],
            true,
        ),
        q(
            "q05",
            "Какие инструменты предоставляет MCP-сервер results?",
            "results_save, results_read, results_list.",
            "documents/20-readme.md",
            &["results_save", "results_read", "results_list"],
            &["results_save", "results_read", "results_list"],
            true,
        ),
        q(
            "q06",
            "Из каких трёх шагов состоит пайплайн Дня 19?",
            "news_search → news_summarize × N → results_save.",
            "documents/19-pipeline.md",
            &["news_search", "news_summarize", "results_save"],
            &["news_search", "news_summarize", "results_save"],
            false,
        ),
        q(
            "q07",
            "Какой размер окна и перекрытия у фиксированной нарезки?",
            "1200 символов, перекрытие 150.",
            "documents/rag-handbook.pdf",
            &["1200", "150"],
            &["1200", "150"],
            false,
        ),
        q(
            "q08",
            "Как выглядит формула IDF в hashed TF-IDF?",
            "idf(t) = ln((N + 1) / (df(t) + 1)) + 1.",
            "documents/rag-handbook.pdf",
            &["idf", "ln"],
            &["idf", "ln", "df"],
            false,
        ),
        q(
            "q09",
            "Какой максимальный интервал в минутах у фоновой задачи?",
            "1440 минут.",
            "documents/20-readme.md",
            &["1440"],
            &["1440"],
            true,
        ),
        q(
            "q10",
            "Какой переменной окружения переопределяется каталог результатов планировщика?",
            "LAB18_SCHEDULER_DIR.",
            "documents/20-readme.md",
            &["LAB18_SCHEDULER_DIR"],
            &["LAB18_SCHEDULER_DIR"],
            true,
        ),
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RewritePair {
    pub id: String,
    pub original: String,
    pub rewritten: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VariantRow {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub gold_terms: Vec<String>,
    pub expected_terms: Vec<String>,
    pub exact: bool,
    pub query_used: String,
    pub retrieval_hit: bool,
    pub retrieval_rank: Option<usize>,
    pub garbage: usize,
    pub context_size: usize,
    pub latency_ms: u128,
    pub results: Vec<RetrievedItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VariantMetrics {
    pub variant: String,
    pub strategy: String,
    pub label: String,
    pub retrieval_hits: usize,
    pub retrieval_misses: usize,
    pub total_garbage: usize,
    pub avg_garbage: f32,
    pub avg_context: f32,
    pub filtered_out: usize,
    pub avg_latency_ms: u128,
    pub rows: Vec<VariantRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Day23Benchmark {
    pub app: String,
    pub created_at: String,
    pub model: String,
    pub config: RetrievalConfig,
    pub rewrites: Vec<RewritePair>,
    pub variants: Vec<VariantMetrics>,
}

impl Day23Benchmark {
    pub fn run(
        store: &IndexStore,
        llm_config: &LlmConfig,
        config: RetrievalConfig,
    ) -> Result<Self, String> {
        let config = config.normalized();
        let questions = questions();
        let mut rewrites = Vec::new();
        for question in &questions {
            match llm::rewrite_query(&question.question, llm_config) {
                Ok(rewritten) if !rewritten.trim().is_empty() => rewrites.push(RewritePair {
                    id: question.id.clone(),
                    original: question.question.clone(),
                    rewritten,
                    error: None,
                }),
                Ok(_) => rewrites.push(RewritePair {
                    id: question.id.clone(),
                    original: question.question.clone(),
                    rewritten: heuristic_rewrite(&question.question),
                    error: Some("модель вернула пустой rewrite".to_string()),
                }),
                Err(error) => rewrites.push(RewritePair {
                    id: question.id.clone(),
                    original: question.question.clone(),
                    rewritten: heuristic_rewrite(&question.question),
                    error: Some(error.to_string()),
                }),
            }
        }
        let rewrite_by_id: std::collections::HashMap<&str, &str> = rewrites
            .iter()
            .map(|pair| (pair.id.as_str(), pair.rewritten.as_str()))
            .collect();

        let mut variants = Vec::new();
        for strategy in ["fixed", "structural"] {
            for variant in VARIANTS {
                let mut rows = Vec::new();
                let mut filtered_out = 0usize;
                let mut latency = 0u128;
                for question in &questions {
                    let effective = if variant == "rewrite" {
                        rewrite_by_id
                            .get(question.id.as_str())
                            .copied()
                            .unwrap_or(question.question.as_str())
                    } else {
                        question.question.as_str()
                    };
                    let started = Instant::now();
                    let retrieval = retrieval::retrieve_with_query(
                        store,
                        strategy,
                        &question.question,
                        effective,
                        variant == "rewrite",
                        variant,
                        &config,
                    )?;
                    let elapsed = started.elapsed().as_millis();
                    latency += elapsed;
                    filtered_out += retrieval.filtered_out;
                    rows.push(evaluate(question, &retrieval, effective, elapsed));
                }
                let hits = rows.iter().filter(|row| row.retrieval_hit).count();
                let total_garbage = rows.iter().map(|row| row.garbage).sum::<usize>();
                let total_context = rows.iter().map(|row| row.context_size).sum::<usize>();
                variants.push(VariantMetrics {
                    variant: variant.to_string(),
                    strategy: strategy.to_string(),
                    label: variant_label(variant).to_string(),
                    retrieval_hits: hits,
                    retrieval_misses: questions.len() - hits,
                    total_garbage,
                    avg_garbage: round2(total_garbage as f32 / questions.len() as f32),
                    avg_context: round2(total_context as f32 / questions.len() as f32),
                    filtered_out,
                    avg_latency_ms: latency / questions.len() as u128,
                    rows,
                });
            }
        }

        Ok(Self {
            app: "Day 23 — Reranking & Hybrid Retrieval".to_string(),
            created_at: Local::now().to_rfc3339(),
            model: llm_config.model.clone(),
            config,
            rewrites,
            variants,
        })
    }

    pub fn metrics(&self, strategy: &str, variant: &str) -> Option<&VariantMetrics> {
        self.variants
            .iter()
            .find(|metrics| metrics.strategy == strategy && metrics.variant == variant)
    }

    pub fn best_variant(&self) -> Option<&VariantMetrics> {
        self.variants.iter().max_by(|left, right| {
            left.retrieval_hits
                .cmp(&right.retrieval_hits)
                .then_with(|| right.total_garbage.cmp(&left.total_garbage))
        })
    }

    pub fn strategy_totals(&self) -> [(String, usize, usize, usize); 2] {
        let mut fixed = (0usize, 0usize, 0usize);
        let mut structural = (0usize, 0usize, 0usize);
        for metrics in &self.variants {
            let target = if metrics.strategy == "fixed" {
                &mut fixed
            } else {
                &mut structural
            };
            target.0 += metrics.retrieval_hits;
            target.1 += metrics.total_garbage;
            target.2 += 1;
        }
        [
            ("fixed".to_string(), fixed.0, fixed.1, fixed.2),
            (
                "structural".to_string(),
                structural.0,
                structural.1,
                structural.2,
            ),
        ]
    }
}

fn evaluate(
    question: &ControlQuestion,
    retrieval: &RetrievalResult,
    query_used: &str,
    latency_ms: u128,
) -> VariantRow {
    let mut rank = None;
    let mut garbage = 0usize;
    for item in &retrieval.results {
        let text = normalize(&item.chunk.text);
        let source_ok = item.chunk.source.ends_with(&question.expected_source);
        let gold_ok = question
            .gold_terms
            .iter()
            .any(|term| text.contains(&normalize(term)));
        if source_ok && gold_ok && rank.is_none() {
            rank = Some(item.rank);
        }
        let expected_ok = question
            .expected_terms
            .iter()
            .any(|term| text.contains(&normalize(term)));
        if !source_ok && !gold_ok && !expected_ok {
            garbage += 1;
        }
    }
    VariantRow {
        id: question.id.clone(),
        question: question.question.clone(),
        expected: question.expected.clone(),
        expected_source: question.expected_source.clone(),
        gold_terms: question.gold_terms.clone(),
        expected_terms: question.expected_terms.clone(),
        exact: question.exact,
        query_used: query_used.to_string(),
        retrieval_hit: rank.is_some(),
        retrieval_rank: rank,
        garbage,
        context_size: retrieval.results.len(),
        latency_ms,
        results: retrieval.results.clone(),
    }
}

pub fn variant_label(variant: &str) -> &'static str {
    match variant {
        "vector" => "Только вектор",
        "filter" => "Вектор + фильтр",
        "hybrid" => "Вектор + BM25",
        "rewrite" => "Hybrid + rewrite",
        _ => "Неизвестно",
    }
}

pub fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn missing_terms(answer: &str, terms: &[String]) -> Vec<String> {
    let haystack = normalize(answer);
    terms
        .iter()
        .filter(|term| !haystack.contains(&normalize(term)))
        .cloned()
        .collect()
}

pub fn result_path(results_dir: &Path) -> PathBuf {
    results_dir.join("day23-benchmark.json")
}

pub fn save(result: &Day23Benchmark, results_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(results_dir)
        .map_err(|error| format!("не удалось создать {}: {error}", results_dir.display()))?;
    let path = result_path(results_dir);
    let text = serde_json::to_string_pretty(result)
        .map_err(|error| format!("сериализация результата: {error}"))?;
    fs::write(&path, text).map_err(|error| format!("запись {}: {error}", path.display()))?;
    Ok(path)
}

pub fn load(results_dir: &Path) -> Result<Day23Benchmark, String> {
    let path = result_path(results_dir);
    let text =
        fs::read_to_string(&path).map_err(|error| format!("чтение {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("разбор {}: {error}", path.display()))
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_set_is_complete() {
        let set = questions();
        assert_eq!(set.len(), 10);
        assert!(set.iter().filter(|question| question.exact).count() >= 4);
        for question in set {
            assert!(!question.expected_terms.is_empty());
            assert!(!question.gold_terms.is_empty());
        }
    }

    #[test]
    fn terms_are_normalized() {
        assert_eq!(normalize("  Ёлка\tи  ID "), "елка и id");
    }
}
