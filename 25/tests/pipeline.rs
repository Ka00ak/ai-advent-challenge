use lab25_rag::chat::{self, ChatSession};
use lab25_rag::chunking::ChunkingConfig;
use lab25_rag::corpus::Corpus;
use lab25_rag::index::IndexStore;
use lab25_rag::llm::LlmConfig;
use lab25_rag::retrieval::RetrievalConfig;
use lab25_rag::scenarios;

fn corpus() -> Corpus {
    Corpus::load(std::path::Path::new("documents")).expect("корпус 25/documents должен загружаться")
}

#[test]
fn scenarios_have_ten_messages_and_five_incomplete() {
    let list = scenarios::scenarios();
    assert_eq!(list.len(), 2);
    for scenario in list {
        assert!((10..=15).contains(&scenario.messages.len()));
        assert_eq!(
            scenario
                .messages
                .iter()
                .filter(|message| message.expect.is_some())
                .count(),
            5
        );
        assert!(!scenario.goal_keywords.is_empty());
    }
}

#[test]
fn resolve_restores_incomplete_question_from_history() {
    let mut session = ChatSession::new();
    session.messages.push(lab25_rag::chat::ChatMessage {
        role: "user".to_string(),
        content: "Расскажи, как устроен планировщик фоновых задач.".to_string(),
        restored_question: None,
        answer: None,
        at: "now".to_string(),
    });
    let llm = LlmConfig {
        api_key: None,
        base_url: "https://api.deepseek.com".to_string(),
        model: "deepseek-chat".to_string(),
    };
    let resolved = chat::resolve_question(
        &session.messages,
        &session.memory,
        "А с каким интервалом он запускает задачи?",
        &llm,
    );
    assert!(resolved.standalone_question.contains("планировщик"));
    assert!(
        resolved.error.is_some(),
        "без ключа должен сработать fallback"
    );
}

#[test]
fn high_threshold_refuses_without_llm() {
    let dir = std::env::temp_dir().join(format!(
        "lab25-rag-threshold-{}-{}",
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
    let answer = lab25_rag::answers::answer_question(
        &store,
        "fixed",
        "Какие инструменты у MCP-сервера results?",
        "vector",
        &config,
        &llm,
    )
    .unwrap();
    assert!(answer.refused);
    assert!(answer.sources.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
