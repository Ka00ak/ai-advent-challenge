use lab23_rag::bench;
use lab23_rag::chunking::ChunkingConfig;
use lab23_rag::corpus::Corpus;
use lab23_rag::index::IndexStore;
use lab23_rag::retrieval::{self, RetrievalConfig};

fn corpus() -> Corpus {
    Corpus::load(std::path::Path::new("documents")).expect("корпус 23/documents должен загружаться")
}

#[test]
fn control_questions_are_grounded_in_documents() {
    let corpus = corpus();
    let mut exact = 0;
    for question in bench::questions() {
        if question.exact {
            exact += 1;
        }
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
    assert!(exact >= 4, "в наборе должно быть минимум 4 exact-вопроса");
}

#[test]
fn hybrid_beats_vector_on_exact_identifiers() {
    let dir = std::env::temp_dir().join(format!(
        "lab23-rag-test-{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    ));
    let store = IndexStore::build(corpus(), ChunkingConfig::default(), &dir, 0).unwrap();
    let config = RetrievalConfig::default();
    let questions = bench::questions();
    let exact: Vec<_> = questions.iter().filter(|question| question.exact).collect();
    let mut vector_hits = 0;
    let mut hybrid_hits = 0;
    for question in &exact {
        for (variant, counter) in [("vector", &mut vector_hits), ("hybrid", &mut hybrid_hits)] {
            let result =
                retrieval::retrieve(&store, "structural", &question.question, variant, &config)
                    .unwrap();
            let hit = result.results.iter().any(|item| {
                item.chunk.source.ends_with(&question.expected_source)
                    && question.gold_terms.iter().any(|term| {
                        bench::normalize(&item.chunk.text).contains(&bench::normalize(term))
                    })
            });
            if hit {
                *counter += 1;
            }
        }
    }
    assert!(
        hybrid_hits >= vector_hits,
        "hybrid ({hybrid_hits}) должен не уступать vector ({vector_hits}) на exact-вопросах"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bm25_ranks_exact_identifier_first() {
    let dir = std::env::temp_dir().join(format!(
        "lab23-rag-bm25-{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    ));
    let store = IndexStore::build(corpus(), ChunkingConfig::default(), &dir, 0).unwrap();
    let hits = retrieval::bm25(
        &store.structural.chunks,
        &lab23_rag::embedding::tokenize("beta__fixture_echo"),
        5,
    );
    assert!(!hits.is_empty());
    assert!(
        store.structural.chunks[hits[0].0]
            .text
            .contains("beta__fixture_echo"),
        "BM25 должен первым вернуть чанк с точным идентификатором"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
