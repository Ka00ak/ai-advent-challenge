//! Быстрые проверки Дня 22: контрольный набор, индекс, поиск и сохранённый прогон.

use std::path::Path;
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::bench;
use crate::embedding::{DIMENSION, norm};
use crate::index::IndexStore;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub title: String,
    /// pass | fail | warn
    pub status: String,
    pub detail: String,
    pub ms: u128,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckRun {
    pub ran_at: String,
    pub duration_ms: u128,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub warned: usize,
    pub results: Vec<CheckResult>,
}

pub fn run_all(store: &IndexStore, results_dir: &Path, llm_configured: bool) -> CheckRun {
    let started = Instant::now();
    let mut results = Vec::new();

    results.push(check(
        "questions-count",
        "10 контрольных вопросов",
        || {
            let questions = bench::questions();
            if questions.len() == 10 {
                Ok("набор полный, у каждого вопроса есть ожидание и документ".to_string())
            } else {
                Err(format!("в наборе {} вопросов", questions.len()))
            }
        },
    ));

    results.push(check(
        "questions-sources",
        "Документы-источники есть в корпусе",
        || {
            let questions = bench::questions();
            let missing: Vec<String> = questions
                .iter()
                .filter(|question| {
                    !store
                        .corpus
                        .documents
                        .iter()
                        .any(|document| document.source.ends_with(&question.expected_source))
                })
                .map(|question| question.expected_source.clone())
                .collect();
            if missing.is_empty() {
                Ok(format!("{} источников найдено", questions.len()))
            } else {
                Err(format!("не найдены: {}", missing.join(", ")))
            }
        },
    ));

    results.push(check(
        "questions-gold",
        "Маркеры ответов встречаются в документах",
        || {
            let mut bad = Vec::new();
            for question in bench::questions() {
                let Some(document) = store
                    .corpus
                    .documents
                    .iter()
                    .find(|document| document.source.ends_with(&question.expected_source))
                else {
                    bad.push(format!("{}: нет документа", question.id));
                    continue;
                };
                let text = bench::normalize(&document.text);
                for term in &question.gold_terms {
                    if !text.contains(&bench::normalize(term)) {
                        bad.push(format!("{}: нет «{term}»", question.id));
                    }
                }
            }
            if bad.is_empty() {
                Ok("все gold-термины найдены в исходниках".to_string())
            } else {
                Err(bad.join("; "))
            }
        },
    ));

    results.push(check(
        "index-both",
        "Обе версии индекса непустые",
        || {
            if store.fixed.chunks.is_empty() || store.structural.chunks.is_empty() {
                Err("один из индексов пуст".to_string())
            } else {
                Ok(format!(
                    "fixed: {} чанков, structural: {} чанков",
                    store.fixed.chunks.len(),
                    store.structural.chunks.len()
                ))
            }
        },
    ));

    results.push(check(
        "embedding",
        "Векторы нужной размерности и нормированы",
        || {
            let mut checked = 0usize;
            for index in [&store.fixed, &store.structural] {
                for chunk in index.chunks.iter().take(80) {
                    if chunk.embedding.len() != DIMENSION {
                        return Err(format!(
                            "{}: размерность {}",
                            chunk.chunk_id,
                            chunk.embedding.len()
                        ));
                    }
                    if (norm(&chunk.embedding) - 1.0).abs() > 0.01 {
                        return Err(format!(
                            "{}: норма {}",
                            chunk.chunk_id,
                            norm(&chunk.embedding)
                        ));
                    }
                    checked += 1;
                }
            }
            Ok(format!("{checked} векторов, {DIMENSION}d, L2"))
        },
    ));

    results.push(check(
        "retrieval-structural",
        "Structural: нужный документ попадает в top-5",
        || retrieval_check(store, "structural"),
    ));
    results.push(check(
        "retrieval-fixed",
        "Fixed: нужный документ попадает в top-5",
        || retrieval_check(store, "fixed"),
    ));

    results.push(check(
        "benchmark-saved",
        "Прогон RAG/no-RAG сохранён",
        || {
            let saved = bench::load_saved(results_dir);
            match (&saved.fixed, &saved.structural) {
                (Some(fixed), Some(structural)) => Ok(format!(
                    "fixed: RAG {}/{}, structural: RAG {}/{}",
                    fixed.summary.rag_correct,
                    fixed.summary.questions,
                    structural.summary.rag_correct,
                    structural.summary.questions
                )),
                _ => {
                    Err("запустите бенчмарк в интерфейсе или `cargo run -- benchmark`".to_string())
                }
            }
        },
    ));

    results.push(check(
        "benchmark-effect",
        "RAG отвечает точнее, чем no-RAG",
        || {
            let saved = bench::load_saved(results_dir);
            let Some(result) = saved.structural.or(saved.fixed) else {
                return Err("нет сохранённого прогона".to_string());
            };
            if result.summary.rag_correct > result.summary.no_rag_correct {
                Ok(format!(
                    "RAG {} / no-RAG {} из {}",
                    result.summary.rag_correct,
                    result.summary.no_rag_correct,
                    result.summary.questions
                ))
            } else {
                Err(format!(
                    "RAG {} ≤ no-RAG {}",
                    result.summary.rag_correct, result.summary.no_rag_correct
                ))
            }
        },
    ));

    let mut llm_check = check("deepseek", "DeepSeek доступен", || {
        if llm_configured {
            Ok("DEEPSEEK_API_KEY задан".to_string())
        } else {
            Err("DEEPSEEK_API_KEY не задан: live-прогон недоступен".to_string())
        }
    });
    if !llm_configured {
        llm_check.status = "warn".to_string();
    }
    results.push(llm_check);

    let passed = results.iter().filter(|item| item.status == "pass").count();
    let warned = results.iter().filter(|item| item.status == "warn").count();
    let failed = results.iter().filter(|item| item.status == "fail").count();
    CheckRun {
        ran_at: Local::now().to_rfc3339(),
        duration_ms: started.elapsed().as_millis(),
        total: results.len(),
        passed,
        failed,
        warned,
        results,
    }
}

fn retrieval_check(store: &IndexStore, strategy: &str) -> Result<String, String> {
    let mut hits = 0usize;
    let mut misses = Vec::new();
    for question in bench::questions() {
        let results = store
            .search(strategy, &question.question, 5)
            .map_err(|error| error.to_string())?;
        let found = results.iter().any(|hit| {
            hit.chunk.source.ends_with(&question.expected_source)
                && question
                    .gold_terms
                    .iter()
                    .any(|term| bench::normalize(&hit.chunk.text).contains(&bench::normalize(term)))
        });
        if found {
            hits += 1;
        } else {
            misses.push(question.id);
        }
    }
    if hits >= 6 {
        Ok(format!(
            "{hits}/10 (базовая линия Дня 22), промахи: {}",
            if misses.is_empty() {
                "нет".to_string()
            } else {
                misses.join(", ")
            }
        ))
    } else {
        Err(format!("{hits}/10, промахи: {}", misses.join(", ")))
    }
}

fn check<F>(id: &str, title: &str, body: F) -> CheckResult
where
    F: FnOnce() -> Result<String, String>,
{
    let started = Instant::now();
    let (status, detail) = match body() {
        Ok(detail) => ("pass", detail),
        Err(detail) => ("fail", detail),
    };
    CheckResult {
        id: id.to_string(),
        title: title.to_string(),
        status: status.to_string(),
        detail,
        ms: started.elapsed().as_millis(),
    }
}
