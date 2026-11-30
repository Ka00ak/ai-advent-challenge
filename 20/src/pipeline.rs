//! Автоматический пайплайн из MCP-инструментов, который выполняет LLM.
//!
//! Каждый шаг — отдельный ход того же `Agent`, что и чат: модель DeepSeek
//! получает схему нужного MCP-инструмента и вызывает его, а результат
//! возвращается модели как `tool`-сообщение. Три шага:
//!
//! 1. `news_search` — новости по экономике за последние сутки;
//! 2. `news_summarize` — саммари каждой найденной новости;
//! 3. `results_save` — все саммари в один Markdown-файл.
//!
//! Переход к следующему шагу возможен только при непустом результате
//! предыдущего. Любая ошибка, пустой ответ или отсутствие ожидаемого
//! tool-вызова останавливают цепочку, а состояние фиксирует номер шага и
//! причину. Логика отделена от TUI и MCP-транспорта: она работает через
//! трейт [`PipelineAgent`], поэтому сценарии сбоев проверяются unit-тестами
//! без сети.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};

use crate::agent::{AgentEvent, TurnResult};
use crate::domain::Role;

pub const SEARCH_TOOL: &str = "news_search";
pub const SUMMARIZE_TOOL: &str = "news_summarize";
pub const SAVE_TOOL: &str = "results_save";

pub const PIPELINE_QUERY: &str = "экономика OR инфляция OR ВВП OR рынок";
pub const PIPELINE_QUERY_EN: &str = "economy OR inflation OR GDP OR market";
pub const PIPELINE_LANGUAGE: &str = "ru";
pub const PIPELINE_PAGE_SIZE: u32 = 10;

/// Один шаг пайплайна. Шаги фиксированы и выполняются по порядку.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Search,
    Summarize,
    Save,
}

impl StepKind {
    pub const ALL: [StepKind; 3] = [StepKind::Search, StepKind::Summarize, StepKind::Save];

    pub fn index(self) -> usize {
        match self {
            StepKind::Search => 0,
            StepKind::Summarize => 1,
            StepKind::Save => 2,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            StepKind::Search => "Поиск новостей по экономике",
            StepKind::Summarize => "Саммари каждой новости",
            StepKind::Save => "Сохранение саммари в один файл",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            StepKind::Search => "news_search · последние 24 часа",
            StepKind::Summarize => "news_summarize · по одной новости",
            StepKind::Save => "results_save · scheduler-results/",
        }
    }

    pub fn tool(self) -> &'static str {
        match self {
            StepKind::Search => SEARCH_TOOL,
            StepKind::Summarize => SUMMARIZE_TOOL,
            StepKind::Save => SAVE_TOOL,
        }
    }
}

/// Номер шага по имени MCP-инструмента. Нужен журналу API, чтобы подписать
/// вызов пайплайна.
pub fn step_for_tool(name: &str) -> Option<usize> {
    StepKind::ALL
        .iter()
        .find(|step| step.tool() == name)
        .map(|step| step.index())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed,
}

impl StepStatus {
    pub fn icon(self) -> &'static str {
        match self {
            StepStatus::Pending => "○",
            StepStatus::Running => "…",
            StepStatus::Done => "✓",
            StepStatus::Failed => "✗",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StepStatus::Pending => "ожидает",
            StepStatus::Running => "выполняется",
            StepStatus::Done => "готово",
            StepStatus::Failed => "остановлен",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineStatus {
    Idle,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl PipelineStatus {
    pub fn label(self) -> &'static str {
        match self {
            PipelineStatus::Idle => "не запущен",
            PipelineStatus::Running => "выполняется",
            PipelineStatus::Paused => "пауза",
            PipelineStatus::Completed => "завершён",
            PipelineStatus::Failed => "остановлен с ошибкой",
            PipelineStatus::Cancelled => "отменён",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, PipelineStatus::Running | PipelineStatus::Paused)
    }
}

/// Состояние одного шага для вкладки «5 Пайплайн».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineStep {
    pub kind: StepKind,
    pub status: StepStatus,
    pub started_at: Option<DateTime<Local>>,
    pub duration_ms: u128,
    /// Краткое описание: аргументы, прогресс или итог шага.
    pub detail: String,
    /// Подробный журнал: заголовки новостей, саммари, ошибки статей.
    pub log: Vec<String>,
    pub error: Option<String>,
}

impl PipelineStep {
    pub fn new(kind: StepKind) -> Self {
        Self {
            kind,
            status: StepStatus::Pending,
            started_at: None,
            duration_ms: 0,
            detail: kind.description().to_string(),
            log: Vec::new(),
            error: None,
        }
    }

    pub fn title(&self) -> &'static str {
        self.kind.title()
    }

    pub fn tool(&self) -> &'static str {
        self.kind.tool()
    }

    fn push_log(&mut self, line: impl Into<String>) {
        if self.log.len() < 200 {
            self.log.push(line.into());
        }
    }
}

/// Полное состояние пайплайна.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineState {
    pub steps: Vec<PipelineStep>,
    pub status: PipelineStatus,
    pub selected_step: usize,
    pub current_step: Option<usize>,
    pub run_number: usize,
    pub started_at: Option<DateTime<Local>>,
    pub finished_at: Option<DateTime<Local>>,
    pub last_file: Option<String>,
    pub message: String,
    /// Поколение запуска: старые события фонового потока игнорируются.
    pub generation: u64,
}

