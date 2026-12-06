//! Интеграционный тест полного пайплайна на реальном корпусе из `documents/`.

use std::path::Path;
use std::time::Instant;

use lab21_index::checks::run_all;
use lab21_index::chunking::ChunkingConfig;
use lab21_index::corpus::Corpus;
use lab21_index::embedding::DIMENSION;
use lab21_index::index::IndexStore;

fn temp_index_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "lab21-{name}-{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    ))
}

#[test]
fn full_pipeline_builds_two_indexes_and_finds_context() {
    let started = Instant::now();
    let corpus = Corpus::load(Path::new("documents")).expect("корпус должен загрузиться");
    let stats = corpus.stats();
    assert!(
        stats.pages >= 20.0,
        "нужно минимум 20–30 страниц, получено {:.1}",
        stats.pages
    );
    assert!(stats.documents >= 6, "ожидались разные документы");
    assert!(
        stats.formats.contains_key("pdf"),
        "PDF должен попасть в корпус"
    );
    assert!(
        stats.formats.contains_key("rust"),
        "исходный код должен попасть в корпус"
    );

    let dir = temp_index_dir("pipeline");
    let store = IndexStore::build(
        corpus,
        ChunkingConfig::default(),
        &dir,
        started.elapsed().as_millis(),
    )
    .expect("индекс должен собраться");

    assert!(store.fixed.chunks.len() > 30);
    assert!(store.structural.chunks.len() > 30);
    assert_eq!(
        store.fixed.chunks.len(),
        store.report.strategies[0].stats.chunk_count
    );
    assert_eq!(
        store.structural.chunks.len(),
        store.report.strategies[1].stats.chunk_count
    );

    // Структурная стратегия должна выигрывать по целостности и контексту.
    assert!(
        store.structural.stats.sentence_splits < store.fixed.stats.sentence_splits,
        "структурная нарезка должна реже рвать предложения"
    );
    assert!(
        store.structural.stats.contextless < store.fixed.stats.contextless,
        "структурная нарезка должна сохранять больше контекста"
    );
    assert!(
        store.structural.stats.table_splits < store.fixed.stats.table_splits,
        "таблицы должны реже рваться"
    );

    // Метаданные и эмбеддинги.
    for chunk in store
        .fixed
        .chunks
        .iter()
        .chain(store.structural.chunks.iter())
    {
        assert!(!chunk.chunk_id.is_empty());
        assert!(!chunk.source.is_empty());
        assert!(!chunk.title.is_empty());
        assert!(!chunk.section.is_empty());
        assert!(chunk.start < chunk.end);
        assert_eq!(chunk.embedding.len(), DIMENSION);
        assert!(!chunk.text.trim().is_empty());
    }

    // Оба JSON-индекса сохранены и читаются.
    assert!(dir.join("fixed.json").exists());
    assert!(dir.join("structural.json").exists());
    assert!(dir.join("report.json").exists());
    assert!(dir.join("manifest.json").exists());

    let hits = store
        .search(
            "structural",
            "маршрутизация MCP инструментов между серверами",
            5,
        )
        .expect("поиск должен работать");
    assert!(!hits.is_empty());
    assert!(
        hits[0].score > 0.01,
        "top-1 должен иметь ненулевое сходство"
    );
    assert!(!hits[0].chunk.source.is_empty());

    let checks = run_all(&store);
    assert_eq!(
        checks.failed,
        0,
        "проверки не должны падать: {:?}",
        checks
            .results
            .iter()
            .filter(|result| result.status == "fail")
            .collect::<Vec<_>>()
    );

    let loaded = IndexStore::load(
        Corpus::load(Path::new("documents")).expect("корпус"),
        ChunkingConfig::default(),
        &dir,
    )
    .expect("индекс должен загрузиться с диска");
    assert_eq!(
        loaded.structural.chunks.len(),
        store.structural.chunks.len()
    );
    assert_eq!(loaded.fixed.chunks.len(), store.fixed.chunks.len());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn structural_code_chunks_keep_metadata_context() {
    let corpus = Corpus::load(Path::new("documents")).expect("корпус");
    let dir = temp_index_dir("code-context");
    let store = IndexStore::build(corpus, ChunkingConfig::default(), &dir, 0).expect("индекс");
    let code_chunks: Vec<_> = store
        .structural
        .chunks
        .iter()
        .filter(|chunk| chunk.language == "rust")
        .collect();
    assert!(!code_chunks.is_empty());
    assert!(
        code_chunks
            .iter()
            .all(|chunk| !chunk.context_prefix.is_empty()),
        "у структурного кода должен быть контекстный префикс"
    );
    assert!(
        code_chunks
            .iter()
            .filter(|chunk| !chunk.code_has_signature)
            .count()
            < code_chunks.len(),
        "большинство чанков кода должны содержать сигнатуру"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
