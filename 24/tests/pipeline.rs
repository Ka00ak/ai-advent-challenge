use lab24_rag::answers::{self, verify_quote};
use lab24_rag::bench;
use lab24_rag::chunking::ChunkingConfig;
use lab24_rag::corpus::Corpus;
use lab24_rag::index::IndexStore;
use lab24_rag::llm::LlmConfig;
use lab24_rag::retrieval::RetrievalConfig;

fn corpus() -> Corpus {
    Corpus::load(std::path::Path::new("documents")).expect("корпус 24/documents должен загружаться")
}

#[test]
fn answerable_questions_and_traps_are_grounded() {
    let corpus = corpus();
    for question in bench::questions() {
        let document = corpus
            .documents
            .iter()
            .find(|document| document.source.ends_with(&question.expected_source))
            .unwrap_or_else(|| panic!("{}: нет {}", question.id, question.expected_source));
        let text = bench::normalize(&document.text);
        for term in &question.expected_terms {
            assert!(
                text.contains(&bench::normalize(term)),
                "{}: «{term}» не подтверждается документом",
                question.id
            );
        }
    }
    assert_eq!(bench::questions().len(), 10);
    assert_eq!(bench::traps().len(), 5);
}

#[test]
fn quote_verification_and_refusal_detection() {
    let source = "Каталог по умолчанию — `scheduler-results/` внутри проекта. Переопределяется `LAB18_SCHEDULER_DIR`.";
    assert!(verify_quote(
        source,
        "каталог по умолчанию — `scheduler-results/`"
    ));
    assert!(!verify_quote(source, "каталог по умолчанию — `data/`"));
    assert!(answers::looks_like_refusal(
        "Не знаю: в источниках нет ответа."
    ));
    assert!(!answers::looks_like_refusal("Ответ: 1440 минут."));
}

#[test]
fn threshold_forces_refusal_without_llm() {
    let dir = std::env::temp_dir().join(format!(
        "lab24-rag-test-{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    ));
    let store = IndexStore::build(corpus(), ChunkingConfig::default(), &dir, 0).unwrap();
    let config = RetrievalConfig {
        top_k_before: 20,
        top_k_after: 5,
        threshold: 0.999,
    };
    let llm = LlmConfig {
        api_key: None,
        base_url: "https://api.deepseek.com".to_string(),
        model: "deepseek-chat".to_string(),
    };
    let answer = answers::answer_question(
        &store,
        "fixed",
        "Какой максимальный интервал у фоновой задачи?",
        "hybrid",
        &config,
        &llm,
    )
    .unwrap();
    assert!(answer.refused);
    assert!(matches!(
        answer.refusal_reason.as_deref(),
        Some("below_threshold") | Some("no_context")
    ));
    assert!(answer.sources.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trap_questions_have_no_expected_answer_terms_in_corpus() {
    let corpus = corpus();
    let all: String = corpus
        .documents
        .iter()
        .map(|document| document.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let all = bench::normalize(&all);
    assert!(!all.contains("сколько стоит платный тариф newsapi"));
    assert!(!all.contains("контекстное окно у модели deepseek-chat"));
}