impl Default for PipelineState {
    fn default() -> Self {
        Self {
            steps: StepKind::ALL
                .iter()
                .map(|kind| PipelineStep::new(*kind))
                .collect(),
            status: PipelineStatus::Idle,
            selected_step: 0,
            current_step: None,
            run_number: 0,
            started_at: None,
            finished_at: None,
            last_file: None,
            message: "Пайплайн ещё не запускался".into(),
            generation: 0,
        }
    }
}

impl PipelineState {
    pub fn begin(&mut self, now: DateTime<Local>) {
        self.steps = StepKind::ALL
            .iter()
            .map(|kind| PipelineStep::new(*kind))
            .collect();
        self.status = PipelineStatus::Running;
        self.selected_step = 0;
        self.current_step = None;
        self.run_number += 1;
        self.started_at = Some(now);
        self.finished_at = None;
        self.last_file = None;
        self.message = format!("запуск #{}: шаг 1 из 3", self.run_number);
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn set_paused(&mut self, paused: bool) {
        if !self.status.is_active() {
            return;
        }
        self.status = if paused {
            PipelineStatus::Paused
        } else {
            PipelineStatus::Running
        };
        self.message = if paused {
            "пауза: текущий вызов MCP доработает, следующий шаг ждёт продолжения".into()
        } else {
            "продолжение выполнения".into()
        };
    }

    pub fn apply(&mut self, event: PipelineEvent, now: DateTime<Local>) {
        match event {
            PipelineEvent::StepStarted { index, detail } => {
                if let Some(step) = self.steps.get_mut(index) {
                    step.status = StepStatus::Running;
                    step.started_at = Some(now);
                    step.detail = detail;
                    step.error = None;
                    step.log.clear();
                }
                self.current_step = Some(index);
                if self.status != PipelineStatus::Paused {
                    self.status = PipelineStatus::Running;
                }
                self.selected_step = index;
                self.message = format!("шаг {} из 3: {}", index + 1, step_title(index));
            }
            PipelineEvent::StepLog { index, line } => {
                if let Some(step) = self.steps.get_mut(index) {
                    step.push_log(line);
                }
            }
            PipelineEvent::StepFinished {
                index,
                ok,
                detail,
                error,
            } => {
                if let Some(step) = self.steps.get_mut(index) {
                    step.status = if ok {
                        StepStatus::Done
                    } else {
                        StepStatus::Failed
                    };
                    step.duration_ms = step
                        .started_at
                        .map(|started| {
                            now.signed_duration_since(started).num_milliseconds().max(0) as u128
                        })
                        .unwrap_or(0);
                    step.detail = detail;
                    step.error = error.clone();
                    step.push_log(if ok {
                        format!("итог: {}", step.detail)
                    } else {
                        format!(
                            "ошибка: {}",
                            error.clone().unwrap_or_else(|| step.detail.clone())
                        )
                    });
                }
                self.selected_step = index;
                if !ok {
                    self.status = PipelineStatus::Failed;
                }
            }
            PipelineEvent::Finished(outcome) => {
                self.status = if outcome.cancelled {
                    PipelineStatus::Cancelled
                } else if outcome.ok {
                    PipelineStatus::Completed
                } else {
                    PipelineStatus::Failed
                };
                self.finished_at = Some(now);
                self.last_file = outcome.file.clone();
                self.message = outcome.message.clone();
                self.current_step = if outcome.ok { None } else { self.current_step };
            }
        }
    }

    pub fn reset(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            ..Self::default()
        };
    }

    pub fn is_active(&self) -> bool {
        self.status.is_active()
    }

    pub fn done_count(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.status == StepStatus::Done)
            .count()
    }

    pub fn progress(&self) -> String {
        format!(
            "{} / {}",
            self.done_count(),
            self.steps.len().max(StepKind::ALL.len())
        )
    }

    pub fn selected(&self) -> Option<&PipelineStep> {
        self.steps.get(self.selected_step)
    }

    pub fn select_previous(&mut self) -> bool {
        if self.selected_step == 0 {
            return false;
        }
        self.selected_step -= 1;
        true
    }

    pub fn select_next(&mut self) -> bool {
        if self.selected_step + 1 >= self.steps.len() {
            return false;
        }
        self.selected_step += 1;
        true
    }

    pub fn clear_log(&mut self) {
        for step in &mut self.steps {
            step.log.clear();
        }
        self.message = "журнал шагов очищен".into();
    }
}

fn step_title(index: usize) -> &'static str {
    StepKind::ALL
        .get(index)
        .map(|kind| kind.title())
        .unwrap_or("шаг")
}

