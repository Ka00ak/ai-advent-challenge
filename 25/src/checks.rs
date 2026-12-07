//! Проверки Дня 25: сценарии, восстановление вопросов, источники и память цели.

use std::path::Path;
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::embedding::norm;
use crate::index::IndexStore;
use crate::scenarios;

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
        "scenarios",
        "2 сценария по 10–15 сообщений",
        || {
            let list = scenarios::scenarios();
            if list.len() != 2 {
                return Err(format!("сценариев: {}", list.len()));
            }
            let mut bad = Vec::new();
            for scenario in &list {
                let count = scenario.messages.len();
                let incomplete = scenario
                    .messages
                    .iter()
                    .filter(|message| message.expect.is_some())
                    .count();
                if !(10..=15).contains(&count) || incomplete != 5 {
                    bad.push(format!(
                        "{}: {count} сообщений, {incomplete} неполных",
                        scenario.id
                    ));
                }
            }
            if bad.is_empty() {
                Ok("по 10 сообщений и 5 неполных вопросов в каждом".to_string())
            } else {
                Err(bad.join("; "))
            }
        },
    ));

    results.push(check(
        "index",
        "Обе версии индекса непустые",
        || {
            if store.fixed.chunks.is_empty() || store.structural.chunks.is_empty() {
                Err("один из индексов пуст".to_string())
            } else {
                Ok(format!(
                    "fixed {} / structural {}",
                    store.fixed.chunks.len(),
                    store.structural.chunks.len()
                ))
            }
        },
    ));

    results.push(check("vectors", "Векторы 384d и L2", || {
        for index in [&store.fixed, &store.structural] {
            for chunk in index.chunks.iter().take(60) {
                if chunk.embedding.len() != 384 || (norm(&chunk.embedding) - 1.0).abs() > 0.01 {
                    return Err(format!("{}: вектор некорректен", chunk.chunk_id));
                }
            }
        }
        Ok("120 векторов проверено".to_string())
    }));

    results.push(check(
        "saved",
        "Сценарии прогнаны и сохранены",
        || match scenarios::load(results_dir) {
            Ok(result) => Ok(format!(
                "{} сценариев, {} сообщений",
                result.summary.scenarios, result.summary.messages
            )),
            Err(_) => Err("запустите бенчмарк сценариев".to_string()),
        },
    ));

    results.push(check(
        "restore",
        "Восстановление вопроса улучшает поиск",
        || match scenarios::load(results_dir) {
            Ok(result) => {
                let s = &result.summary;
                if s.restored_hits > s.original_hits {
                    Ok(format!(
                        "original {}/{} → restored {}/{}",
                        s.original_hits, s.incomplete, s.restored_hits, s.incomplete
                    ))
                } else {
                    Err(format!(
                        "restored {} ≤ original {}",
                        s.restored_hits, s.original_hits
                    ))
                }
            }
            Err(_) => Err("нет сохранённых сценариев".to_string()),
        },
    ));

    results.push(check(
        "sources",
        "Ассистент продолжает выдавать источники",
        || match scenarios::load(results_dir) {
            Ok(result) => {
                let s = &result.summary;
                if s.source_turns >= 15 {
                    Ok(format!(
                        "{}/{} ответов с источниками",
                        s.source_turns, s.messages
                    ))
                } else {
                    Err(format!(
                        "только {}/{} ответов с источниками",
                        s.source_turns, s.messages
                    ))
                }
            }
            Err(_) => Err("нет сохранённых сценариев".to_string()),
        },
    ));

    results.push(check(
        "goal",
        "Цель диалога не теряется к концу",
        || match scenarios::load(results_dir) {
            Ok(result) => {
                if result.summary.goals_preserved == 2 {
                    Ok("2/2 сценария сохранили цель в памяти".to_string())
                } else {
                    Err(format!(
                        "цель сохранена в {}/2 сценариях",
                        result.summary.goals_preserved
                    ))
                }
            }
            Err(_) => Err("нет сохранённых сценариев".to_string()),
        },
    ));

    results.push(check(
        "original-misses",
        "Исходные неполные фразы действительно промахиваются",
        || match scenarios::load(results_dir) {
            Ok(result) => {
                let misses = result.summary.incomplete - result.summary.original_hits;
                if misses >= 3 {
                    Ok(format!(
                        "промахов исходной фразы: {misses}/{}",
                        result.summary.incomplete
                    ))
                } else {
                    Err(format!(
                        "только {misses} промахов: сценарии слишком явные (restored {} hits)",
                        result.summary.restored_hits
                    ))
                }
            }
            Err(_) => Err("нет сохранённых сценариев".to_string()),
        },
    ));

    let mut llm_check = check("deepseek", "DeepSeek доступен", || {
        if llm_configured {
            Ok("DEEPSEEK_API_KEY задан".to_string())
        } else {
            Err("ключ не задан: чат и сценарии недоступны".to_string())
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
