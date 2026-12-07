//! Мини-чат с RAG: история, восстановление неполного вопроса и память задачи.

use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::answers::{self, StructuredAnswer};
use crate::index::IndexStore;
use crate::llm::{self, LlmConfig};
use crate::retrieval::RetrievalConfig;

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskMemory {
    pub goal: String,
    pub constraints: Vec<String>,
    pub clarified: Vec<String>,
    pub entities: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    pub restored_question: Option<String>,
    pub answer: Option<StructuredAnswer>,
    pub at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub created_at: String,
    pub messages: Vec<ChatMessage>,
    pub memory: TaskMemory,
}

impl ChatSession {
    pub fn new() -> Self {
        let id = format!(
            "s{}-{}",
            Local::now().timestamp_millis(),
            SESSION_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            id,
            created_at: Local::now().to_rfc3339(),
            messages: Vec::new(),
            memory: TaskMemory::default(),
        }
    }
}

impl Default for ChatSession {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolveResult {
    pub standalone_question: String,
    pub memory: TaskMemory,
    pub changed: bool,
    pub topic_shift: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatTurnResult {
    pub session_id: String,
    pub turn_index: usize,
    pub original_question: String,
    pub restored_question: String,
    pub resolve_error: Option<String>,
    pub topic_shift: bool,
    pub answer: StructuredAnswer,
    pub memory: TaskMemory,
}

#[derive(Deserialize)]
struct RawResolve {
    #[serde(default)]
    standalone_question: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    constraints: Vec<String>,
    #[serde(default)]
    clarified: Vec<String>,
    #[serde(default)]
    entities: Vec<String>,
    #[serde(default)]
    topic_shift: bool,
}

pub fn resolve_question(
    history: &[ChatMessage],
    memory: &TaskMemory,
    question: &str,
    config: &LlmConfig,
) -> ResolveResult {
    let history_text = history
        .iter()
        .rev()
        .take(8)
        .rev()
        .map(|message| {
            format!(
                "{}: {}",
                if message.role == "user" {
                    "Пользователь"
                } else {
                    "Ассистент"
                },
                message.content.chars().take(900).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let system = "Ты ведёшь память технического диалога с RAG-ассистентом. \
        Верни СТРОГО JSON: {\"standalone_question\":\"...\",\"goal\":\"...\", \
        \"constraints\":[\"...\"],\"clarified\":[\"...\"],\"entities\":[\"...\"],\"topic_shift\":false}. \
        Правила: 1) восстанови неполный вопрос из истории — местоимения «он», «это», «там», \
        «а как это настроить» должны превратиться в полный самостоятельный вопрос; 2) не выдумывай \
        новую тему; 3) goal — цель диалога, обновляй её накопительно; 4) constraints — явные ограничения \
        пользователя; clarified — что уже уточнено; entities — точные имена, функции, идентификаторы; \
        5) topic_shift=true только если пользователь явно сменил тему. Верни только JSON, без markdown.";
    let user = format!(
        "Память задачи:\n{}\n\nПоследние реплики:\n{}\n\nНовая реплика пользователя:\n{}",
        serde_json::to_string_pretty(memory).unwrap_or_default(),
        if history_text.is_empty() {
            "— (диалог только начинается)"
        } else {
            &history_text
        },
        question.trim()
    );
    match llm::complete(config, system, &user, 0.0, 700, true) {
        Ok(completion) => match parse_resolve(&completion.content) {
            Ok(raw) => {
                let mut memory = memory.clone();
                merge_memory(&mut memory, &raw);
                let standalone = if raw.standalone_question.trim().is_empty() {
                    fallback_restore(history, question)
                } else {
                    raw.standalone_question.trim().to_string()
                };
                let changed = normalize(&standalone) != normalize(question);
                ResolveResult {
                    standalone_question: standalone,
                    memory,
                    changed,
                    topic_shift: raw.topic_shift,
                    error: None,
                }
            }
            Err(error) => fallback_result(history, memory, question, Some(error)),
        },
        Err(error) => fallback_result(history, memory, question, Some(error.to_string())),
    }
}

fn parse_resolve(content: &str) -> Result<RawResolve, String> {
    let trimmed = content.trim();
    let candidate = if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            &trimmed[start..=end]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    serde_json::from_str(candidate).map_err(|error| format!("JSON resolve: {error}"))
}

fn merge_memory(memory: &mut TaskMemory, raw: &RawResolve) {
    if !raw.goal.trim().is_empty() {
        memory.goal = raw.goal.trim().to_string();
    }
    merge_unique(&mut memory.constraints, raw.constraints.clone());
    merge_unique(&mut memory.clarified, raw.clarified.clone());
    merge_unique(&mut memory.entities, raw.entities.clone());
}

fn merge_unique(target: &mut Vec<String>, values: Vec<String>) {
    for value in values {
        let value = value.trim().to_string();
        if !value.is_empty()
            && !target
                .iter()
                .any(|existing| normalize(existing) == normalize(&value))
            && target.len() < 12
        {
            target.push(value);
        }
    }
}

fn fallback_restore(history: &[ChatMessage], question: &str) -> String {
    let last_user = history
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .map(|message| message.content.as_str());
    let lower = question.to_lowercase();
    let incomplete = question.split_whitespace().count() <= 7
        || [
            "он",
            "она",
            "оно",
            "это",
            "этот",
            "эта",
            "эти",
            "его",
            "её",
            "там",
            "туда",
            "оттуда",
        ]
        .iter()
        .any(|marker| lower.contains(marker));
    match (incomplete, last_user) {
        (true, Some(previous)) => format!("{} {}", previous, question),
        _ => question.trim().to_string(),
    }
}

fn fallback_result(
    history: &[ChatMessage],
    memory: &TaskMemory,
    question: &str,
    error: Option<String>,
) -> ResolveResult {
    let mut memory = memory.clone();
    if memory.goal.trim().is_empty() {
        memory.goal = question.trim().chars().take(240).collect();
    }
    let standalone = fallback_restore(history, question);
    ResolveResult {
        changed: normalize(&standalone) != normalize(question),
        standalone_question: standalone,
        memory,
        topic_shift: false,
        error,
    }
}

pub fn build_context(session: &ChatSession) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Цель диалога: {}\n",
        if session.memory.goal.is_empty() {
            "—"
        } else {
            &session.memory.goal
        }
    ));
    if !session.memory.constraints.is_empty() {
        out.push_str(&format!(
            "Ограничения: {}\n",
            session.memory.constraints.join("; ")
        ));
    }
    if !session.memory.clarified.is_empty() {
        out.push_str(&format!(
            "Уже уточнено: {}\n",
            session.memory.clarified.join("; ")
        ));
    }
    if !session.memory.entities.is_empty() {
        out.push_str(&format!(
            "Сущности: {}\n",
            session.memory.entities.join(", ")
        ));
    }
    out.push_str("Последние реплики:\n");
    for message in session.messages.iter().rev().take(6).rev() {
        out.push_str(&format!(
            "{}: {}\n",
            if message.role == "user" {
                "Пользователь"
            } else {
                "Ассистент"
            },
            message.content.chars().take(800).collect::<String>()
        ));
    }
    out
}

pub fn run_turn(
    store: &IndexStore,
    session: &mut ChatSession,
    question: &str,
    strategy: &str,
    config: &RetrievalConfig,
    llm_config: &LlmConfig,
) -> Result<ChatTurnResult, String> {
    let question = question.trim();
    if question.is_empty() {
        return Err("пустое сообщение".to_string());
    }
    let resolved = resolve_question(&session.messages, &session.memory, question, llm_config);
    let context = build_context(session);
    let answer = answers::answer_question_with_context(
        store,
        strategy,
        &resolved.standalone_question,
        "hybrid",
        config,
        llm_config,
        &context,
    )?;

    session.memory = resolved.memory.clone();
    let at = Local::now().to_rfc3339();
    session.messages.push(ChatMessage {
        role: "user".to_string(),
        content: question.to_string(),
        restored_question: Some(resolved.standalone_question.clone()),
        answer: None,
        at: at.clone(),
    });
    session.messages.push(ChatMessage {
        role: "assistant".to_string(),
        content: answer.answer.clone(),
        restored_question: None,
        answer: Some(answer.clone()),
        at,
    });
    let turn_index = session.messages.len().saturating_sub(1);
    Ok(ChatTurnResult {
        session_id: session.id.clone(),
        turn_index,
        original_question: question.to_string(),
        restored_question: resolved.standalone_question,
        resolve_error: resolved.error,
        topic_shift: resolved.topic_shift,
        answer,
        memory: session.memory.clone(),
    })
}

pub fn session_view(session: &ChatSession) -> Value {
    json!({
        "session_id": session.id,
        "created_at": session.created_at,
        "memory": session.memory,
        "messages": session.messages,
        "turns": session.messages.iter().filter(|message| message.role == "assistant").count(),
    })
}

fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_restores_incomplete_question() {
        let history = vec![ChatMessage {
            role: "user".to_string(),
            content: "Расскажи про планировщик фоновых задач.".to_string(),
            restored_question: None,
            answer: None,
            at: "now".to_string(),
        }];
        let restored = fallback_restore(&history, "А как это настроить?");
        assert!(restored.contains("планировщик"));
        assert!(restored.contains("настроить"));
    }

    #[test]
    fn fallback_keeps_complete_question() {
        assert_eq!(
            fallback_restore(&[], "Какая версия rmcp используется?"),
            "Какая версия rmcp используется?"
        );
    }

    #[test]
    fn memory_deduplicates_entries() {
        let mut memory = TaskMemory::default();
        merge_memory(
            &mut memory,
            &RawResolve {
                standalone_question: String::new(),
                goal: "Разобраться с планировщиком".to_string(),
                constraints: vec!["Только Rust".to_string(), "только rust".to_string()],
                clarified: vec!["Интервал".to_string()],
                entities: vec!["results_save".to_string()],
                topic_shift: false,
            },
        );
        assert_eq!(memory.constraints.len(), 1);
        assert_eq!(memory.goal, "Разобраться с планировщиком");
    }
}
