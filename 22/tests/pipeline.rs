use std::path::PathBuf;

use lab22_rag::bench;
use lab22_rag::chunking::ChunkingConfig;
use lab22_rag::corpus::Corpus;
use lab22_rag::index::IndexStore;

fn corpus() -> Corpus {
    Corpus::load(std::path::Path::new("documents")).expect("корпус 22/documents должен загружаться")
}

#[test]
fn control_questions_point_to_existing_documents_and_terms() {
    let corpus = corpus();
    for question in bench::questions() {
        let document = corpus
            .documents
            .iter()
            .find(|document| document.source.ends_with(&question.expected_source))
            .unwrap_or_else(|| panic!("{}: нет {}", question.id, question.expected_source));
        let text = bench::normalize(&document.text);
        for term in &question.gold_terms {
            assert!(
                text.contains(&bench::normalize(term)),
                "{}: термин «{term}» не найден в {}",
                question.id,
                question.expected_source
            );
        }
        for term in &question.expected_terms {
            assert!(
                text.contains(&bench::normalize(term)),
                "{}: ожидаемый ответ «{term}» не подтверждается документом",
                question.id
            );
        }
    }
}

#[test]
fn structural_retrieval_finds_most_control_chunks() {
    let dir = std::env::temp_dir().join(format!(
        "lab22-rag-test-{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    ));
    let store = IndexStore::build(corpus(), ChunkingConfig::default(), &dir, 0).unwrap();
    let mut hits = 0usize;
    for question in bench::questions() {
        let results = store
            .search("structural", &question.question, bench::DEFAULT_TOP_K)
            .unwrap();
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
            eprintln!("промах поиска: {} — {}", question.id, question.question);
        }
    }
    assert!(
        hits >= 6,
        "structural top-5 должен находить хотя бы 6/10 (базовая линия Дня 22), найдено {hits}/10"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = PathBuf::new();
}

#[test]
fn answer_terms_are_checked_without_llm() {
    let terms = vec!["results_save".to_string(), "results_read".to_string()];
    assert!(bench::missing_terms("Есть results_save и results_read.", &terms).is_empty());
    assert_eq!(
        bench::missing_terms("Есть только results_save.", &terms),
        vec!["results_read".to_string()]
    );
}
