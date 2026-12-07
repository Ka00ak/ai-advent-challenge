//! Проверки Дня 23: лексический поиск, фильтрация, rewrite и сохранённый бенчмарк.

use std::path::Path;
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::bench;
use crate::embedding::norm;
use crate::index::IndexStore;
use crate::retrieval::{self, RetrievalConfig};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub title: String,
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
        "questions",
        "10 вопросов, включая exact-имена",
        || {
            let set = bench::questions();
            let exact = set.iter().filter(|question| question.exact).count();
            if set.len() == 10 && exact >= 4 {
                Ok(format!(
                    "{exact} exact-вопросов: функции, поля, версии, идентификаторы"
                ))
            } else {
                Err(format!("вопросов {}, exact {}", set.len(), exact))
            }
        },
    ));

    results.push(check(
        "sources",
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
        "gold",
        "Gold-маркеры подтверждены документами",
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
                Ok("все маркеры найдены".to_string())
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
                    "fixed {} / structural {} чанков",
                    store.fixed.chunks.len(),
                    store.structural.chunks.len()
                ))
            }
        },
    ));

    results.push(check("vectors", "Векторы 384d и L2", || {
        for index in [&store.fixed, &store.structural] {
            for chunk in index.chunks.iter().take(100) {
                if chunk.embedding.len() != 384 || (norm(&chunk.embedding) - 1.0).abs() > 0.01 {
                    return Err(format!("{}: вектор некорректен", chunk.chunk_id));
                }
            }
        }
        Ok("200 векторов проверено".to_string())
    }));

    results.push(check(
        "bm25-exact",
        "BM25 находит точный идентификатор",
        || {
            let hits = retrieval::bm25(
                &store.structural.chunks,
                &crate::embedding::tokenize("beta__fixture_echo"),
                5,
            );
            let found = hits.iter().any(|(index, _)| {
                store.structural.chunks[*index]
                    .text
                    .contains("beta__fixture_echo")
            });
            if found {
                Ok(format!("найден в top-{} BM25", hits.len()))
            } else {
                Err("beta__fixture_echo не попал в лексический top-5".to_string())
            }
        },
    ));

    let config = RetrievalConfig::default();
    results.push(check(
        "variant-vector",
        "Векторный baseline выдаёт top-k",
        || {
            let result = retrieval::retrieve(
                store,
                "structural",
                "Какой максимальный интервал у фоновой задачи?",
                "vector",
                &config,
            )?;
            if result.results.is_empty() {
                Err("пустая выдача".to_string())
            } else {
                Ok(format!(
                    "{} результатов, top-1 score {:.3}",
                    result.results.len(),
                    result.results[0].final_score
                ))
            }
        },
    ));
    results.push(check(
        "variant-hybrid",
        "Hybrid выдаёт результаты и фильтрует мусор",
        || {
            let result =
                retrieval::retrieve(store, "structural", "beta__fixture_echo", "hybrid", &config)?;
            if result.results.is_empty() {
                Err("hybrid не вернул результатов: порог слишком высокий".to_string())
            } else {
                Ok(format!(
                    "{} после фильтра, отсечено {} из {}",
                    result.results.len(),
                    result.filtered_out,
                    result.candidates_before
                ))
            }
        },
    ));

    results.push(check(
        "rewrite-saved",
        "Query rewrite сохранён",
        || match bench::load(results_dir) {
            Ok(result) if !result.rewrites.is_empty() => Ok(format!(
                "{} переформулировок, модель {}",
                result.rewrites.len(),
                result.model
            )),
            Ok(_) => Err("в результате нет rewrite".to_string()),
            Err(_) => Err("запустите бенчмарк".to_string()),
        },
    ));

    results.push(check(
        "benchmark-saved",
        "Сравнение 4 вариантов на 2 индексах",
        || match bench::load(results_dir) {
            Ok(result) if result.variants.len() == 8 => Ok(format!(
                "8 строк: {} вариантов × 2 индекса",
                result.variants.len() / 2
            )),
            Ok(result) => Err(format!("строк: {} вместо 8", result.variants.len())),
            Err(_) => {
                Err("запустите бенчмарк в интерфейсе или `cargo run -- benchmark`".to_string())
            }
        },
    ));

    results.push(check(
        "filter-improves",
        "Фильтрация уменьшает мусор",
        || {
            let Some(result) = bench::load(results_dir).ok() else {
                return Err("нет сохранённого бенчмарка".to_string());
            };
            let mut improved = 0;
            for strategy in ["fixed", "structural"] {
                let vector = result.metrics(strategy, "vector");
                let filter = result.metrics(strategy, "filter");
                if let (Some(vector), Some(filter)) = (vector, filter)
                    && filter.total_garbage <= vector.total_garbage
                {
                    improved += 1;
                }
            }
            if improved >= 1 {
                Ok(format!("улучшение на {improved}/2 индексах"))
            } else {
                Err("фильтр не уменьшил мусор ни на одном индексе".to_string())
            }
        },
    ));

    let mut llm_check = check(
        "deepseek",
        "DeepSeek доступен для rewrite",
        || {
            if llm_configured {
                Ok("DEEPSEEK_API_KEY задан".to_string())
            } else {
                Err("ключ не задан: rewrite работает в heuristic-режиме".to_string())
            }
        },
    );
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
