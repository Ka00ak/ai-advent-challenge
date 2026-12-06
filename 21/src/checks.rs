//! Быстрые проверки индекса, которые запускаются прямо из веб-интерфейса.

use std::fs;
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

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

pub fn run_all(store: &IndexStore) -> CheckRun {
    let started = Instant::now();
    let mut results = Vec::new();

    results.push(check(
        "corpus-pages",
        "Корпус не меньше 20 страниц",
        || {
            let stats = store.corpus.stats();
            if stats.pages >= 20.0 {
                Ok(format!(
                    "{} документов, {:.1} страниц, {} символов",
                    stats.documents, stats.pages, stats.chars
                ))
            } else {
                Err(format!("только {:.1} страниц", stats.pages))
            }
        },
    ));

    results.push(check(
        "corpus-formats",
        "Есть минимум 3 формата документов",
        || {
            let stats = store.corpus.stats();
            if stats.formats.len() >= 3 {
                Ok(stats
                    .formats
                    .iter()
                    .map(|(format, count)| format!("{format}: {count}"))
                    .collect::<Vec<_>>()
                    .join(", "))
            } else {
                Err(format!("форматов: {}", stats.formats.len()))
            }
        },
    ));

    results.push(check(
        "pdf-extracted",
        "PDF извлечён в текст",
        || {
            let pdf = store
                .corpus
                .documents
                .iter()
                .find(|document| matches!(document.format, crate::corpus::DocFormat::Pdf));
            match pdf {
                Some(document) if document.chars > 1000 => Ok(format!(
                    "{}: {} символов, {:.1} страниц",
                    document.source, document.chars, document.pages
                )),
                Some(document) => Err(format!("{}: слишком мало текста", document.source)),
                None => Err("в корпусе нет PDF".to_string()),
            }
        },
    ));

    results.push(check(
        "both-indexes",
        "Обе стратегии создали чанки",
        || {
            if store.fixed.chunks.is_empty() {
                return Err("fixed пуст".to_string());
            }
            if store.structural.chunks.is_empty() {
                return Err("structural пуст".to_string());
            }
            Ok(format!(
                "fixed: {}, structural: {}",
                store.fixed.chunks.len(),
                store.structural.chunks.len()
            ))
        },
    ));

    results.push(check("unique-ids", "chunk_id уникальны", || {
        let mut ids = std::collections::HashSet::new();
        let mut duplicates = 0usize;
        for chunk in store
            .fixed
            .chunks
            .iter()
            .chain(store.structural.chunks.iter())
        {
            if !ids.insert(chunk.chunk_id.clone()) {
                duplicates += 1;
            }
        }
        if duplicates == 0 {
            Ok(format!("{} уникальных id", ids.len()))
        } else {
            Err(format!("дубликатов: {duplicates}"))
        }
    }));

    results.push(check(
        "metadata",
        "Метаданные заполнены",
        || {
            let mut missing = 0usize;
            for chunk in store
                .fixed
                .chunks
                .iter()
                .chain(store.structural.chunks.iter())
            {
                if chunk.chunk_id.trim().is_empty()
                    || chunk.source.trim().is_empty()
                    || chunk.title.trim().is_empty()
                    || chunk.section.trim().is_empty()
                    || chunk.start >= chunk.end
                {
                    missing += 1;
                }
            }
            if missing == 0 {
                Ok("source, title, section, chunk_id, start < end".to_string())
            } else {
                Err(format!("чанков с неполными метаданными: {missing}"))
            }
        },
    ));

    results.push(check(
        "embeddings",
        "Эмбеддинги корректны",
        || {
            let mut checked = 0usize;
            let mut bad_dimension = 0usize;
            let mut bad_norm = 0usize;
            for chunk in store
                .fixed
                .chunks
                .iter()
                .chain(store.structural.chunks.iter())
            {
                checked += 1;
                if chunk.embedding.len() != DIMENSION {
                    bad_dimension += 1;
                } else if (norm(&chunk.embedding) - 1.0).abs() > 1e-3 {
                    bad_norm += 1;
                }
            }
            if bad_dimension == 0 && bad_norm == 0 {
                Ok(format!("{checked} векторов, dimension={DIMENSION}, L2≈1.0"))
            } else {
                Err(format!(
                    "неверная размерность: {bad_dimension}, ненормализованных: {bad_norm}"
                ))
            }
        },
    ));

    results.push(check(
        "fixed-size",
        "Fixed не превышает окно",
        || {
            let max = store
                .fixed
                .chunks
                .iter()
                .map(|chunk| chunk.chars)
                .max()
                .unwrap_or(0);
            if max <= store.manifest.config.fixed_size {
                Ok(format!(
                    "максимум {max} ≤ {} символов",
                    store.manifest.config.fixed_size
                ))
            } else {
                Err(format!(
                    "максимум {max} > {}",
                    store.manifest.config.fixed_size
                ))
            }
        },
    ));

    results.push(check("structural-size", "Structural укладывается в лимит", || {
        let oversize = store.structural.stats.oversize;
        let max = store
            .structural
            .chunks
            .iter()
            .map(|chunk| chunk.chars)
            .max()
            .unwrap_or(0);
        let limit = store.manifest.config.structural_max;
        if oversize == 0 {
            Ok(format!("максимум {max} ≤ {limit} символов"))
        } else if max <= limit * 2 {
            Ok(format!(
                "{oversize} крупных блоков (таблицы/код) до {max} символов; лимит {limit}, блоки сохранены целиком"
            ))
        } else {
            Err(format!("{oversize} чанков больше {limit}, максимум {max}"))
        }
    }));

    results.push(check(
        "sentence-context",
        "Structural меньше рвёт предложения",
        || {
            let fixed = store.fixed.stats.sentence_splits;
            let structural = store.structural.stats.sentence_splits;
            if structural < fixed {
                Ok(format!("{fixed} → {structural}"))
            } else {
                Err(format!(
                    "structural={structural}, fixed={fixed}: структурная стратегия не лучше"
                ))
            }
        },
    ));

    results.push(check(
        "heading-context",
        "Structural сохраняет контекст",
        || {
            let fixed = store.fixed.stats.contextless;
            let structural = store.structural.stats.contextless;
            if structural < fixed {
                Ok(format!("без контекста: {fixed} → {structural}"))
            } else {
                Err(format!(
                    "structural={structural}, fixed={fixed}: нет выигрыша по контексту"
                ))
            }
        },
    ));

    results.push(check(
        "no-empty",
        "Нет пустых чанков",
        || {
            let empty = store
                .fixed
                .chunks
                .iter()
                .chain(store.structural.chunks.iter())
                .filter(|chunk| {
                    chunk.text.trim().is_empty() || chunk.embedded_text.trim().is_empty()
                })
                .count();
            if empty == 0 {
                Ok("все чанки содержат текст".to_string())
            } else {
                Err(format!("пустых: {empty}"))
            }
        },
    ));

    results.push(check(
        "index-files",
        "Индексы сохранены и читаются",
        || {
            let mut parts = Vec::new();
            for name in ["fixed.json", "structural.json"] {
                let path = store.index_dir.join(name);
                let text = fs::read_to_string(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                let value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                let chunks = value
                    .get("chunks")
                    .and_then(|chunks| chunks.as_array())
                    .map(|chunks| chunks.len())
                    .unwrap_or(0);
                if chunks == 0 {
                    return Err(format!("{} не содержит чанков", path.display()));
                }
                parts.push(format!("{name}: {chunks} чанков, {} КБ", text.len() / 1024));
            }
            Ok(parts.join("; "))
        },
    ));

    results.push(check(
        "manifest",
        "Манифест соответствует корпусу",
        || {
            if store.manifest.corpus_fingerprint != store.corpus.fingerprint {
                return Err("fingerprint не совпадает".to_string());
            }
            if store.manifest.counts.chunks_fixed != store.fixed.chunks.len()
                || store.manifest.counts.chunks_structural != store.structural.chunks.len()
            {
                return Err("количество чанков в манифесте не совпадает".to_string());
            }
            Ok(format!(
                "fingerprint={}, документов={}",
                store.manifest.corpus_fingerprint, store.manifest.counts.documents
            ))
        },
    ));

    results.push(check(
        "search",
        "Поиск возвращает результаты",
        || {
            let query = "маршрутизация MCP инструментов между серверами";
            let hits = store
                .search("structural", query, 5)
                .map_err(|error| error.to_string())?;
            if hits.is_empty() {
                return Err("top-k пуст".to_string());
            }
            let top = &hits[0];
            if top.score <= 0.0 {
                return Err("все оценки нулевые".to_string());
            }
            Ok(format!(
                "top-1: {:.3} · {} · {}",
                top.score, top.chunk.chunk_id, top.chunk.title
            ))
        },
    ));

    results.push(check(
        "report",
        "Отчёт содержит обе стратегии",
        || {
            if store.report.strategies.len() != 2 || store.report.comparison.len() < 10 {
                return Err("отчёт неполный".to_string());
            }
            Ok(format!(
                "{} стратегии, {} метрик, победитель: {}",
                store.report.strategies.len(),
                store.report.comparison.len(),
                store.report.summary.winner_label
            ))
        },
    ));

    results.push(check(
        "deepseek",
        "DeepSeek API настроен для RAG",
        || {
            // Эта проверка не влияет на индекс: без ключа поиск и сравнение
            // остаются полностью рабочими.
            let config = crate::llm::LlmConfig::from_env();
            if config.configured() {
                Ok(format!("ключ найден; RAG-модель {} доступна", config.model))
            } else {
                Err(
                    "DEEPSEEK_API_KEY не задан; RAG вернёт понятную ошибку, поиск работает"
                        .to_string(),
                )
            }
        },
    ));

    // Проверка ключа — предупреждение, а не провал лабораторной.
    if let Some(last) = results.last_mut()
        && last.id == "deepseek"
        && last.status == "fail"
    {
        last.status = "warn".to_string();
    }

    let passed = results
        .iter()
        .filter(|result| result.status == "pass")
        .count();
    let warned = results
        .iter()
        .filter(|result| result.status == "warn")
        .count();
    let failed = results
        .iter()
        .filter(|result| result.status == "fail")
        .count();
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