/// Управление фоновым выполнением: пауза и отмена.
#[derive(Debug, Clone, Default)]
pub struct PipelineControl {
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

impl PipelineControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pause(&self) {
        self.pause.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.pause.store(false, Ordering::Relaxed);
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pause.store(false, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn wait(&self) -> Result<(), String> {
        loop {
            if self.is_cancelled() {
                return Err("выполнение отменено пользователем".into());
            }
            if !self.is_paused() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// События фонового потока пайплайна.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineEvent {
    StepStarted {
        index: usize,
        detail: String,
    },
    StepLog {
        index: usize,
        line: String,
    },
    StepFinished {
        index: usize,
        ok: bool,
        detail: String,
        error: Option<String>,
    },
    Finished(PipelineOutcome),
}

/// Итог одного запуска.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineOutcome {
    pub ok: bool,
    pub cancelled: bool,
    pub message: String,
    pub file: Option<String>,
    pub articles: usize,
    pub summarized: usize,
}

impl PipelineOutcome {
    fn failed(message: impl Into<String>, articles: usize, summarized: usize) -> Self {
        Self {
            ok: false,
            cancelled: false,
            message: message.into(),
            file: None,
            articles,
            summarized,
        }
    }

    fn cancelled(message: impl Into<String>, articles: usize, summarized: usize) -> Self {
        Self {
            cancelled: true,
            ..Self::failed(message, articles, summarized)
        }
    }
}

/// Минимальный интерфейс хода агента. Продакшен-реализация вызывает
/// `Agent::run`, а тесты подставляют заранее заданные `TurnResult`.
pub trait PipelineAgent {
    fn has_tool(&self, name: &str) -> bool;
    fn run(&self, prompt: &str, on_event: &mut dyn FnMut(AgentEvent))
    -> Result<TurnResult, String>;
}

fn tool_error(value: &Value) -> Option<String> {
    if value.get("is_error") == Some(&Value::Bool(true)) {
        return Some(
            value
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| {
                    value
                        .get("content")
                        .and_then(|content| content.get("error"))
                        .and_then(Value::as_str)
                })
                .or_else(|| value.get("text").and_then(Value::as_str))
                .or_else(|| value.get("content").and_then(Value::as_str))
                .unwrap_or("неизвестная ошибка MCP-инструмента")
                .to_string(),
        );
    }
    value
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Все результаты одного MCP-инструмента из истории хода модели.
/// Если модель не вызвала инструмент или он вернул ошибку — это ошибка шага.
fn tool_values(turn: &TurnResult, tool: &str) -> Result<Vec<Value>, String> {
    let messages: Vec<&crate::domain::ChatMessage> = turn
        .history
        .iter()
        .filter(|message| message.role == Role::Tool && message.name.as_deref() == Some(tool))
        .collect();
    if messages.is_empty() {
        return Err(format!(
            "модель не вызвала MCP-инструмент «{tool}»: в истории нет tool-результата"
        ));
    }
    let mut values = Vec::new();
    for message in messages {
        let value: Value = serde_json::from_str(message.text())
            .map_err(|error| format!("tool-результат «{tool}» не JSON: {error}"))?;
        if let Some(error) = tool_error(&value) {
            return Err(format!("{tool} вернул ошибку: {error}"));
        }
        values.push(value);
    }
    Ok(values)
}

/// Описание одной новости, извлечённой из ответа `news_search`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    pub title: String,
    pub description: String,
    pub content: String,
    pub url: String,
    pub source: String,
    pub published_at: String,
}

impl Article {
    pub fn has_text(&self) -> bool {
        !self.description.trim().is_empty() || !self.content.trim().is_empty()
    }
}

/// Аргументы поиска: экономика, русский язык, последние 24 часа.
pub fn search_arguments(now: DateTime<Local>) -> Value {
    search_arguments_for_hours(now, 24)
}

/// Аргументы поиска за последние `hours` часов. Нужны как запасные окна:
/// NewsAPI Developer отдаёт статьи с задержкой, поэтому окно «последние
/// 24 часа» может быть пустым, а «последние 48 часов» — нет.
pub fn search_arguments_for_hours(now: DateTime<Local>, hours: i64) -> Value {
    // NewsAPI работает с UTC; передаём явный `Z`, чтобы локальный часовой
    // пояс не сдвигал окно в будущее.
    let from = (now - chrono::Duration::hours(hours))
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let to = now
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    json!({
        "query": PIPELINE_QUERY,
        "language": PIPELINE_LANGUAGE,
        "sort_by": "publishedAt",
        "from": from,
        "to": to,
        "page_size": PIPELINE_PAGE_SIZE,
    })
}

/// Запасной вариант без дат: NewsAPI сортирует по свежести и отдаёт самые
/// новые доступные статьи. Нужен, если часы машины и данные NewsAPI
/// расходятся или тариф задерживает публикации.
pub fn search_arguments_latest() -> Value {
    json!({
        "query": PIPELINE_QUERY,
        "language": PIPELINE_LANGUAGE,
        "sort_by": "publishedAt",
        "page_size": PIPELINE_PAGE_SIZE,
    })
}

/// Последняя попытка: без фильтра языка, чтобы не остаться без новостей,
/// если русскоязычных статей по экономике нет вовсе.
pub fn search_arguments_any_language() -> Value {
    json!({
        "query": PIPELINE_QUERY_EN,
        "sort_by": "publishedAt",
        "page_size": PIPELINE_PAGE_SIZE,
    })
}

/// Имя итогового файла в scheduler-results.
pub fn result_file_name(now: DateTime<Local>) -> String {
    format!("pipeline-{}.md", now.format("%Y-%m-%d_%H-%M-%S"))
}

/// Разбирает компактный ответ `news_search` в список статей.
pub fn parse_articles(value: &Value) -> Vec<Article> {
    value
        .get("articles")
        .and_then(Value::as_array)
        .map(|articles| {
            articles
                .iter()
                .filter_map(article_from_value)
                .filter(|article| !article.title.is_empty() || article.has_text())
                .collect()
        })
        .unwrap_or_default()
}

fn article_from_value(value: &Value) -> Option<Article> {
    let source = value
        .get("source")
        .map(|source| match source {
            Value::String(name) => name.clone(),
            Value::Object(object) => object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    Some(Article {
        title: text_field(value, "title"),
        description: text_field(value, "description"),
        content: text_field(value, "content"),
        url: text_field(value, "url"),
        source,
        published_at: text_field(value, "published_at"),
    })
}

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Аргументы `news_summarize` для одной статьи.
pub fn summarize_arguments(article: &Article) -> Value {
    let title = if article.title.trim().is_empty() {
        "Без заголовка"
    } else {
        article.title.as_str()
    };
    json!({
        "title": title,
        "description": article.description,
        "content": article.content,
        "url": article.url,
        "source": article.source,
        "published_at": article.published_at,
        "max_sentences": 3,
    })
}

fn summary_from_value(value: &Value) -> Result<String, String> {
    let summary = value
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if summary.is_empty() {
        return Err("инструмент news_summarize вернул пустое саммари".into());
    }
    Ok(summary.to_string())
}

/// Собирает итоговый Markdown со всеми саммари.
pub fn build_markdown(
    now: DateTime<Local>,
    from: &str,
    to: &str,
    articles: &[Article],
    summaries: &[String],
) -> String {
    let mut text = String::new();
    text.push_str("# Пайплайн новостей по экономике\n\n");
    text.push_str(&format!("- Запуск: {}\n", now.format("%Y-%m-%d %H:%M:%S")));
    text.push_str(&format!("- Период: {from} — {to}\n"));
    text.push_str("- Инструменты: `news_search` → `news_summarize` → `results_save`\n");
    text.push_str(&format!("- Новостей: {}\n", summaries.len()));
    text.push('\n');
    for (index, (article, summary)) in articles.iter().zip(summaries).enumerate() {
        text.push_str(&format!("## {}. {}\n\n", index + 1, article.title));
        if !article.source.is_empty() || !article.published_at.is_empty() {
            text.push_str(&format!(
                "- Источник: {} · {}\n",
                if article.source.is_empty() {
                    "—"
                } else {
                    &article.source
                },
                if article.published_at.is_empty() {
                    "—"
                } else {
                    &article.published_at
                }
            ));
        }
        if !article.url.is_empty() {
            text.push_str(&format!("- Ссылка: {}\n", article.url));
        }
        text.push_str(&format!("\n**Саммари:** {summary}\n\n"));
    }
    text
}

/// Выполняет пайплайн. Каждый шаг — отдельный ход LLM через `PipelineAgent`;
/// события шагов идут в `emit`, а HTTP-обмены модели — в `on_agent_event`.
pub fn run_pipeline(
    agent: &dyn PipelineAgent,
    control: &PipelineControl,
    now: DateTime<Local>,
    emit: &mut dyn FnMut(PipelineEvent),
    on_agent_event: &mut dyn FnMut(AgentEvent),
) -> PipelineOutcome {
    let windows = [
        (search_arguments(now), "последние 24 часа"),
        (search_arguments_for_hours(now, 48), "последние 48 часов"),
        (search_arguments_latest(), "последние доступные NewsAPI"),
        (
            search_arguments_any_language(),
            "последние доступные NewsAPI · любой язык",
        ),
    ];
    let mut from = windows[0].0["from"].as_str().unwrap_or("—").to_string();
    let mut to = windows[0].0["to"].as_str().unwrap_or("—").to_string();
    let mut used_window = windows[0].1;

    // Шаг 1. Поиск новостей — отдельный ход модели на каждое окно.
    if let Err(error) = control.wait() {
        return cancel(0, error, 0, 0, emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 0,
        detail: format!("{} · {} · {} — {}", SEARCH_TOOL, PIPELINE_QUERY, from, to),
    });
    if !agent.has_tool(SEARCH_TOOL) {
        return fail(
            0,
            format!(
                "MCP-инструмент «{SEARCH_TOOL}» недоступен: подключите сервер news на вкладке 3 MCP"
            ),
            0,
            0,
            emit,
        );
    }
    let mut articles = Vec::new();
    let mut attempts: Vec<String> = Vec::new();
    for (arguments, label) in windows {
        let prompt = search_prompt(&arguments);
        let turn = match agent.run(&prompt, on_agent_event) {
            Ok(turn) => turn,
            Err(error) => {
                return fail(
                    0,
                    format!("LLM не выполнил шаг 1 (окно «{label}»): {error}"),
                    0,
                    0,
                    emit,
                );
            }
        };
        log_agent_reply(&turn, 0, emit);
        let values = match tool_values(&turn, SEARCH_TOOL) {
            Ok(values) => values,
            Err(error) => {
                return fail(
                    0,
                    format!("шаг 1 остановлен: {error}; шаг 2 не запускается"),
                    0,
                    0,
                    emit,
                );
            }
        };
        let mut parsed = Vec::new();
        let mut total = 0u64;
        for value in &values {
            total += value
                .get("total_results")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            parsed.extend(parse_articles(value));
        }
        let parsed = dedupe_articles(parsed);
        if parsed.is_empty() {
            attempts.push(format!("{label}: 0 статей (total_results={total})"));
            emit(PipelineEvent::StepLog {
                index: 0,
                line: format!("окно «{label}»: пусто (total_results={total})"),
            });
        } else {
            from = arguments["from"]
                .as_str()
                .unwrap_or("последние доступные NewsAPI")
                .to_string();
            to = arguments["to"].as_str().unwrap_or("—").to_string();
            used_window = label;
            emit(PipelineEvent::StepLog {
                index: 0,
                line: format!("окно «{label}»: найдено {}", parsed.len()),
            });
            articles = parsed;
            break;
        }
    }
    if articles.is_empty() {
        return fail(
            0,
            format!(
                "поиск вернул пустой список новостей — шаг 2 (саммари) не запускается. \
                 Проверены окна: {}",
                attempts.join("; ")
            ),
            0,
            0,
            emit,
        );
    }
    for article in &articles {
        emit(PipelineEvent::StepLog {
            index: 0,
            line: format!(
                "{} — {}",
                if article.title.is_empty() {
                    "без заголовка"
                } else {
                    &article.title
                },
                if article.source.is_empty() {
                    "источник не указан"
                } else {
                    &article.source
                }
            ),
        });
    }
    emit(PipelineEvent::StepFinished {
        index: 0,
        ok: true,
        detail: format!("найдено новостей: {} · окно: {used_window}", articles.len()),
        error: None,
    });

    // Шаг 2. Саммари каждой новости — отдельный ход модели на статью.
    if let Err(error) = control.wait() {
        return cancel(1, error, articles.len(), 0, emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 1,
        detail: format!("{} · статей: {}", SUMMARIZE_TOOL, articles.len()),
    });
    if !agent.has_tool(SUMMARIZE_TOOL) {
        return fail(
            1,
            format!(
                "MCP-инструмент «{SUMMARIZE_TOOL}» недоступен: подключите сервер news на вкладке 3 MCP"
            ),
            articles.len(),
            0,
            emit,
        );
    }
    let mut summaries = Vec::with_capacity(articles.len());
    for (index, article) in articles.iter().enumerate() {
        if let Err(error) = control.wait() {
            return cancel(1, error, articles.len(), summaries.len(), emit);
        }
        let title = if article.title.is_empty() {
            format!("статья {}", index + 1)
        } else {
            article.title.clone()
        };
        emit(PipelineEvent::StepLog {
            index: 1,
            line: format!("[{}/{}] {}", index + 1, articles.len(), title),
        });
        if !article.has_text() {
            return fail(
                1,
                format!(
                    "статья {}/{} «{}» не содержит текста для саммари — шаг 3 не запускается",
                    index + 1,
                    articles.len(),
                    title
                ),
                articles.len(),
                summaries.len(),
                emit,
            );
        }
        let prompt = summarize_prompt(article);
        let turn = match agent.run(&prompt, on_agent_event) {
            Ok(turn) => turn,
            Err(error) => {
                return fail(
                    1,
                    format!(
                        "LLM не выполнил саммари статьи {}/{} «{}»: {error}; шаг 3 не запускается",
                        index + 1,
                        articles.len(),
                        title
                    ),
                    articles.len(),
                    summaries.len(),
                    emit,
                );
            }
        };
        log_agent_reply(&turn, 1, emit);
        let value = match tool_values(&turn, SUMMARIZE_TOOL) {
            Ok(mut values) => values.pop().unwrap_or(Value::Null),
            Err(error) => {
                return fail(
                    1,
                    format!(
                        "саммари статьи {}/{} «{}» не получено: {error}; шаг 3 не запускается",
                        index + 1,
                        articles.len(),
                        title
                    ),
                    articles.len(),
                    summaries.len(),
                    emit,
                );
            }
        };
        match summary_from_value(&value) {
            Ok(summary) => {
                emit(PipelineEvent::StepLog {
                    index: 1,
                    line: format!("  саммари: {summary}"),
                });
                summaries.push(summary);
            }
            Err(error) => {
                return fail(
                    1,
                    format!(
                        "саммари статьи {}/{} «{}» не получено: {error}; шаг 3 не запускается",
                        index + 1,
                        articles.len(),
                        title
                    ),
                    articles.len(),
                    summaries.len(),
                    emit,
                );
            }
        }
    }
    emit(PipelineEvent::StepFinished {
        index: 1,
        ok: true,
        detail: format!("саммари готовы: {}/{}", summaries.len(), articles.len()),
        error: None,
    });

    // Шаг 3. Сохранение всех саммари в один файл — отдельный ход модели.
    let file_name = result_file_name(now);
    let markdown = build_markdown(now, &from, &to, &articles, &summaries);
    if let Err(error) = control.wait() {
        return cancel(2, error, articles.len(), summaries.len(), emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 2,
        detail: format!("{} · {} · {} байт", SAVE_TOOL, file_name, markdown.len()),
    });
    if !agent.has_tool(SAVE_TOOL) {
        return fail(
            2,
            format!(
                "MCP-инструмент «{SAVE_TOOL}» недоступен: подключите сервер results на вкладке 3 MCP"
            ),
            articles.len(),
            summaries.len(),
            emit,
        );
    }
    let save_arguments = json!({"name": file_name, "content": markdown, "overwrite": false});
    let prompt = save_prompt(&save_arguments);
    let turn = match agent.run(&prompt, on_agent_event) {
        Ok(turn) => turn,
        Err(error) => {
            return fail(
                2,
                format!("LLM не выполнил сохранение файла: {error}"),
                articles.len(),
                summaries.len(),
                emit,
            );
        }
    };
    log_agent_reply(&turn, 2, emit);
    let save_result = match tool_values(&turn, SAVE_TOOL) {
        Ok(mut values) => values.pop().unwrap_or(Value::Null),
        Err(error) => {
            return fail(
                2,
                format!("сохранение файла завершилось ошибкой: {error}"),
                articles.len(),
                summaries.len(),
                emit,
            );
        }
    };
    let saved_name = save_result
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let saved_bytes = save_result
        .get("bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if saved_name.is_empty() || saved_bytes == 0 {
        return fail(
            2,
            format!(
                "results_save вернул пустой результат (имя «{saved_name}», байт {saved_bytes}) — файл не считается сохранённым"
            ),
            articles.len(),
            summaries.len(),
            emit,
        );
    }
    emit(PipelineEvent::StepLog {
        index: 2,
        line: format!("сохранено: {saved_name} · {saved_bytes} байт"),
    });
    emit(PipelineEvent::StepFinished {
        index: 2,
        ok: true,
        detail: format!("файл сохранён: {saved_name} ({saved_bytes} байт)"),
        error: None,
    });

    let outcome = PipelineOutcome {
        ok: true,
        cancelled: false,
        message: format!(
            "пайплайн завершён: саммари {}/{} новостей сохранены в {saved_name}",
            summaries.len(),
            articles.len()
        ),
        file: Some(saved_name),
        articles: articles.len(),
        summarized: summaries.len(),
    };
    emit(PipelineEvent::Finished(outcome.clone()));
    outcome
}

fn search_prompt(arguments: &Value) -> String {
    tool_prompt(
        1,
        SEARCH_TOOL,
        arguments,
        "Найди новости по экономике за указанный период.",
    )
}

fn summarize_prompt(article: &Article) -> String {
    tool_prompt(
        2,
        SUMMARIZE_TOOL,
        &summarize_arguments(article),
        "Сделай краткое саммари одной новости.",
    )
}

fn save_prompt(arguments: &Value) -> String {
    tool_prompt(
        3,
        SAVE_TOOL,
        arguments,
        "Сохрани готовые саммари в один файл.",
    )
}

fn tool_prompt(step: usize, tool: &str, arguments: &Value, task: &str) -> String {
    let arguments = serde_json::to_string(arguments).unwrap_or_else(|_| "{}".into());
    format!(
        "Ты выполняешь шаг {step} пайплайна. {task}\n\
         Вызови MCP-инструмент {tool} и передай ровно эти аргументы.\n\
         ИНСТРУМЕНТ: {tool}\n\
         АРГУМЕНТЫ (JSON): {arguments}\n\
         Не вызывай другие инструменты. Не придумывай данные. \
         После результата инструмента заверши ответ."
    )
}

fn log_agent_reply(turn: &TurnResult, index: usize, emit: &mut dyn FnMut(PipelineEvent)) {
    let text = turn.final_text.trim();
    if !text.is_empty() {
        emit(PipelineEvent::StepLog {
            index,
            line: format!("ответ модели: {}", truncate_chars(text, 240)),
        });
    }
    emit(PipelineEvent::StepLog {
        index,
        line: format!(
            "LLM: шагов {} · токенов {}",
            turn.steps, turn.usage.total_tokens
        ),
    });
}

fn dedupe_articles(articles: Vec<Article>) -> Vec<Article> {
    let mut seen = std::collections::HashSet::new();
    articles
        .into_iter()
        .filter(|article| {
            let key = if article.url.is_empty() {
                article.title.clone()
            } else {
                article.url.clone()
            };
            seen.insert(key)
        })
        .collect()
}

fn truncate_chars(text: &str, limit: usize) -> String {
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

fn fail(
    index: usize,
    message: String,
    articles: usize,
    summarized: usize,
    emit: &mut dyn FnMut(PipelineEvent),
) -> PipelineOutcome {
    emit(PipelineEvent::StepFinished {
        index,
        ok: false,
        detail: format!("шаг {} остановлен", index + 1),
        error: Some(message.clone()),
    });
    let outcome = PipelineOutcome::failed(
        format!(
            "остановка на шаге {} ({}): {message}",
            index + 1,
            step_title(index)
        ),
        articles,
        summarized,
    );
    emit(PipelineEvent::Finished(outcome.clone()));
    outcome
}

fn cancel(
    index: usize,
    error: String,
    articles: usize,
    summarized: usize,
    emit: &mut dyn FnMut(PipelineEvent),
) -> PipelineOutcome {
    emit(PipelineEvent::StepFinished {
        index,
        ok: false,
        detail: format!("шаг {} отменён", index + 1),
        error: Some(error.clone()),
    });
    let outcome = PipelineOutcome::cancelled(
        format!("пайплайн отменён на шаге {}: {error}", index + 1),
        articles,
        summarized,
    );
    emit(PipelineEvent::Finished(outcome.clone()));
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use chrono::TimeZone;

    use crate::domain::{ChatMessage, ToolCall, Usage};

    fn at() -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
            .single()
            .expect("валидное время")
    }

    fn tool_turn(tool: &str, arguments: Value, result: Value) -> TurnResult {
        TurnResult {
            final_text: "готово".into(),
            history: vec![
                ChatMessage::user("prompt"),
                ChatMessage::assistant_tool_calls(
                    None,
                    vec![ToolCall {
                        id: "call_1".into(),
                        name: tool.into(),
                        arguments: arguments.to_string(),
                    }],
                ),
                ChatMessage::tool_result("call_1", tool, result.to_string()),
                ChatMessage::assistant("готово"),
            ],
            exchanges: Vec::new(),
            usage: Usage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
            },
            steps: 2,
        }
    }

    fn text_turn(text: &str) -> TurnResult {
        TurnResult {
            final_text: text.into(),
            history: vec![ChatMessage::user("prompt"), ChatMessage::assistant(text)],
            exchanges: Vec::new(),
            usage: Usage::default(),
            steps: 1,
        }
    }

    fn search_value(articless: Value, total: u64) -> Value {
        json!({
            "status": "ok",
            "total_results": total,
            "articles": articless,
        })
    }

    fn article(title: &str, description: &str) -> Value {
        json!({
            "title": title,
            "description": description,
            "url": format!("https://example.com/{title}"),
            "source": "Мок",
            "published_at": "2026-11-30T10:00:00Z",
        })
    }

    fn success_articles() -> Value {
        json!([
            article(
                "ВВП вырос",
                "Экономика выросла на 3%. Инфляция замедлилась."
            ),
            article("Рынок вырос", "Индекс вырос на 2%. Инвесторы довольны."),
        ])
    }

    struct ScriptedAgent {
        has: Vec<&'static str>,
        runs: Mutex<VecDeque<Result<TurnResult, String>>>,
        prompts: Mutex<Vec<String>>,
    }

    impl ScriptedAgent {
        fn new(has: Vec<&'static str>, runs: Vec<Result<TurnResult, String>>) -> Self {
            Self {
                has,
                runs: Mutex::new(runs.into()),
                prompts: Mutex::new(Vec::new()),
            }
        }

        fn success() -> Self {
            Self::new(
                vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
                vec![
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "pipeline-test.md"}),
                        json!({"name": "pipeline-test.md", "bytes": 321}),
                    )),
                ],
            )
        }

