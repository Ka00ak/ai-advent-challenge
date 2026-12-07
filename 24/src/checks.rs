//! Проверки Дня 24: источники, цитаты, дословность и вопросы-ловушки.

use std::path::Path;
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::answers::{looks_like_refusal, verify_quote};
use crate::bench;
use crate::embedding::norm;
use crate::index::IndexStore;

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
        "sets",
        "10 вопросов + 5 ловушек",
        || {
            let questions = bench::questions().len();
            let traps = bench::traps().len();
            if questions == 10 && traps == 5 {
                Ok(format!("{questions} answerable + {traps} traps"))
            } else {
                Err(format!("{questions} + {traps}"))
            }
        },
    ));

    results.push(check(
        "sources-exist",
        "Документы-источники есть в корпусе",
        || {
            let missing: Vec<String> = bench::questions()
                .into_iter()
                .filter(|question| {
                    !store
                        .corpus
                        .documents
                        .iter()
                        .any(|document| document.source.ends_with(&question.expected_source))
                })
                .map(|question| question.expected_source)
                .collect();
            if missing.is_empty() {
                Ok("10/10 источников найдено".to_string())
            } else {
                Err(format!("не найдены: {}", missing.join(", ")))
            }
        },
    ));

    results.push(check("quote-verifier", "Проверка цитат находит подстроку", || {
        let text = "Каталог по умолчанию — `scheduler-results/` внутри проекта. Переопределяется `LAB18_SCHEDULER_DIR`.";
        if verify_quote(text, "каталог по умолчанию — `scheduler-results/`")
            && !verify_quote(text, "каталог по умолчанию — `results/`")
        {
            Ok("точная цитата принята, изменённая отклонена".to_string())
        } else {
            Err("верификатор цитат работает неверно".to_string())
        }
    }));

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
        "saved-answers",
        "10 ответов с источниками и цитатами",
        || match bench::load_answers(results_dir) {
            Ok(result) => {
                let s = &result.summary;
                if s.with_sources == 10 && s.with_citations == 10 {
                    Ok(format!(
                        "источники 10/10, цитаты 10/10, верных ответов {}",
                        s.answer_correct
                    ))
                } else {
                    Err(format!(
                        "источники {}/10, цитаты {}/10",
                        s.with_sources, s.with_citations
                    ))
                }
            }
            Err(_) => Err("запустите бенчмарк".to_string()),
        },
    ));

    results.push(check(
        "quotes-verified",
        "Цитаты подтверждаются источниками",
        || match bench::load_answers(results_dir) {
            Ok(result) => {
                let s = &result.summary;
                if s.verified_quotes + s.unverified_quotes == 0 {
                    return Err("в ответах нет цитат".to_string());
                }
                if s.unverified_rate <= 0.2 {
                    Ok(format!(
                        "verified {}, unverified {}, доля {}%",
                        s.verified_quotes,
                        s.unverified_quotes,
                        (s.unverified_rate * 100.0).round()
                    ))
                } else {
                    Err(format!(
                        "не подтверждено {} из {} цитат",
                        s.unverified_quotes,
                        s.verified_quotes + s.unverified_quotes
                    ))
                }
            }
            Err(_) => Err("нет сохранённых ответов".to_string()),
        },
    ));

    results.push(check(
        "meaning",
        "Смысл ответа подтверждён цитатами",
        || match bench::load_answers(results_dir) {
            Ok(result) if result.summary.meaning_supported >= 7 => Ok(format!(
                "{} / 10 ответов: факты есть и в ответе, и в цитатах",
                result.summary.meaning_supported
            )),
            Ok(result) => Err(format!(
                "только {} / 10 подтверждены цитатами",
                result.summary.meaning_supported
            )),
            Err(_) => Err("нет сохранённых ответов".to_string()),
        },
    ));

    results.push(check(
        "refusal-rule",
        "Режим «не знаю» срабатывает",
        || match bench::load_traps(results_dir) {
            Ok(result) => {
                let refused = result
                    .rows
                    .iter()
                    .filter(|row| row.refused || looks_like_refusal(&row.answer.answer))
                    .count();
                if refused > 0 {
                    Ok(format!(
                        "отказ {} из {} ловушек, выдумано {}",
                        refused, result.summary.questions, result.summary.hallucinated
                    ))
                } else {
                    Err("ни один ответ на ловушку не отказался".to_string())
                }
            }
            Err(_) => Err("запустите прогон ловушек".to_string()),
        },
    ));

    results.push(check(
        "trap-hallucinations",
        "На ловушках нет массовых галлюцинаций",
        || match bench::load_traps(results_dir) {
            Ok(result) => {
                if result.summary.hallucinated <= 1 {
                    Ok(format!(
                        "выдумано {} из {}; отказ {}",
                        result.summary.hallucinated,
                        result.summary.questions,
                        result.summary.refused
                    ))
                } else {
                    Err(format!(
                        "выдумано {} из {} ответов",
                        result.summary.hallucinated, result.summary.questions
                    ))
                }
            }
            Err(_) => Err("нет сохранённого прогона ловушек".to_string()),
        },
    ));

    let mut llm_check = check("deepseek", "DeepSeek доступен", || {
        if llm_configured {
            Ok("DEEPSEEK_API_KEY задан".to_string())
        } else {
            Err("ключ не задан: live-ответы недоступны".to_string())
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
