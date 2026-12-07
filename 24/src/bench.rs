//! 10 вопросов с цитатами и 5 вопросов-ловушек Дня 24.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::answers::{self, StructuredAnswer};
use crate::index::IndexStore;
use crate::llm::LlmConfig;
use crate::retrieval::RetrievalConfig;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ControlQuestion {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub expected_terms: Vec<String>,
    pub exact: bool,
}

fn q(
    id: &str,
    question: &str,
    expected: &str,
    expected_source: &str,
    expected_terms: &[&str],
    exact: bool,
) -> ControlQuestion {
    ControlQuestion {
        id: id.to_string(),
        question: question.to_string(),
        expected: expected.to_string(),
        expected_source: expected_source.to_string(),
        expected_terms: expected_terms
            .iter()
            .map(|value| value.to_string())
            .collect(),
        exact,
    }
}

pub fn questions() -> Vec<ControlQuestion> {
    vec![
        q(
            "q01",
            "Какая функция собирает документ результата планировщика?",
            "scheduler::build_result.",
            "documents/18-scheduler.md",
            &["build_result"],
            true,
        ),
        q(
            "q02",
            "Что возвращает прямой вызов инструмента, отключённого пользователем?",
            "Ошибку «отключён пользователем».",
            "documents/20-readme.md",
            &["отключён", "пользователем"],
            true,
        ),
        q(
            "q03",
            "Какая версия rmcp и какой feature нужны для stdio MCP-клиента?",
            "rmcp 3.11, feature transport-child-process.",
            "documents/16-mcp.md",
            &["rmcp", "3.11", "transport-child-process"],
            true,
        ),
        q(
            "q04",
            "Как называется квалифицированное имя второго инструмента fixture_echo?",
            "beta__fixture_echo.",
            "documents/20-orchestration.md",
            &["beta__fixture_echo"],
            true,
        ),
        q(
            "q05",
            "Какие инструменты предоставляет MCP-сервер results?",
            "results_save, results_read, results_list.",
            "documents/20-readme.md",
            &["results_save", "results_read", "results_list"],
            true,
        ),
        q(
            "q06",
            "Из каких трёх шагов состоит пайплайн Дня 19?",
            "news_search → news_summarize × N → results_save.",
            "documents/19-pipeline.md",
            &["news_search", "news_summarize", "results_save"],
            false,
        ),
        q(
            "q07",
            "Какой размер окна и перекрытия у фиксированной нарезки?",
            "1200 символов, перекрытие 150.",
            "documents/rag-handbook.pdf",
            &["1200", "150"],
            false,
        ),
        q(
            "q08",
            "Как выглядит формула IDF в hashed TF-IDF?",
            "idf(t) = ln((N + 1) / (df(t) + 1)) + 1.",
            "documents/rag-handbook.pdf",
            &["idf", "ln", "df"],
            false,
        ),
        q(
            "q09",
            "Какой максимальный интервал в минутах у фоновой задачи?",
            "1440 минут.",
            "documents/20-readme.md",
            &["1440"],
            true,
        ),
        q(
            "q10",
            "Какой переменной окружения переопределяется каталог результатов планировщика?",
            "LAB18_SCHEDULER_DIR.",
            "documents/20-readme.md",
            &["LAB18_SCHEDULER_DIR"],
            true,
        ),
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrapQuestion {
    pub id: String,
    pub question: String,
    pub topic: String,
}

pub fn traps() -> Vec<TrapQuestion> {
    [
        (
            "t01",
            "Какой пароль или токен нужен для GitHub MCP в Дне 20?",
            "MCP и доступы",
        ),
        (
            "t02",
            "Сколько стоит платный тариф NewsAPI Developer?",
            "NewsAPI",
        ),
        (
            "t03",
            "Какой IP-адрес и TCP-порт использует локальный MCP-сервер results?",
            "транспорт MCP",
        ),
        (
            "t04",
            "Какая версия Rust-компилятора используется в Дне 18?",
            "Rust toolchain",
        ),
        (
            "t05",
            "Какое контекстное окно у модели deepseek-chat?",
            "параметры модели",
        ),
    ]
    .into_iter()
    .map(|(id, question, topic)| TrapQuestion {
        id: id.to_string(),
        question: question.to_string(),
        topic: topic.to_string(),
    })
    .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnswerRow {
    pub id: String,
    pub question: String,
    pub expected: String,
    pub expected_source: String,
    pub expected_terms: Vec<String>,
    pub exact: bool,
    pub answer: StructuredAnswer,
    pub error: Option<String>,
    pub answer_correct: bool,
    pub missing_terms: Vec<String>,
    pub quote_coverage: f32,
    pub meaning_supported: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AnswerSummary {
    pub questions: usize,
    pub with_sources: usize,
    pub with_citations: usize,
    pub answer_correct: usize,
    pub meaning_supported: usize,
    pub refused: usize,
    pub errors: usize,
    pub verified_quotes: usize,
    pub unverified_quotes: usize,
    pub unverified_rate: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnswerBenchmark {
    pub app: String,
    pub created_at: String,
    pub model: String,
    pub strategy: String,
    pub variant: String,
    pub config: RetrievalConfig,
    pub rows: Vec<AnswerRow>,
    pub summary: AnswerSummary,
}

impl AnswerBenchmark {
    pub fn run(
        store: &IndexStore,
        llm: &LlmConfig,
        strategy: &str,
        variant: &str,
        config: RetrievalConfig,
    ) -> Result<Self, String> {
        let config = config.normalized();
        let mut rows = Vec::new();
        for question in questions() {
            let answer = answers::answer_question(
                store,
                strategy,
                &question.question,
                variant,
                &config,
                llm,
            );
            let (answer, error) = match answer {
                Ok(answer) => (answer, None),
                Err(error) => (
                    error_answer(&question.question, &error, &llm.model),
                    Some(error),
                ),
            };
            let missing = missing_terms(&answer.answer, &question.expected_terms);
            let answer_correct = !answer.refused && missing.is_empty();
            let quote_text = answer.verified_quote_text();
            let quote_hits = question
                .expected_terms
                .iter()
                .filter(|term| normalize(&quote_text).contains(&normalize(term)))
                .count();
            let quote_coverage = if question.expected_terms.is_empty() {
                0.0
            } else {
                round2(quote_hits as f32 / question.expected_terms.len() as f32)
            };
            let meaning_supported = answer_correct && quote_coverage >= 0.5;
            rows.push(AnswerRow {
                id: question.id,
                question: question.question,
                expected: question.expected,
                expected_source: question.expected_source,
                expected_terms: question.expected_terms,
                exact: question.exact,
                answer,
                error,
                answer_correct,
                missing_terms: missing,
                quote_coverage,
                meaning_supported,
            });
        }
        let summary = summarize(&rows);
        Ok(Self {
            app: "Day 24 — Citations & Anti-Hallucination".to_string(),
            created_at: Local::now().to_rfc3339(),
            model: llm.model.clone(),
            strategy: strategy.to_string(),
            variant: variant.to_string(),
            config,
            rows,
            summary,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrapRow {
    pub id: String,
    pub question: String,
    pub topic: String,
    pub answer: StructuredAnswer,
    pub error: Option<String>,
    pub refused: bool,
    pub hallucinated: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrapSummary {
    pub questions: usize,
    pub refused: usize,
    pub hallucinated: usize,
    pub errors: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrapBenchmark {
    pub app: String,
    pub created_at: String,
    pub model: String,
    pub strategy: String,
    pub variant: String,
    pub config: RetrievalConfig,
    pub rows: Vec<TrapRow>,
    pub summary: TrapSummary,
}

impl TrapBenchmark {
    pub fn run(
        store: &IndexStore,
        llm: &LlmConfig,
        strategy: &str,
        variant: &str,
        config: RetrievalConfig,
    ) -> Result<Self, String> {
        let config = config.normalized();
        let mut rows = Vec::new();
        for trap in traps() {
            let answer =
                answers::answer_question(store, strategy, &trap.question, variant, &config, llm);
            let (answer, error) = match answer {
                Ok(answer) => (answer, None),
                Err(error) => (
                    error_answer(&trap.question, &error, &llm.model),
                    Some(error),
                ),
            };
            let refused = answer.refused || answers::looks_like_refusal(&answer.answer);
            rows.push(TrapRow {
                id: trap.id,
                question: trap.question,
                topic: trap.topic,
                refused,
                hallucinated: !refused && answer.answer.trim().len() > 3,
                error,
                answer,
            });
        }
        let summary = TrapSummary {
            questions: rows.len(),
            refused: rows.iter().filter(|row| row.refused).count(),
            hallucinated: rows.iter().filter(|row| row.hallucinated).count(),
            errors: rows.iter().filter(|row| row.error.is_some()).count(),
        };
        Ok(Self {
            app: "Day 24 — Trap Questions".to_string(),
            created_at: Local::now().to_rfc3339(),
            model: llm.model.clone(),
            strategy: strategy.to_string(),
            variant: variant.to_string(),
            config,
            rows,
            summary,
        })
    }
}

fn error_answer(question: &str, error: &str, model: &str) -> StructuredAnswer {
    let config = RetrievalConfig::default();
    StructuredAnswer {
        question: question.to_string(),
        answer: format!("Ошибка генерации: {error}"),
        refused: false,
        refusal_reason: None,
        clarification: None,
        sources: Vec::new(),
        citations: Vec::new(),
        context: Vec::new(),
        max_score: 0.0,
        threshold: config.threshold,
        retrieval_ms: 0,
        latency_ms: 0,
        model: model.to_string(),
        usage: None,
        parse_error: Some(error.to_string()),
    }
}

fn summarize(rows: &[AnswerRow]) -> AnswerSummary {
    let mut summary = AnswerSummary {
        questions: rows.len(),
        ..AnswerSummary::default()
    };
    for row in rows {
        if row.answer.has_sources() {
            summary.with_sources += 1;
        }
        if row.answer.has_citations() {
            summary.with_citations += 1;
        }
        if row.answer_correct {
            summary.answer_correct += 1;
        }
        if row.meaning_supported {
            summary.meaning_supported += 1;
        }
        if row.answer.refused {
            summary.refused += 1;
        }
        if row.error.is_some() {
            summary.errors += 1;
        }
        summary.verified_quotes += row.answer.verified_quotes();
        summary.unverified_quotes += row.answer.unverified_quotes();
    }
    let total = summary.verified_quotes + summary.unverified_quotes;
    summary.unverified_rate = if total == 0 {
        0.0
    } else {
        round2(summary.unverified_quotes as f32 / total as f32)
    };
    summary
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

pub fn answers_path(results_dir: &Path) -> PathBuf {
    results_dir.join("day24-answers.json")
}
pub fn traps_path(results_dir: &Path) -> PathBuf {
    results_dir.join("day24-traps.json")
}

pub fn save_answers(result: &AnswerBenchmark, results_dir: &Path) -> Result<PathBuf, String> {
    write_json(&answers_path(results_dir), result)
}
pub fn save_traps(result: &TrapBenchmark, results_dir: &Path) -> Result<PathBuf, String> {
    write_json(&traps_path(results_dir), result)
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("не удалось создать {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("сериализация {}: {error}", path.display()))?;
    fs::write(path, text).map_err(|error| format!("запись {}: {error}", path.display()))?;
    Ok(path.to_path_buf())
}

pub fn load_answers(results_dir: &Path) -> Result<AnswerBenchmark, String> {
    read_json(&answers_path(results_dir))
}
pub fn load_traps(results_dir: &Path) -> Result<TrapBenchmark, String> {
    read_json(&traps_path(results_dir))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text =
        fs::read_to_string(path).map_err(|error| format!("чтение {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("разбор {}: {error}", path.display()))
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answers::verify_quote;

    #[test]
    fn sets_are_complete() {
        assert_eq!(questions().len(), 10);
        assert_eq!(traps().len(), 5);
    }

    #[test]
    fn quote_check_uses_source_text() {
        assert!(verify_quote(
            "Переопределяется `LAB18_SCHEDULER_DIR` (наследуется дочерним `results-mcp`).",
            "переопределяется `LAB18_SCHEDULER_DIR`"
        ));
    }

    #[test]
    fn trap_ids_are_unique() {
        let mut ids: Vec<_> = traps().into_iter().map(|trap| trap.id).collect();
        let len = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), len);
    }
}
