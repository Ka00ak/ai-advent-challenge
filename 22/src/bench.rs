//! Контрольный набор из 10 вопросов, прогон RAG/no-RAG и разбор ошибок.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::index::{IndexStore, SearchHit};
use crate::llm::{self, LlmConfig};

pub const DEFAULT_TOP_K: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ControlQuestion {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub gold_terms: Vec<String>,
    pub expected_terms: Vec<String>,
}

fn q(
    id: &str,
    question: &str,
    expected: &str,
    expected_source: &str,
    gold_terms: &[&str],
    expected_terms: &[&str],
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
    }
}

/// 10 вопросов, ответы на которые лежат в конкретных документах корпуса.
/// `gold_terms` — маркеры нужного фрагмента для проверки поиска,
/// `expected_terms` — обязательные факты для проверки ответа модели.
pub fn questions() -> Vec<ControlQuestion> {
    vec![
        q(
            "q01",
            "Какой интервал в минутах допустим для фоновой задачи планировщика?",
            "От 1 до 1440 минут; по умолчанию 1 минута.",
            "documents/18-scheduler.md",
            &["1440"],
            &["1", "1440"],
        ),
        q(
            "q02",
            "Где сохраняются результаты запусков планировщика и какой переменной окружения задаётся каталог?",
            "Каталог scheduler-results/; переопределяется переменной LAB18_SCHEDULER_DIR.",
            "documents/20-readme.md",
            &["scheduler-results", "LAB18_SCHEDULER_DIR"],
            &["scheduler-results", "LAB18_SCHEDULER_DIR"],
        ),
        q(
            "q03",
            "Какие инструменты предоставляет MCP-сервер results?",
            "results_save, results_read и results_list.",
            "documents/20-readme.md",
            &["results_save", "results_read", "results_list"],
            &["results_save", "results_read", "results_list"],
        ),
        q(
            "q04",
            "Из каких трёх шагов состоит пайплайн Дня 19 и какие инструменты он вызывает?",
            "news_search → news_summarize × N → results_save.",
            "documents/19-pipeline.md",
            &["news_search", "news_summarize", "results_save"],
            &["news_search", "news_summarize", "results_save"],
        ),
        q(
            "q05",
            "Как в Дне 20 называются два одинаковых инструмента fixture_echo на разных MCP-серверах после маршрутизации?",
            "Первый сохраняет короткое имя fixture_echo, второй получает beta__fixture_echo.",
            "documents/20-orchestration.md",
            &["beta__fixture_echo", "fixture_echo"],
            &["fixture_echo", "beta__fixture_echo"],
        ),
        q(
            "q06",
            "Какой Rust SDK и какой feature используются для MCP-клиента со stdio-транспортом?",
            "rmcp 3.11 с feature transport-child-process.",
            "documents/16-mcp.md",
            &["rmcp", "transport-child-process"],
            &["rmcp", "transport-child-process"],
        ),
        q(
            "q07",
            "Какие три локальных инструмента Дня 6 входят в единый каталог?",
            "calculate, get_current_time и convert_currency.",
            "documents/16-mcp.md",
            &["calculate", "get_current_time", "convert_currency"],
            &["calculate", "get_current_time", "convert_currency"],
        ),
        q(
            "q08",
            "Какой размер окна и перекрытия используется в фиксированной стратегии нарезки?",
            "Окно 1200 символов, перекрытие 150 символов.",
            "documents/rag-handbook.pdf",
            &["1200", "150"],
            &["1200", "150"],
        ),
        q(
            "q09",
            "Какую формулу IDF использует hashed TF-IDF в руководстве по RAG?",
            "idf(t) = ln((N + 1) / (df(t) + 1)) + 1.",
            "documents/rag-handbook.pdf",
            &["idf", "ln", "df"],
            &["idf", "ln", "df"],
        ),
        q(
            "q10",
            "Каким файлом и какой переменной окружения настраивается список MCP-серверов в Дне 17?",
            "Файлом mcp-servers.json; путь переопределяется LAB17_MCP_CONFIG.",
            "documents/17-mcp-manager.md",
            &["LAB17_MCP_CONFIG", "mcp-servers.json"],
            &["LAB17_MCP_CONFIG", "mcp-servers.json"],
        ),
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetrievedRef {
    pub rank: usize,
    pub score: f32,
    pub chunk_id: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub matched_terms: Vec<String>,
    pub preview: String,
    pub matches_gold: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnswerRecord {
    pub answer: String,
    pub latency_ms: u128,
    pub usage: Option<Value>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchRow {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub gold_terms: Vec<String>,
    pub expected_terms: Vec<String>,
    pub retrieval_hit: bool,
    pub retrieval_rank: Option<usize>,
    pub retrieved: Vec<RetrievedRef>,
    pub rag: AnswerRecord,
    pub no_rag: AnswerRecord,
    pub rag_correct: bool,
    pub no_rag_correct: bool,
    pub error_kind: String,
    pub missing_terms: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BenchSummary {
    pub questions: usize,
    pub retrieval_hits: usize,
    pub retrieval_misses: usize,
    pub generation_misses: usize,
    pub rag_correct: usize,
    pub no_rag_correct: usize,
    pub rag_errors: usize,
    pub no_rag_errors: usize,
    pub avg_retrieval_rank: f32,
    pub avg_rag_latency_ms: u128,
    pub avg_no_rag_latency_ms: u128,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchResult {
    pub app: String,
    pub strategy: String,
    pub top_k: usize,
    pub model: String,
    pub created_at: String,
    pub rows: Vec<BenchRow>,
    pub summary: BenchSummary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedBenchmarks {
    pub fixed: Option<BenchResult>,
    pub structural: Option<BenchResult>,
}

impl BenchResult {
    pub fn run(
        store: &IndexStore,
        strategy: &str,
        top_k: usize,
        llm_config: &LlmConfig,
    ) -> Result<Self, String> {
        let top_k = top_k.clamp(1, 20);
        let mut rows = Vec::new();
        for question in questions() {
            let hits = store
                .search(strategy, &question.question, top_k)
                .map_err(|error| error.to_string())?;
            let retrieved: Vec<RetrievedRef> = hits
                .iter()
                .map(|hit| retrieved_ref(hit, &question))
                .collect();
            let retrieval_rank = retrieved
                .iter()
                .find(|item| item.matches_gold)
                .map(|item| item.rank);
            let retrieval_hit = retrieval_rank.is_some();

            let rag = match llm::answer(&question.question, &hits, llm_config) {
                Ok(answer) => AnswerRecord {
                    answer: answer.answer,
                    latency_ms: answer.latency_ms,
                    usage: answer.usage,
                    error: None,
                },
                Err(error) => AnswerRecord {
                    answer: String::new(),
                    latency_ms: 0,
                    usage: None,
                    error: Some(error.to_string()),
                },
            };
            let no_rag = match llm::answer_without_rag(&question.question, llm_config) {
                Ok(answer) => AnswerRecord {
                    answer: answer.answer,
                    latency_ms: answer.latency_ms,
                    usage: answer.usage,
                    error: None,
                },
                Err(error) => AnswerRecord {
                    answer: String::new(),
                    latency_ms: 0,
                    usage: None,
                    error: Some(error.to_string()),
                },
            };

            let rag_missing = missing_terms(&rag.answer, &question.expected_terms);
            let rag_correct = rag.error.is_none() && rag_missing.is_empty();
            let no_rag_correct = no_rag.error.is_none()
                && missing_terms(&no_rag.answer, &question.expected_terms).is_empty();
            let error_kind = if rag_correct {
                "ok"
            } else if !retrieval_hit {
                "retrieval_miss"
            } else {
                "generation_miss"
            }
            .to_string();

            rows.push(BenchRow {
                id: question.id,
                question: question.question,
                expected: question.expected,
                expected_source: question.expected_source,
                gold_terms: question.gold_terms,
                expected_terms: question.expected_terms,
                retrieval_hit,
                retrieval_rank,
                retrieved,
                rag,
                no_rag,
                rag_correct,
                no_rag_correct,
                error_kind,
                missing_terms: rag_missing,
            });
        }

        let summary = summarize(&rows);
        Ok(Self {
            app: "Day 22 — First RAG Request".to_string(),
            strategy: strategy.to_string(),
            top_k,
            model: llm_config.model.clone(),
            created_at: Local::now().to_rfc3339(),
            rows,
            summary,
        })
    }
}

fn retrieved_ref(hit: &SearchHit, question: &ControlQuestion) -> RetrievedRef {
    let text = normalize(&hit.chunk.text);
    let source_ok = hit.chunk.source.ends_with(&question.expected_source);
    let gold_ok = question
        .gold_terms
        .iter()
        .any(|term| text.contains(&normalize(term)));
    RetrievedRef {
        rank: hit.rank,
        score: hit.score,
        chunk_id: hit.chunk.chunk_id.clone(),
        source: hit.chunk.source.clone(),
        title: hit.chunk.title.clone(),
        section: hit.chunk.section.clone(),
        matched_terms: hit.matched_terms.clone(),
        preview: hit.chunk.text.chars().take(260).collect(),
        matches_gold: source_ok && gold_ok,
    }
}

fn summarize(rows: &[BenchRow]) -> BenchSummary {
    let mut summary = BenchSummary {
        questions: rows.len(),
        ..BenchSummary::default()
    };
    let mut rank_sum = 0usize;
    let mut rank_count = 0usize;
    let mut rag_latency = 0u128;
    let mut no_rag_latency = 0u128;
    for row in rows {
        if row.retrieval_hit {
            summary.retrieval_hits += 1;
            if let Some(rank) = row.retrieval_rank {
                rank_sum += rank;
                rank_count += 1;
            }
        } else {
            summary.retrieval_misses += 1;
        }
        if row.error_kind == "generation_miss" {
            summary.generation_misses += 1;
        }
        if row.rag_correct {
            summary.rag_correct += 1;
        }
        if row.no_rag_correct {
            summary.no_rag_correct += 1;
        }
        if row.rag.error.is_some() {
            summary.rag_errors += 1;
        }
        if row.no_rag.error.is_some() {
            summary.no_rag_errors += 1;
        }
        rag_latency += row.rag.latency_ms;
        no_rag_latency += row.no_rag.latency_ms;
    }
    summary.avg_retrieval_rank = if rank_count == 0 {
        0.0
    } else {
        round2(rank_sum as f32 / rank_count as f32)
    };
    summary.avg_rag_latency_ms = rag_latency / rows.len().max(1) as u128;
    summary.avg_no_rag_latency_ms = no_rag_latency / rows.len().max(1) as u128;
    summary
}

pub fn result_path(results_dir: &Path, strategy: &str) -> PathBuf {
    results_dir.join(format!("day22-benchmark-{strategy}.json"))
}

pub fn save_result(result: &BenchResult, results_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(results_dir)
        .map_err(|error| format!("не удалось создать {}: {error}", results_dir.display()))?;
    let path = result_path(results_dir, &result.strategy);
    let text = serde_json::to_string_pretty(result)
        .map_err(|error| format!("сериализация результата: {error}"))?;
    fs::write(&path, text).map_err(|error| format!("запись {}: {error}", path.display()))?;
    Ok(path)
}

pub fn load_result(results_dir: &Path, strategy: &str) -> Result<BenchResult, String> {
    let path = result_path(results_dir, strategy);
    let text =
        fs::read_to_string(&path).map_err(|error| format!("чтение {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("разбор {}: {error}", path.display()))
}

pub fn load_saved(results_dir: &Path) -> SavedBenchmarks {
    SavedBenchmarks {
        fixed: load_result(results_dir, "fixed").ok(),
        structural: load_result(results_dir, "structural").ok(),
    }
}

/// Нормализация для сравнения терминов: нижний регистр, ё → е, без лишних пробелов.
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

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_set_has_ten_questions() {
        let set = questions();
        assert_eq!(set.len(), 10);
        let mut ids: Vec<_> = set.iter().map(|question| question.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 10);
        for question in set {
            assert!(!question.question.trim().is_empty());
            assert!(!question.expected_terms.is_empty());
            assert!(!question.gold_terms.is_empty());
        }
    }

    #[test]
    fn answer_check_is_case_insensitive() {
        let terms = vec![
            "LAB18_SCHEDULER_DIR".to_string(),
            "scheduler-results".to_string(),
        ];
        assert!(
            missing_terms("каталог Scheduler-Results и lab18_scheduler_dir", &terms).is_empty()
        );
        let missing = missing_terms("только scheduler-results", &terms);
        assert_eq!(missing, vec!["LAB18_SCHEDULER_DIR".to_string()]);
    }
}