        fn prompts(&self) -> Vec<String> {
            self.prompts.lock().unwrap().clone()
        }
    }

    impl PipelineAgent for ScriptedAgent {
        fn has_tool(&self, name: &str) -> bool {
            self.has.contains(&name)
        }

        fn run(
            &self,
            prompt: &str,
            _on_event: &mut dyn FnMut(AgentEvent),
        ) -> Result<TurnResult, String> {
            self.prompts.lock().unwrap().push(prompt.to_string());
            self.runs
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err("нет сценария хода модели".into()))
        }
    }

    fn run(agent: &ScriptedAgent) -> (PipelineOutcome, Vec<PipelineEvent>) {
        let mut events = Vec::new();
        let outcome = run_pipeline(
            agent,
            &PipelineControl::new(),
            at(),
            &mut |event| events.push(event),
            &mut |_| {},
        );
        (outcome, events)
    }

    #[test]
    fn success_runs_three_llm_steps_and_passes_summaries() {
        let agent = ScriptedAgent::success();
        let (outcome, emitted) = run(&agent);
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.articles, 2);
        assert_eq!(outcome.summarized, 2);
        assert_eq!(agent.prompts().len(), 4);
        assert!(agent.prompts()[0].contains("ИНСТРУМЕНТ: news_search"));
        assert!(agent.prompts()[1].contains("ИНСТРУМЕНТ: news_summarize"));
        assert!(agent.prompts()[3].contains("ИНСТРУМЕНТ: results_save"));
        assert!(emitted.iter().any(|event| matches!(
            event,
            PipelineEvent::StepFinished {
                index: 2,
                ok: true,
                ..
            }
        )));
        let save_prompt = &agent.prompts()[3];
        assert!(save_prompt.contains("Экономика выросла на 3%."));
        assert!(save_prompt.contains("Индекс вырос на 2%."));
    }

    #[test]
    fn empty_search_stops_before_summarize_and_save() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            (0..4)
                .map(|_| {
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(json!([]), 0),
                    ))
                })
                .collect(),
        );
        let (outcome, emitted) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("пустой список"));
        assert!(outcome.message.contains("последние 48 часов"));
        assert!(outcome.message.contains("любой язык"));
        assert_eq!(agent.prompts().len(), 4);
        assert!(
            !agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains(SUMMARIZE_TOOL))
        );
        let mut state = PipelineState::default();
        state.begin(at());
        for event in emitted {
            state.apply(event, at());
        }
        assert_eq!(state.steps[0].status, StepStatus::Failed);
        assert_eq!(state.steps[1].status, StepStatus::Pending);
        assert_eq!(state.steps[2].status, StepStatus::Pending);
        assert!(state.message.contains("шаг 2"));
    }

    #[test]
    fn search_falls_back_to_wider_window_when_last_day_is_empty() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments(at()),
                    search_value(json!([]), 0),
                )),
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments_for_hours(at(), 48),
                    search_value(
                        json!([article(
                            "ВВП вырос",
                            "Экономика выросла на 3%. Инфляция замедлилась."
                        )]),
                        1,
                    ),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "ВВП вырос"}),
                    json!({"summary": "Экономика выросла на 3%."}),
                )),
                Ok(tool_turn(
                    SAVE_TOOL,
                    json!({"name": "pipeline-test.md"}),
                    json!({"name": "pipeline-test.md", "bytes": 123}),
                )),
            ],
        );
        let (outcome, emitted) = run(&agent);
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.articles, 1);
        assert_eq!(agent.prompts().len(), 4);
        assert!(emitted.iter().any(|event| matches!(
            event,
            PipelineEvent::StepLog { index: 0, line } if line.contains("последние 48 часов")
        )));
        let expected_from = (at() - chrono::Duration::hours(48))
            .with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        assert!(agent.prompts()[1].contains(&expected_from));
    }

    #[test]
    fn summarize_error_stops_before_save() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments(at()),
                    search_value(success_articles(), 2),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "ВВП вырос"}),
                    json!({"is_error": true, "error": "саммари недоступно"}),
                )),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("шаге 2"));
        assert!(outcome.message.contains("саммари недоступно"));
        assert_eq!(agent.prompts().len(), 2);
        assert!(
            !agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains(SAVE_TOOL))
        );
    }

    #[test]
    fn empty_summary_stops_before_save() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments(at()),
                    search_value(success_articles(), 2),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "ВВП вырос"}),
                    json!({"summary": "   "}),
                )),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("пустое саммари"));
        assert_eq!(agent.prompts().len(), 2);
    }

    #[test]
    fn model_without_tool_call_stops_step_one() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![Ok(text_turn("я не буду вызывать инструмент"))],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("не вызвала MCP-инструмент"));
        assert_eq!(agent.prompts().len(), 1);
    }

    #[test]
    fn article_without_text_stops_before_summarize_call() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![Ok(tool_turn(
                SEARCH_TOOL,
                search_arguments(at()),
                search_value(
                    json!([{"title": "Только заголовок", "url": "https://example.com"}]),
                    1,
                ),
            ))],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("не содержит текста"));
        assert_eq!(agent.prompts().len(), 1);
    }

    #[test]
    fn save_error_reports_third_step() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments(at()),
                    search_value(success_articles(), 2),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "ВВП вырос"}),
                    json!({"summary": "Экономика выросла на 3%."}),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "Рынок вырос"}),
                    json!({"summary": "Индекс вырос на 2%."}),
                )),
                Ok(tool_turn(
                    SAVE_TOOL,
                    json!({"name": "pipeline-test.md"}),
                    json!({"is_error": true, "error": "диск недоступен"}),
                )),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("шаге 3"));
        assert!(outcome.message.contains("диск недоступен"));
        assert_eq!(agent.prompts().len(), 4);
    }

    #[test]
    fn empty_save_result_is_not_success() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                Ok(tool_turn(
                    SEARCH_TOOL,
                    search_arguments(at()),
                    search_value(success_articles(), 2),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "ВВП вырос"}),
                    json!({"summary": "Экономика выросла на 3%."}),
                )),
                Ok(tool_turn(
                    SUMMARIZE_TOOL,
                    json!({"title": "Рынок вырос"}),
                    json!({"summary": "Индекс вырос на 2%."}),
                )),
                Ok(tool_turn(
                    SAVE_TOOL,
                    json!({"name": "pipeline-test.md"}),
                    json!({"name": "", "bytes": 0}),
                )),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("файл не считается сохранённым"));
    }

    #[test]
    fn missing_search_tool_reports_step_one() {
        let agent = ScriptedAgent::new(vec![SUMMARIZE_TOOL, SAVE_TOOL], Vec::new());
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("news_search"));
        assert!(agent.prompts().is_empty());
    }

    #[test]
    fn state_tracks_current_step_and_pause() {
        let mut state = PipelineState::default();
        state.begin(at());
        assert_eq!(state.status, PipelineStatus::Running);
        assert_eq!(state.run_number, 1);
        state.apply(
            PipelineEvent::StepStarted {
                index: 0,
                detail: "поиск".into(),
            },
            at(),
        );
        assert_eq!(state.current_step, Some(0));
        assert_eq!(state.steps[0].status, StepStatus::Running);
        state.apply(
            PipelineEvent::StepFinished {
                index: 0,
                ok: true,
                detail: "найдено 2".into(),
                error: None,
            },
            at(),
        );
        assert_eq!(state.steps[0].status, StepStatus::Done);
        assert_eq!(state.done_count(), 1);
        state.set_paused(true);
        assert_eq!(state.status, PipelineStatus::Paused);
        state.set_paused(false);
        assert_eq!(state.status, PipelineStatus::Running);
        assert_eq!(state.progress(), "1 / 3");
    }

    #[test]
    fn search_arguments_cover_last_24_hours() {
        let now = at();
        let value = search_arguments(now);
        assert_eq!(value["query"], PIPELINE_QUERY);
        assert_eq!(value["language"], "ru");
        assert_eq!(
            value["from"].as_str().unwrap(),
            (now - chrono::Duration::hours(24))
                .with_timezone(&Utc)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        );
        assert_eq!(
            value["to"].as_str().unwrap(),
            now.with_timezone(&Utc)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        );
        assert_eq!(value["page_size"], PIPELINE_PAGE_SIZE);
    }

    #[test]
    fn article_parser_keeps_empty_text_marker() {
        let value = json!({
            "articles": [
                {"title": "Есть текст", "description": "Описание."},
                {"title": "Только заголовок", "description": ""},
                {"description": ""}
            ]
        });
        let articles = parse_articles(&value);
        assert_eq!(articles.len(), 2);
        assert!(articles[0].has_text());
        assert!(!articles[1].has_text());
    }

    #[test]
    fn step_for_tool_maps_three_pipeline_tools() {
        assert_eq!(step_for_tool(SEARCH_TOOL), Some(0));
        assert_eq!(step_for_tool(SUMMARIZE_TOOL), Some(1));
        assert_eq!(step_for_tool(SAVE_TOOL), Some(2));
        assert_eq!(step_for_tool("calculate"), None);
    }
}
