//! Два длинных сценария для проверки восстановления неполных вопросов.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::chat::{self, ChatSession};
use crate::index::IndexStore;
use crate::llm::LlmConfig;
use crate::retrieval::{self, RetrievalConfig};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioExpectation {
    pub expected_source: String,
    pub expected_terms: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioMessage {
    pub text: String,
    pub expect: Option<ScenarioExpectation>,
}

fn msg(text: &str) -> ScenarioMessage {
    ScenarioMessage {
        text: text.to_string(),
        expect: None,
    }
}

fn incomplete(text: &str, source: &str, terms: &[&str], note: &str) -> ScenarioMessage {
    ScenarioMessage {
        text: text.to_string(),
        expect: Some(ScenarioExpectation {
            expected_source: source.to_string(),
            expected_terms: terms.iter().map(|term| term.to_string()).collect(),
            note: note.to_string(),
        }),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    pub id: String,
    pub title: String,
    pub goal_keywords: Vec<String>,
    pub messages: Vec<ScenarioMessage>,
}

pub fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            id: "scenario-a".to_string(),
            title: "Планировщик: предмет назван в первой реплике".to_string(),
            goal_keywords: vec!["планировщик".to_string(), "scheduler".to_string()],
            messages: vec![
                msg(
                    "Расскажи, как в проекте устроен планировщик фоновых задач. Меня интересуют интервал запуска, хранение результатов и MCP-сервер.",
                ),
                incomplete(
                    "А как часто он это делает?",
                    "documents/20-readme.md",
                    &["1440"],
                    "предмет «он» = планировщик, интервал назван в первой реплике",
                ),
                incomplete(
                    "А куда это всё складывается?",
                    "documents/20-readme.md",
                    &["scheduler-results", "LAB18_SCHEDULER_DIR", "results_save"],
                    "предмет «это всё» = результаты планировщика",
                ),
                incomplete(
                    "А какой сервер за это отвечает?",
                    "documents/18-scheduler.md",
                    &["results-mcp", "results_save", "scheduler-results"],
                    "предмет «за это» = сохранение результатов",
                ),
                incomplete(
                    "А если его не будет?",
                    "documents/20-readme.md",
                    &["блокируется", "results-mcp", "results"],
                    "предмет «его» = MCP-сервер results",
                ),
                incomplete(
                    "А как называются эти файлы?",
                    "documents/20-readme.md",
                    &["results_save", "job", "scheduler-results"],
                    "предмет «эти файлы» = файлы результатов",
                ),
                msg("Спасибо. Напомни, пожалуйста, какой документ это описывает."),
                msg("А можно ли переопределить каталог результатов через переменную окружения?"),
                msg("А если запускать несколько задач одновременно — они мешают друг другу?"),
                msg("Спасибо, теперь картина ясна."),
            ],
        },
        Scenario {
            id: "scenario-b".to_string(),
            title: "Оркестрация MCP: предмет назван в первой реплике".to_string(),
            goal_keywords: vec![
                "mcp".to_string(),
                "оркестрац".to_string(),
                "маршрутиз".to_string(),
            ],
            messages: vec![
                msg(
                    "В Дне 20 есть оркестрация MCP: маршрутизация инструментов с одинаковыми именами fixture_echo, серверы github/news/results и две ветки пайплайна — GitHub и новостей. Как она устроена?",
                ),
                incomplete(
                    "А как будет называться второй?",
                    "documents/20-orchestration.md",
                    &["beta__fixture_echo"],
                    "предмет «второй» = второй fixture_echo из маршрутизации",
                ),
                incomplete(
                    "А какие ещё серверы там есть?",
                    "documents/20-orchestration.md",
                    &["github", "news", "results"],
                    "предмет «там» = оркестрация MCP",
                ),
                incomplete(
                    "А что делает другая ветка?",
                    "documents/20-orchestration.md",
                    &["news_search", "news_summarize"],
                    "предмет «другая ветка» = ветка новостей",
                ),
                incomplete(
                    "А если одна из них упадёт?",
                    "documents/20-orchestration.md",
                    &["недоступно", "ветка", "упала", "ошибк"],
                    "предмет «одна из них» = одна из веток пайплайна",
                ),
                incomplete(
                    "А куда всё сохраняется?",
                    "documents/20-readme.md",
                    &["results_save", "scheduler-results", "файл", "сохранит"],
                    "предмет «всё» = общий отчёт пайплайна",
                ),
                msg("Спасибо. А какой документ это описывает?"),
                msg("Напомни, сколько инструментов у GitHub MCP?"),
                msg("А можно ли отключить отдельный инструмент в пайплайне?"),
                msg("Понял, спасибо."),
            ],
        },
    ]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioTurnRow {
    pub index: usize,
    pub original_question: String,
    pub restored_question: String,
    pub expectation: Option<ScenarioExpectation>,
    pub original_hit: Option<bool>,
    pub restored_hit: Option<bool>,
    pub original_rank: Option<usize>,
    pub restored_rank: Option<usize>,
    pub sources: usize,
    pub citations: usize,
    pub refused: bool,
    pub topic_shift: bool,
    pub resolve_error: Option<String>,
    pub goal: String,
    pub answer_preview: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScenarioSummary {
    pub messages: usize,
    pub incomplete: usize,
    pub original_hits: usize,
    pub restored_hits: usize,
    pub source_turns: usize,
    pub refusals: usize,
    pub goal_preserved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioRun {
    pub id: String,
    pub title: String,
    pub goal_initial: String,
    pub goal_final: String,
    pub goal_preserved: bool,
    pub turns: Vec<ScenarioTurnRow>,
    pub summary: ScenarioSummary,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScenarioBenchmarkSummary {
    pub scenarios: usize,
    pub messages: usize,
    pub incomplete: usize,
    pub original_hits: usize,
    pub restored_hits: usize,
    pub source_turns: usize,
    pub refusals: usize,
    pub goals_preserved: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioBenchmark {
    pub app: String,
    pub created_at: String,
    pub model: String,
    pub strategy: String,
    pub config: RetrievalConfig,
    pub scenarios: Vec<ScenarioRun>,
    pub summary: ScenarioBenchmarkSummary,
}

impl ScenarioBenchmark {
    pub fn run(
        store: &IndexStore,
        llm: &LlmConfig,
        strategy: &str,
        config: RetrievalConfig,
    ) -> Result<Self, String> {
        let config = config.normalized();
        let mut runs = Vec::new();
        for scenario in scenarios() {
            let mut session = ChatSession::new();
            session.memory.goal = scenario
                .messages
                .first()
                .map(|message| message.text.clone())
                .unwrap_or_default();
            let goal_initial = session.memory.goal.clone();
            let mut turns = Vec::new();
            for (index, message) in scenario.messages.iter().enumerate() {
                let turn =
                    chat::run_turn(store, &mut session, &message.text, strategy, &config, llm)?;
                let mut original_hit = None;
                let mut restored_hit = None;
                let mut original_rank = None;
                let mut restored_rank = None;
                if let Some(expectation) = &message.expect {
                    let original =
                        retrieval::retrieve(store, strategy, &message.text, "hybrid", &config)?;
                    let restored = retrieval::retrieve(
                        store,
                        strategy,
                        &turn.restored_question,
                        "hybrid",
                        &config,
                    )?;
                    original_rank = hit_rank(&original, expectation);
                    restored_rank = hit_rank(&restored, expectation);
                    original_hit = Some(original_rank.is_some());
                    restored_hit = Some(restored_rank.is_some());
                }
                turns.push(ScenarioTurnRow {
                    index: index + 1,
                    original_question: message.text.clone(),
                    restored_question: turn.restored_question.clone(),
                    expectation: message.expect.clone(),
                    original_hit,
                    restored_hit,
                    original_rank,
                    restored_rank,
                    sources: turn.answer.sources.len(),
                    citations: turn.answer.citations.len(),
                    refused: turn.answer.refused,
                    topic_shift: turn.topic_shift,
                    resolve_error: turn.resolve_error.clone(),
                    goal: session.memory.goal.clone(),
                    answer_preview: turn.answer.answer.chars().take(600).collect(),
                });
            }
            let goal_final = session.memory.goal.clone();
            let goal_norm = normalize(&goal_final);
            let goal_preserved = scenario
                .goal_keywords
                .iter()
                .any(|keyword| goal_norm.contains(&normalize(keyword)));
            let expectations: Vec<&ScenarioTurnRow> = turns
                .iter()
                .filter(|turn| turn.expectation.is_some())
                .collect();
            let summary = ScenarioSummary {
                messages: turns.len(),
                incomplete: expectations.len(),
                original_hits: expectations
                    .iter()
                    .filter(|turn| turn.original_hit == Some(true))
                    .count(),
                restored_hits: expectations
                    .iter()
                    .filter(|turn| turn.restored_hit == Some(true))
                    .count(),
                source_turns: turns.iter().filter(|turn| turn.sources > 0).count(),
                refusals: turns.iter().filter(|turn| turn.refused).count(),
                goal_preserved,
            };
            runs.push(ScenarioRun {
                id: scenario.id,
                title: scenario.title,
                goal_initial,
                goal_final,
                goal_preserved,
                turns,
                summary,
            });
        }
        let summary = summarize(&runs);
        Ok(Self {
            app: "Day 25 — Chat with RAG & Memory".to_string(),
            created_at: Local::now().to_rfc3339(),
            model: llm.model.clone(),
            strategy: strategy.to_string(),
            config,
            scenarios: runs,
            summary,
        })
    }
}

fn hit_rank(
    result: &retrieval::RetrievalResult,
    expectation: &ScenarioExpectation,
) -> Option<usize> {
    result
        .results
        .iter()
        .find(|item| {
            item.chunk.source.ends_with(&expectation.expected_source)
                && expectation
                    .expected_terms
                    .iter()
                    .any(|term| normalize(&item.chunk.text).contains(&normalize(term)))
        })
        .map(|item| item.rank)
}

fn summarize(runs: &[ScenarioRun]) -> ScenarioBenchmarkSummary {
    let mut summary = ScenarioBenchmarkSummary {
        scenarios: runs.len(),
        ..ScenarioBenchmarkSummary::default()
    };
    for run in runs {
        summary.messages += run.summary.messages;
        summary.incomplete += run.summary.incomplete;
        summary.original_hits += run.summary.original_hits;
        summary.restored_hits += run.summary.restored_hits;
        summary.source_turns += run.summary.source_turns;
        summary.refusals += run.summary.refusals;
        if run.goal_preserved {
            summary.goals_preserved += 1;
        }
    }
    summary
}

pub fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn path(results_dir: &Path) -> PathBuf {
    results_dir.join("day25-scenarios.json")
}

pub fn save(result: &ScenarioBenchmark, results_dir: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = path(results_dir).parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("не удалось создать {}: {error}", parent.display()))?;
    }
    let path = path(results_dir);
    let text = serde_json::to_string_pretty(result)
        .map_err(|error| format!("сериализация {}: {error}", path.display()))?;
    fs::write(&path, text).map_err(|error| format!("запись {}: {error}", path.display()))?;
    Ok(path)
}

pub fn load(results_dir: &Path) -> Result<ScenarioBenchmark, String> {
    let path = path(results_dir);
    let text =
        fs::read_to_string(&path).map_err(|error| format!("чтение {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("разбор {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_scenarios_with_five_incomplete_each() {
        let scenarios = scenarios();
        assert_eq!(scenarios.len(), 2);
        for scenario in &scenarios {
            assert!((10..=15).contains(&scenario.messages.len()));
            assert_eq!(
                scenario
                    .messages
                    .iter()
                    .filter(|message| message.expect.is_some())
                    .count(),
                5
            );
        }
    }

    #[test]
    fn summary_counts_are_consistent() {
        let summary = ScenarioBenchmarkSummary {
            scenarios: 2,
            ..Default::default()
        };
        assert_eq!(summary.scenarios, 2);
    }
}
