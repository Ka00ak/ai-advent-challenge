//! Оркестрация MCP-инструментов из нескольких серверов, которую выполняет LLM.
//!
//! Пайплайн состоит из пяти шагов и двух параллельных веток:
//!
//! ```text
//! ветка GitHub:  1 search_repositories → 2 list_issues × 10 репозиториев
//! ветка новостей: 3 news_search        → 4 news_summarize × N статей
//!                                   ↓ дождаться обеих веток
//!                        5 results_save — один общий отчёт
//! ```
//!
//! Каждый шаг — отдельный ход того же `Agent`, что и чат: модель DeepSeek
//! получает промпт с аргументами, сама вызывает нужный MCP-инструмент, а
//! результат возвращается модели как `tool`-сообщение. Поэтому в журнале
//! `2 API` видны настоящие HTTP-запросы.
//!
//! Ветки выполняются одновременно в двух потоках. Если одна ветка падает
//! (например, MCP-сервер GitHub недоступен), другая продолжает работу, а
//! итоговый отчёт явно помечает недоступный раздел. Данные не выдумываются:
//! отсутствующая ветка сохраняется как «недоступно» с причиной.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};

use crate::agent::{AgentEvent, TurnResult};
use crate::domain::Role;

pub const REPOS_TOOL: &str = "search_repositories";
pub const ISSUES_TOOL: &str = "list_issues";
pub const SEARCH_TOOL: &str = "news_search";
pub const SUMMARIZE_TOOL: &str = "news_summarize";
pub const SAVE_TOOL: &str = "results_save";

pub const PIPELINE_QUERY: &str = "экономика OR инфляция OR ВВП OR рынок";
pub const PIPELINE_QUERY_EN: &str = "economy OR inflation OR GDP OR market";
pub const PIPELINE_LANGUAGE: &str = "ru";
pub const PIPELINE_PAGE_SIZE: u32 = 10;

/// Широкий запрос GitHub: страница выбирается псевдослучайно по времени
/// запуска, поэтому каждый прогон получает свой набор из 10 репозиториев.
pub const REPOSITORY_QUERY: &str = "stars:>1000";
pub const REPOSITORY_PAGE_MAX: u32 = 10;
pub const PIPELINE_REPO_COUNT: usize = 10;
pub const PIPELINE_ISSUES_PER_REPO: usize = 3;
/// Запрашиваем с запасом: в выдачу GitHub попадают pull request'ы, их надо
/// отфильтровать, чтобы осталось три настоящих issue.
pub const PIPELINE_ISSUES_FETCH: u32 = 10;

/// Один шаг пайплайна.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Repositories,
    Issues,
    NewsSearch,
    NewsSummarize,
    Save,
}

impl StepKind {
    pub const ALL: [StepKind; 5] = [
        StepKind::Repositories,
        StepKind::Issues,
        StepKind::NewsSearch,
        StepKind::NewsSummarize,
        StepKind::Save,
    ];

    pub fn index(self) -> usize {
        match self {
            StepKind::Repositories => 0,
            StepKind::Issues => 1,
            StepKind::NewsSearch => 2,
            StepKind::NewsSummarize => 3,
            StepKind::Save => 4,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            StepKind::Repositories => "10 случайных репозиториев",
            StepKind::Issues => "Последние issue каждого репозитория",
            StepKind::NewsSearch => "Новости по экономике мира",
            StepKind::NewsSummarize => "Саммари каждой новости",
            StepKind::Save => "Сохранение общего отчёта",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            StepKind::Repositories => "search_repositories · GitHub MCP",
            StepKind::Issues => "list_issues · по 3 issue на репозиторий",
            StepKind::NewsSearch => "news_search · последние 24 часа",
            StepKind::NewsSummarize => "news_summarize · по одной новости",
            StepKind::Save => "results_save · scheduler-results/",
        }
    }

    pub fn tool(self) -> &'static str {
        match self {
            StepKind::Repositories => REPOS_TOOL,
            StepKind::Issues => ISSUES_TOOL,
            StepKind::NewsSearch => SEARCH_TOOL,
            StepKind::NewsSummarize => SUMMARIZE_TOOL,
            StepKind::Save => SAVE_TOOL,
        }
    }

    /// Ветка, к которой относится шаг. Нужна для параллельного отображения.
    pub fn branch(self) -> Branch {
        match self {
            StepKind::Repositories | StepKind::Issues => Branch::Github,
            StepKind::NewsSearch | StepKind::NewsSummarize => Branch::News,
            StepKind::Save => Branch::Save,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branch {
    Github,
    News,
    Save,
}

impl Branch {
    pub fn label(self) -> &'static str {
        match self {
            Branch::Github => "GitHub",
            Branch::News => "Новости",
            Branch::Save => "Сохранение",
        }
    }
}

/// Номер шага по имени MCP-инструмента. Квалификатор `server__tool`
/// отбрасывается, чтобы журнал API и режимы работали и для разруленных имён.
pub fn step_for_tool(name: &str) -> Option<usize> {
    let base = name.rsplit_once("__").map(|(_, base)| base).unwrap_or(name);
    StepKind::ALL
        .iter()
        .find(|step| step.tool() == base)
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
    /// Обе ветки не удалось собрать полностью, но отчёт сохранён с
    /// явной пометкой недоступных разделов.
    Partial,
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
            PipelineStatus::Partial => "завершён с предупреждением",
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
    /// Подробный журнал: репозитории, issue, заголовки, саммари, ошибки.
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
        if self.log.len() < 300 {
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
    /// Автоматически переключать выбор на выполняющийся шаг. Выключается,
    /// когда пользователь сам выбрал шаг стрелками, чтобы параллельные ветки
    /// не выдёргивали фокус из панели деталей.
    pub follow_selection: bool,
    /// Последний запущенный шаг. При параллельных ветках их несколько —
    /// полный список находится в `running_steps`.
    pub current_step: Option<usize>,
    pub running_steps: Vec<usize>,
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
            follow_selection: true,
            current_step: None,
            running_steps: Vec::new(),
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
        self.follow_selection = true;
        self.current_step = None;
        self.running_steps.clear();
        self.run_number += 1;
        self.started_at = Some(now);
        self.finished_at = None;
        self.last_file = None;
        self.message = format!(
            "запуск #{}: две ветки — GitHub (шаги 1–2) и новости (шаги 3–4), затем шаг 5",
            self.run_number
        );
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
            "пауза: текущие вызовы MCP доработают, следующие ходы ждут продолжения".into()
        } else {
            "продолжение выполнения обеих веток".into()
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
                self.running_steps.retain(|value| *value != index);
                self.running_steps.push(index);
                self.current_step = Some(index);
                if self.status != PipelineStatus::Paused {
                    self.status = PipelineStatus::Running;
                }
                if self.follow_selection {
                    self.selected_step = index;
                }
                self.message = self.running_message();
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
                self.running_steps.retain(|value| *value != index);
                if self.follow_selection {
                    self.selected_step = index;
                }
                if !ok && self.running_steps.is_empty() {
                    self.status = PipelineStatus::Failed;
                }
                if !self.running_steps.is_empty() {
                    self.message = self.running_message();
                }
            }
            PipelineEvent::Finished(outcome) => {
                self.status = if outcome.cancelled {
                    PipelineStatus::Cancelled
                } else if outcome.ok && outcome.partial {
                    PipelineStatus::Partial
                } else if outcome.ok {
                    PipelineStatus::Completed
                } else {
                    PipelineStatus::Failed
                };
                self.finished_at = Some(now);
                self.last_file = outcome.file.clone();
                self.message = outcome.message.clone();
                self.running_steps.clear();
                self.current_step = if outcome.ok { None } else { self.current_step };
            }
        }
    }

    fn running_message(&self) -> String {
        if self.running_steps.is_empty() {
            return "между шагами".into();
        }
        let mut indices = self.running_steps.clone();
        indices.sort_unstable();
        if indices.len() == 1 {
            let index = indices[0];
            return format!("шаг {} из 5: {}", index + 1, step_title(index));
        }
        let labels: Vec<String> = indices
            .iter()
            .map(|index| format!("{} ({})", index + 1, StepKind::ALL[*index].branch().label()))
            .collect();
        format!("параллельно шаги {} — из 5", labels.join(" и "))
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
        self.follow_selection = false;
        true
    }

    pub fn select_next(&mut self) -> bool {
        if self.selected_step + 1 >= self.steps.len() {
            return false;
        }
        self.selected_step += 1;
        self.follow_selection = false;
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
    /// Отчёт сохранён, но одна из веток недоступна.
    pub partial: bool,
    pub message: String,
    pub file: Option<String>,
    pub articles: usize,
    pub summarized: usize,
    pub repositories: usize,
    pub issues: usize,
    pub warnings: Vec<String>,
}

impl PipelineOutcome {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            cancelled: false,
            partial: false,
            message: message.into(),
            file: None,
            articles: 0,
            summarized: 0,
            repositories: 0,
            issues: 0,
            warnings: Vec::new(),
        }
    }

    fn cancelled(message: impl Into<String>) -> Self {
        Self {
            cancelled: true,
            ..Self::failed(message)
        }
    }
}

/// Приёмник событий. Один экземпляр используется обеими параллельными
/// ветками, поэтому трейт обязан быть `Send + Sync`. `agent_event` получает
/// номер шага: только так запросы двух веток попадают в `2 API` с правильной
/// подписью.
pub trait PipelineSink: Send + Sync {
    fn pipeline_event(&self, event: PipelineEvent);
    fn agent_event(&self, step: usize, event: AgentEvent);
}

/// Минимальный интерфейс хода агента. Продакшен-реализация вызывает
/// `Agent::run`, а тесты подставляют заранее заданные `TurnResult`.
/// `Send + Sync` нужны, чтобы две ветки работали в отдельных потоках.
pub trait PipelineAgent: Send + Sync {
    fn has_tool(&self, name: &str) -> bool;

    /// Имя, под которым инструмент реально доступен модели. В обычном случае
    /// совпадает с исходным; при конфликте имён на разных серверах может быть
    /// квалифицировано (`github__list_issues`).
    fn resolve_tool(&self, name: &str) -> Option<String> {
        self.has_tool(name).then(|| name.to_string())
    }

    fn run(&self, prompt: &str, on_event: &mut dyn FnMut(AgentEvent))
    -> Result<TurnResult, String>;
}

#[derive(Debug)]
enum BranchError {
    Cancelled(String),
    Failed(String),
}

impl BranchError {
    fn is_cancelled(&self) -> bool {
        matches!(self, BranchError::Cancelled(_))
    }

    fn message(&self) -> &str {
        match self {
            BranchError::Cancelled(message) | BranchError::Failed(message) => message,
        }
    }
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
        .filter(|message| {
            message.role == Role::Tool
                && message
                    .name
                    .as_deref()
                    .map(|name| {
                        name == tool || name.rsplit_once("__").map(|(_, base)| base) == Some(tool)
                    })
                    .unwrap_or(false)
        })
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

/// Репозиторий из ответа `search_repositories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub url: String,
    pub description: String,
    pub language: String,
    pub stars: u64,
}

impl Repository {
    pub fn label(&self) -> String {
        if self.full_name.is_empty() {
            format!("{}/{}", self.owner, self.name)
        } else {
            self.full_name.clone()
        }
    }
}

/// Issue репозитория. Pull request'ы из выдачи GitHub отфильтровываются.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueItem {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub url: String,
    pub updated_at: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoIssues {
    pub repository: Repository,
    pub issues: Vec<IssueItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GithubBundle {
    pub repositories: Vec<Repository>,
    pub issues: Vec<RepoIssues>,
}

impl GithubBundle {
    pub fn issue_count(&self) -> usize {
        self.issues.iter().map(|entry| entry.issues.len()).sum()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewsBundle {
    pub from: String,
    pub to: String,
    pub window: String,
    pub articles: Vec<Article>,
    pub summaries: Vec<String>,
}

/// Аргументы поиска новостей: экономика, русский язык, последние 24 часа.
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
/// новые доступные статьи.
pub fn search_arguments_latest() -> Value {
    json!({
        "query": PIPELINE_QUERY,
        "language": PIPELINE_LANGUAGE,
        "sort_by": "publishedAt",
        "page_size": PIPELINE_PAGE_SIZE,
    })
}

/// Последняя попытка: без фильтра языка.
pub fn search_arguments_any_language() -> Value {
    json!({
        "query": PIPELINE_QUERY_EN,
        "sort_by": "publishedAt",
        "page_size": PIPELINE_PAGE_SIZE,
    })
}

/// Номер страницы GitHub-поиска. Время запуска даёт разный набор при каждом
/// прогоне, но остаётся детерминированным в тестах с фиксированным `now`.
pub fn repository_page(now: DateTime<Local>) -> u32 {
    let millis = now.timestamp_millis().unsigned_abs();
    (millis % REPOSITORY_PAGE_MAX as u64) as u32 + 1
}

pub fn repositories_arguments(now: DateTime<Local>) -> Value {
    repositories_arguments_for_page(repository_page(now))
}

pub fn repositories_arguments_for_page(page: u32) -> Value {
    json!({
        "query": REPOSITORY_QUERY,
        "page": page.clamp(1, REPOSITORY_PAGE_MAX),
        "perPage": PIPELINE_REPO_COUNT,
    })
}

/// Аргументы `list_issues`: три самых свежих обновлённых issue.
pub fn issues_arguments(repository: &Repository) -> Value {
    json!({
        "owner": repository.owner,
        "repo": repository.name,
        "state": "open",
        "sort": "updated",
        "direction": "desc",
        "per_page": PIPELINE_ISSUES_FETCH,
    })
}

/// Имя итогового файла в scheduler-results.
pub fn result_file_name(now: DateTime<Local>) -> String {
    format!("orchestration-{}.md", now.format("%Y-%m-%d_%H-%M-%S"))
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

/// Разбирает ответ `search_repositories` (объект с `items` или готовый массив).
pub fn parse_repositories(values: &[Value]) -> Vec<Repository> {
    let mut repositories = Vec::new();
    for value in values {
        let items = value
            .get("items")
            .and_then(Value::as_array)
            .or_else(|| value.as_array());
        let Some(items) = items else { continue };
        for item in items {
            if let Some(repository) = repository_from_value(item) {
                repositories.push(repository);
            }
        }
    }
    dedupe_repositories(repositories)
}

fn repository_from_value(value: &Value) -> Option<Repository> {
    let full_name = text_field(value, "full_name");
    let owner = value
        .get("owner")
        .and_then(|owner| owner.get("login"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let name = text_field(value, "name");
    if full_name.is_empty() && (owner.is_empty() || name.is_empty()) {
        return None;
    }
    let (owner, name) = if owner.is_empty() || name.is_empty() {
        full_name
            .split_once('/')
            .map(|(owner, name)| (owner.to_string(), name.to_string()))
            .unwrap_or((owner, name))
    } else {
        (owner, name)
    };
    Some(Repository {
        owner,
        name,
        full_name: if full_name.is_empty() {
            String::new()
        } else {
            full_name
        },
        url: text_field(value, "html_url"),
        description: text_field(value, "description"),
        language: text_field(value, "language"),
        stars: value
            .get("stargazers_count")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    })
}

fn dedupe_repositories(repositories: Vec<Repository>) -> Vec<Repository> {
    let mut seen = std::collections::HashSet::new();
    repositories
        .into_iter()
        .filter(|repository| {
            let key = if repository.full_name.is_empty() {
                format!("{}/{}", repository.owner, repository.name)
            } else {
                repository.full_name.clone()
            };
            seen.insert(key)
        })
        .collect()
}

/// Разбирает ответ `list_issues` и оставляет не больше `limit` настоящих
/// issue (pull request'ы пропускаются).
pub fn parse_issues(values: &[Value], limit: usize) -> Vec<IssueItem> {
    let mut issues = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in values {
        let items = value
            .get("issues")
            .and_then(Value::as_array)
            .or_else(|| value.get("items").and_then(Value::as_array))
            .or_else(|| value.as_array());
        let Some(items) = items else { continue };
        for item in items {
            if item.get("pull_request").is_some() {
                continue;
            }
            let number = item.get("number").and_then(Value::as_u64).unwrap_or(0);
            if number == 0 || !seen.insert(number) {
                continue;
            }
            issues.push(IssueItem {
                number,
                title: text_field(item, "title"),
                state: text_field(item, "state"),
                url: text_field(item, "html_url"),
                updated_at: text_field(item, "updated_at"),
                author: item
                    .get("user")
                    .and_then(|user| user.get("login"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            });
            if issues.len() >= limit {
                return issues;
            }
        }
    }
    issues
}

/// Собирает итоговый Markdown. Недоступная ветка сохраняется как явная
/// пометка с причиной, а не как выдуманные данные.
pub fn build_markdown(
    now: DateTime<Local>,
    github: Option<&GithubBundle>,
    news: Option<&NewsBundle>,
    warnings: &[String],
) -> String {
    let mut text = String::new();
    text.push_str("# Orchestration MCP — репозитории, issue и новости\n\n");
    text.push_str(&format!("- Запуск: {}\n", now.format("%Y-%m-%d %H:%M:%S")));
    text.push_str(
        "- Ветка GitHub: `search_repositories` → `list_issues` (3 issue на репозиторий)\n",
    );
    text.push_str("- Ветка новостей: `news_search` → `news_summarize`\n");
    text.push_str("- Сохранение: `results_save`\n");
    if let Some(news) = news {
        text.push_str(&format!(
            "- Период новостей: {} — {} ({})\n",
            news.from, news.to, news.window
        ));
    }
    text.push_str(&format!(
        "- Репозиториев: {} · issue: {} · новостей: {}\n",
        github.map(|bundle| bundle.repositories.len()).unwrap_or(0),
        github.map(GithubBundle::issue_count).unwrap_or(0),
        news.map(|bundle| bundle.summaries.len()).unwrap_or(0),
    ));
    if warnings.is_empty() {
        text.push_str("- Ветки: GitHub и новости собраны полностью\n");
    } else {
        text.push_str(&format!("- Предупреждения: {}\n", warnings.join("; ")));
    }
    text.push('\n');

    text.push_str("## Ветка GitHub\n\n");
    match github {
        Some(bundle) => {
            for (index, entry) in bundle.issues.iter().enumerate() {
                let repository = &entry.repository;
                text.push_str(&format!("### {}. {}\n\n", index + 1, repository.label()));
                if !repository.description.is_empty() {
                    text.push_str(&format!("{}\n\n", repository.description));
                }
                if !repository.url.is_empty() {
                    text.push_str(&format!("- Ссылка: {}\n", repository.url));
                }
                if !repository.language.is_empty() || repository.stars > 0 {
                    text.push_str(&format!(
                        "- Язык: {} · звёзд: {}\n",
                        if repository.language.is_empty() {
                            "—"
                        } else {
                            &repository.language
                        },
                        repository.stars
                    ));
                }
                if entry.issues.is_empty() {
                    text.push_str("\n**Issue:** не найдено открытых issue\n\n");
                } else {
                    text.push_str("\n**Issue:**\n\n");
                    for issue in &entry.issues {
                        text.push_str(&format!(
                            "- #{} {} · {} · обновлён {} · {}\n",
                            issue.number,
                            issue.title,
                            if issue.state.is_empty() {
                                "—"
                            } else {
                                &issue.state
                            },
                            if issue.updated_at.is_empty() {
                                "—"
                            } else {
                                &issue.updated_at
                            },
                            issue.url
                        ));
                    }
                    text.push('\n');
                }
            }
        }
        None => {
            text.push_str(
                "**Недоступно.** Ветка GitHub не собрана. \
                 Причина указана в предупреждениях выше.\n\n",
            );
        }
    }

    text.push_str("## Ветка новостей\n\n");
    match news {
        Some(bundle) => {
            for (index, (article, summary)) in bundle
                .articles
                .iter()
                .zip(bundle.summaries.iter())
                .enumerate()
            {
                text.push_str(&format!("### {}. {}\n\n", index + 1, article.title));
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
        }
        None => {
            text.push_str(
                "**Недоступно.** Ветка новостей не собрана. \
                 Причина указана в предупреждениях выше.\n\n",
            );
        }
    }

    text
}

/// Выполняет пайплайн: две ветки параллельно, затем общее сохранение.
pub fn run_pipeline(
    agent: &dyn PipelineAgent,
    control: &PipelineControl,
    now: DateTime<Local>,
    sink: &dyn PipelineSink,
) -> PipelineOutcome {
    let (github, news) = std::thread::scope(|scope| {
        let github = scope.spawn(|| run_github_branch(agent, control, now, sink));
        let news = scope.spawn(|| run_news_branch(agent, control, now, sink));
        (github.join(), news.join())
    });

    let github = match github {
        Ok(result) => result,
        Err(_) => Err(BranchError::Failed(
            "поток ветки GitHub завершился паникой".into(),
        )),
    };
    let news = match news {
        Ok(result) => result,
        Err(_) => Err(BranchError::Failed(
            "поток ветки новостей завершился паникой".into(),
        )),
    };

    if github.as_ref().err().is_some_and(BranchError::is_cancelled)
        || news.as_ref().err().is_some_and(BranchError::is_cancelled)
    {
        let message = "пайплайн отменён: обе ветки остановлены пользователем".to_string();
        let outcome = PipelineOutcome::cancelled(message);
        sink.pipeline_event(PipelineEvent::Finished(outcome.clone()));
        return outcome;
    }

    let mut warnings = Vec::new();
    let github_bundle = match github {
        Ok(bundle) => Some(bundle),
        Err(error) => {
            warnings.push(format!("ветка GitHub недоступна: {}", error.message()));
            None
        }
    };
    let news_bundle = match news {
        Ok(bundle) => Some(bundle),
        Err(error) => {
            warnings.push(format!("ветка новостей недоступна: {}", error.message()));
            None
        }
    };

    if github_bundle.is_none() && news_bundle.is_none() {
        let message = format!(
            "обе ветки остановлены: {}. Отчёт не сохранён",
            warnings.join("; ")
        );
        let outcome = PipelineOutcome::failed(message);
        sink.pipeline_event(PipelineEvent::Finished(outcome.clone()));
        return outcome;
    }

    run_save_step(
        agent,
        control,
        now,
        sink,
        github_bundle,
        news_bundle,
        warnings,
    )
}

fn run_github_branch(
    agent: &dyn PipelineAgent,
    control: &PipelineControl,
    now: DateTime<Local>,
    sink: &dyn PipelineSink,
) -> Result<GithubBundle, BranchError> {
    if let Err(error) = control.wait() {
        return Err(BranchError::Cancelled(error));
    }
    let arguments = repositories_arguments(now);
    sink.pipeline_event(PipelineEvent::StepStarted {
        index: StepKind::Repositories.index(),
        detail: format!(
            "{REPOS_TOOL} · {} · страница {} · {} репозиториев",
            REPOSITORY_QUERY, arguments["page"], PIPELINE_REPO_COUNT
        ),
    });
    let Some(tool) = agent.resolve_tool(REPOS_TOOL) else {
        return Err(fail_step(
            sink,
            StepKind::Repositories.index(),
            format!(
                "MCP-инструмент «{REPOS_TOOL}» недоступен: подключите сервер github \
                 на вкладке 3 MCP"
            ),
        ));
    };
    let turn = run_agent(
        agent,
        StepKind::Repositories.index(),
        &repositories_prompt(&tool, &arguments),
        sink,
    )
    .map_err(|error| fail_step(sink, StepKind::Repositories.index(), error))?;
    log_agent_reply(&turn, StepKind::Repositories.index(), sink);
    let values = tool_values(&turn, REPOS_TOOL)
        .map_err(|error| fail_step(sink, StepKind::Repositories.index(), error))?;
    let mut repositories = parse_repositories(&values);
    repositories.truncate(PIPELINE_REPO_COUNT);
    if repositories.is_empty() {
        return Err(fail_step(
            sink,
            StepKind::Repositories.index(),
            "search_repositories вернул пустой список — шаг 2 не запускается".into(),
        ));
    }
    for repository in &repositories {
        sink.pipeline_event(PipelineEvent::StepLog {
            index: StepKind::Repositories.index(),
            line: format!(
                "{} · {} · звёзд {}",
                repository.label(),
                if repository.language.is_empty() {
                    "язык не указан"
                } else {
                    &repository.language
                },
                repository.stars
            ),
        });
    }
    sink.pipeline_event(PipelineEvent::StepFinished {
        index: StepKind::Repositories.index(),
        ok: true,
        detail: format!("найдено репозиториев: {}", repositories.len()),
        error: None,
    });

    if let Err(error) = control.wait() {
        return Err(BranchError::Cancelled(error));
    }
    sink.pipeline_event(PipelineEvent::StepStarted {
        index: StepKind::Issues.index(),
        detail: format!(
            "{ISSUES_TOOL} · репозиториев: {} · по {} issue",
            repositories.len(),
            PIPELINE_ISSUES_PER_REPO
        ),
    });
    let Some(tool) = agent.resolve_tool(ISSUES_TOOL) else {
        return Err(fail_step(
            sink,
            StepKind::Issues.index(),
            format!(
                "MCP-инструмент «{ISSUES_TOOL}» недоступен: подключите сервер github \
                 на вкладке 3 MCP"
            ),
        ));
    };
    let mut entries = Vec::with_capacity(repositories.len());
    for (index, repository) in repositories.iter().enumerate() {
        if let Err(error) = control.wait() {
            mark_stopped(sink, StepKind::Issues.index(), &error, true);
            return Err(BranchError::Cancelled(error));
        }
        sink.pipeline_event(PipelineEvent::StepLog {
            index: StepKind::Issues.index(),
            line: format!(
                "[{}/{}] {}",
                index + 1,
                repositories.len(),
                repository.label()
            ),
        });
        let arguments = issues_arguments(repository);
        let turn = match run_agent(
            agent,
            StepKind::Issues.index(),
            &issues_prompt(&tool, repository, &arguments),
            sink,
        ) {
            Ok(turn) => turn,
            Err(error) => {
                return Err(fail_step(sink, StepKind::Issues.index(), error));
            }
        };
        log_agent_reply(&turn, StepKind::Issues.index(), sink);
        let values = match tool_values(&turn, ISSUES_TOOL) {
            Ok(values) => values,
            Err(error) => {
                return Err(fail_step(
                    sink,
                    StepKind::Issues.index(),
                    format!("{}: {error}", repository.label()),
                ));
            }
        };
        let issues = parse_issues(&values, PIPELINE_ISSUES_PER_REPO);
        if issues.is_empty() {
            sink.pipeline_event(PipelineEvent::StepLog {
                index: StepKind::Issues.index(),
                line: "  открытых issue не найдено".into(),
            });
        } else {
            for issue in &issues {
                sink.pipeline_event(PipelineEvent::StepLog {
                    index: StepKind::Issues.index(),
                    line: format!("  #{:} {}", issue.number, issue.title),
                });
            }
        }
        entries.push(RepoIssues {
            repository: repository.clone(),
            issues,
        });
    }
    sink.pipeline_event(PipelineEvent::StepFinished {
        index: StepKind::Issues.index(),
        ok: true,
        detail: format!(
            "issue собраны: {} у {} репозиториев",
            entries
                .iter()
                .map(|entry| entry.issues.len())
                .sum::<usize>(),
            entries.len()
        ),
        error: None,
    });
    Ok(GithubBundle {
        repositories,
        issues: entries,
    })
}

fn run_news_branch(
    agent: &dyn PipelineAgent,
    control: &PipelineControl,
    now: DateTime<Local>,
    sink: &dyn PipelineSink,
) -> Result<NewsBundle, BranchError> {
    if let Err(error) = control.wait() {
        return Err(BranchError::Cancelled(error));
    }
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

    sink.pipeline_event(PipelineEvent::StepStarted {
        index: StepKind::NewsSearch.index(),
        detail: format!("{SEARCH_TOOL} · {} · {} — {}", PIPELINE_QUERY, from, to),
    });
    let Some(search_tool) = agent.resolve_tool(SEARCH_TOOL) else {
        return Err(fail_step(
            sink,
            StepKind::NewsSearch.index(),
            format!(
                "MCP-инструмент «{SEARCH_TOOL}» недоступен: подключите сервер news \
                 на вкладке 3 MCP"
            ),
        ));
    };

    let mut articles = Vec::new();
    let mut attempts: Vec<String> = Vec::new();
    for (arguments, label) in windows {
        if let Err(error) = control.wait() {
            mark_stopped(sink, StepKind::NewsSearch.index(), &error, true);
            return Err(BranchError::Cancelled(error));
        }
        let turn = match run_agent(
            agent,
            StepKind::NewsSearch.index(),
            &search_prompt(&search_tool, &arguments),
            sink,
        ) {
            Ok(turn) => turn,
            Err(error) => {
                return Err(fail_step(sink, StepKind::NewsSearch.index(), error));
            }
        };
        log_agent_reply(&turn, StepKind::NewsSearch.index(), sink);
        let values = match tool_values(&turn, SEARCH_TOOL) {
            Ok(values) => values,
            Err(error) => {
                return Err(fail_step(sink, StepKind::NewsSearch.index(), error));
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
            sink.pipeline_event(PipelineEvent::StepLog {
                index: StepKind::NewsSearch.index(),
                line: format!("окно «{label}»: пусто (total_results={total})"),
            });
        } else {
            from = arguments["from"]
                .as_str()
                .unwrap_or("последние доступные NewsAPI")
                .to_string();
            to = arguments["to"].as_str().unwrap_or("—").to_string();
            used_window = label;
            sink.pipeline_event(PipelineEvent::StepLog {
                index: StepKind::NewsSearch.index(),
                line: format!("окно «{label}»: найдено {}", parsed.len()),
            });
            articles = parsed;
            break;
        }
    }
    if articles.is_empty() {
        return Err(fail_step(
            sink,
            StepKind::NewsSearch.index(),
            format!(
                "поиск вернул пустой список новостей — шаг 4 (саммари) не запускается. \
                 Проверены окна: {}",
                attempts.join("; ")
            ),
        ));
    }
    for article in &articles {
        sink.pipeline_event(PipelineEvent::StepLog {
            index: StepKind::NewsSearch.index(),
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
    sink.pipeline_event(PipelineEvent::StepFinished {
        index: StepKind::NewsSearch.index(),
        ok: true,
        detail: format!("найдено новостей: {} · окно: {used_window}", articles.len()),
        error: None,
    });

    if let Err(error) = control.wait() {
        return Err(BranchError::Cancelled(error));
    }
    sink.pipeline_event(PipelineEvent::StepStarted {
        index: StepKind::NewsSummarize.index(),
        detail: format!("{SUMMARIZE_TOOL} · статей: {}", articles.len()),
    });
    let Some(summarize_tool) = agent.resolve_tool(SUMMARIZE_TOOL) else {
        return Err(fail_step(
            sink,
            StepKind::NewsSummarize.index(),
            format!(
                "MCP-инструмент «{SUMMARIZE_TOOL}» недоступен: подключите сервер news \
                 на вкладке 3 MCP"
            ),
        ));
    };
    let mut summaries = Vec::with_capacity(articles.len());
    for (index, article) in articles.iter().enumerate() {
        if let Err(error) = control.wait() {
            mark_stopped(sink, StepKind::NewsSummarize.index(), &error, true);
            return Err(BranchError::Cancelled(error));
        }
        let title = if article.title.is_empty() {
            format!("статья {}", index + 1)
        } else {
            article.title.clone()
        };
        sink.pipeline_event(PipelineEvent::StepLog {
            index: StepKind::NewsSummarize.index(),
            line: format!("[{}/{}] {}", index + 1, articles.len(), title),
        });
        if !article.has_text() {
            return Err(fail_step(
                sink,
                StepKind::NewsSummarize.index(),
                format!(
                    "статья {}/{} «{}» не содержит текста для саммари",
                    index + 1,
                    articles.len(),
                    title
                ),
            ));
        }
        let turn = match run_agent(
            agent,
            StepKind::NewsSummarize.index(),
            &summarize_prompt(&summarize_tool, article),
            sink,
        ) {
            Ok(turn) => turn,
            Err(error) => {
                return Err(fail_step(sink, StepKind::NewsSummarize.index(), error));
            }
        };
        log_agent_reply(&turn, StepKind::NewsSummarize.index(), sink);
        let value = match tool_values(&turn, SUMMARIZE_TOOL) {
            Ok(mut values) => values.pop().unwrap_or(Value::Null),
            Err(error) => {
                return Err(fail_step(
                    sink,
                    StepKind::NewsSummarize.index(),
                    format!(
                        "саммари статьи {}/{} «{}» не получено: {error}",
                        index + 1,
                        articles.len(),
                        title
                    ),
                ));
            }
        };
        match summary_from_value(&value) {
            Ok(summary) => {
                sink.pipeline_event(PipelineEvent::StepLog {
                    index: StepKind::NewsSummarize.index(),
                    line: format!("  саммари: {summary}"),
                });
                summaries.push(summary);
            }
            Err(error) => {
                return Err(fail_step(
                    sink,
                    StepKind::NewsSummarize.index(),
                    format!(
                        "саммари статьи {}/{} «{}» не получено: {error}",
                        index + 1,
                        articles.len(),
                        title
                    ),
                ));
            }
        }
    }
    sink.pipeline_event(PipelineEvent::StepFinished {
        index: StepKind::NewsSummarize.index(),
        ok: true,
        detail: format!("саммари готовы: {}/{}", summaries.len(), articles.len()),
        error: None,
    });
    Ok(NewsBundle {
        from,
        to,
        window: used_window.to_string(),
        articles,
        summaries,
    })
}

fn run_save_step(
    agent: &dyn PipelineAgent,
    control: &PipelineControl,
    now: DateTime<Local>,
    sink: &dyn PipelineSink,
    github: Option<GithubBundle>,
    news: Option<NewsBundle>,
    warnings: Vec<String>,
) -> PipelineOutcome {
    let index = StepKind::Save.index();
    if let Err(error) = control.wait() {
        let outcome = PipelineOutcome::cancelled(format!("пайплайн отменён на шаге 5: {error}"));
        sink.pipeline_event(PipelineEvent::Finished(outcome.clone()));
        return outcome;
    }
    let file_name = result_file_name(now);
    let markdown = build_markdown(now, github.as_ref(), news.as_ref(), &warnings);
    sink.pipeline_event(PipelineEvent::StepStarted {
        index,
        detail: format!("{SAVE_TOOL} · {file_name} · {} байт", markdown.len()),
    });
    if !agent.has_tool(SAVE_TOOL) {
        let error = format!(
            "MCP-инструмент «{SAVE_TOOL}» недоступен: подключите сервер results \
             на вкладке 3 MCP"
        );
        return finish_failed(sink, &warnings, github.as_ref(), news.as_ref(), error);
    }
    let Some(tool) = agent.resolve_tool(SAVE_TOOL) else {
        let error = format!(
            "MCP-инструмент «{SAVE_TOOL}» недоступен: подключите сервер results \
             на вкладке 3 MCP"
        );
        return finish_failed(sink, &warnings, github.as_ref(), news.as_ref(), error);
    };
    let save_arguments = json!({"name": file_name, "content": markdown, "overwrite": false});
    let turn = match run_agent(agent, index, &save_prompt(&tool, &save_arguments), sink) {
        Ok(turn) => turn,
        Err(error) => {
            return finish_failed(sink, &warnings, github.as_ref(), news.as_ref(), error);
        }
    };
    log_agent_reply(&turn, index, sink);
    let save_result = match tool_values(&turn, SAVE_TOOL) {
        Ok(mut values) => values.pop().unwrap_or(Value::Null),
        Err(error) => {
            return finish_failed(sink, &warnings, github.as_ref(), news.as_ref(), error);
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
        return finish_failed(
            sink,
            &warnings,
            github.as_ref(),
            news.as_ref(),
            format!(
                "results_save вернул пустой результат (имя «{saved_name}», байт {saved_bytes}) — \
                 файл не считается сохранённым"
            ),
        );
    }
    sink.pipeline_event(PipelineEvent::StepLog {
        index,
        line: format!("сохранено: {saved_name} · {saved_bytes} байт"),
    });
    sink.pipeline_event(PipelineEvent::StepFinished {
        index,
        ok: true,
        detail: format!("файл сохранён: {saved_name} ({saved_bytes} байт)"),
        error: None,
    });

    let repositories = github.as_ref().map(|b| b.repositories.len()).unwrap_or(0);
    let issues = github.as_ref().map(GithubBundle::issue_count).unwrap_or(0);
    let articles = news.as_ref().map(|b| b.articles.len()).unwrap_or(0);
    let summarized = news.as_ref().map(|b| b.summaries.len()).unwrap_or(0);
    let partial = !warnings.is_empty();
    let message = if partial {
        format!(
            "пайплайн завершён с предупреждением: отчёт {saved_name} сохранён \
             (репозиториев {repositories}, issue {issues}, новостей {summarized}/{articles}); {}",
            warnings.join("; ")
        )
    } else {
        format!(
            "пайплайн завершён: {repositories} репозиториев, {issues} issue и \
             {summarized}/{articles} новостей сохранены в {saved_name}"
        )
    };
    let outcome = PipelineOutcome {
        ok: true,
        cancelled: false,
        partial,
        message,
        file: Some(saved_name),
        articles,
        summarized,
        repositories,
        issues,
        warnings,
    };
    sink.pipeline_event(PipelineEvent::Finished(outcome.clone()));
    outcome
}

fn finish_failed(
    sink: &dyn PipelineSink,
    warnings: &[String],
    github: Option<&GithubBundle>,
    news: Option<&NewsBundle>,
    error: String,
) -> PipelineOutcome {
    let index = StepKind::Save.index();
    sink.pipeline_event(PipelineEvent::StepFinished {
        index,
        ok: false,
        detail: "шаг 5 остановлен".into(),
        error: Some(error.clone()),
    });
    let mut outcome = PipelineOutcome::failed(format!(
        "остановка на шаге 5 (сохранение общего отчёта): {error}"
    ));
    outcome.repositories = github.map(|bundle| bundle.repositories.len()).unwrap_or(0);
    outcome.issues = github.map(GithubBundle::issue_count).unwrap_or(0);
    outcome.articles = news.map(|bundle| bundle.articles.len()).unwrap_or(0);
    outcome.summarized = news.map(|bundle| bundle.summaries.len()).unwrap_or(0);
    outcome.warnings = warnings.to_vec();
    sink.pipeline_event(PipelineEvent::Finished(outcome.clone()));
    outcome
}

fn run_agent(
    agent: &dyn PipelineAgent,
    step: usize,
    prompt: &str,
    sink: &dyn PipelineSink,
) -> Result<TurnResult, String> {
    let mut on_event = |event: AgentEvent| sink.agent_event(step, event);
    agent
        .run(prompt, &mut on_event)
        .map_err(|error| format!("LLM не выполнил шаг {}: {error}", step + 1))
}

fn fail_step(sink: &dyn PipelineSink, index: usize, message: String) -> BranchError {
    mark_stopped(sink, index, &message, false);
    BranchError::Failed(message)
}

fn mark_stopped(sink: &dyn PipelineSink, index: usize, message: &str, cancelled: bool) {
    sink.pipeline_event(PipelineEvent::StepFinished {
        index,
        ok: false,
        detail: if cancelled {
            format!("шаг {} отменён", index + 1)
        } else {
            format!("шаг {} остановлен", index + 1)
        },
        error: Some(message.to_string()),
    });
}

fn repositories_prompt(tool: &str, arguments: &Value) -> String {
    tool_prompt(
        StepKind::Repositories.index() + 1,
        tool,
        arguments,
        "Найди 10 репозиториев GitHub. Страница выбрана псевдослучайно, \
         поэтому набор меняется от запуска к запуску.",
    )
}

fn issues_prompt(tool: &str, repository: &Repository, arguments: &Value) -> String {
    tool_prompt(
        StepKind::Issues.index() + 1,
        tool,
        arguments,
        &format!(
            "Для репозитория {} запроси три самых актуальных открытых issue.",
            repository.label()
        ),
    )
}

fn search_prompt(tool: &str, arguments: &Value) -> String {
    tool_prompt(
        StepKind::NewsSearch.index() + 1,
        tool,
        arguments,
        "Найди новости по экономике мира за указанный период.",
    )
}

fn summarize_prompt(tool: &str, article: &Article) -> String {
    tool_prompt(
        StepKind::NewsSummarize.index() + 1,
        tool,
        &summarize_arguments(article),
        "Сделай краткое саммари одной новости.",
    )
}

fn save_prompt(tool: &str, arguments: &Value) -> String {
    tool_prompt(
        StepKind::Save.index() + 1,
        tool,
        arguments,
        "Сохрани общий отчёт: репозитории с issue и саммари новостей.",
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

fn log_agent_reply(turn: &TurnResult, index: usize, sink: &dyn PipelineSink) {
    let text = turn.final_text.trim();
    if !text.is_empty() {
        sink.pipeline_event(PipelineEvent::StepLog {
            index,
            line: format!("ответ модели: {}", truncate_chars(text, 240)),
        });
    }
    sink.pipeline_event(PipelineEvent::StepLog {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use chrono::TimeZone;

    use crate::domain::{ChatMessage, ToolCall, Usage};

    #[derive(Default)]
    struct CollectSink {
        events: Mutex<Vec<PipelineEvent>>,
        agent_events: Mutex<Vec<(usize, AgentEvent)>>,
    }

    impl CollectSink {
        fn events(&self) -> Vec<PipelineEvent> {
            self.events.lock().unwrap().clone()
        }

        fn agent_steps(&self) -> Vec<usize> {
            self.agent_events
                .lock()
                .unwrap()
                .iter()
                .map(|(step, _)| *step)
                .collect()
        }
    }

    impl PipelineSink for CollectSink {
        fn pipeline_event(&self, event: PipelineEvent) {
            self.events.lock().unwrap().push(event);
        }

        fn agent_event(&self, step: usize, event: AgentEvent) {
            self.agent_events.lock().unwrap().push((step, event));
        }
    }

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

    fn search_value(articles: Value, total: u64) -> Value {
        json!({
            "status": "ok",
            "total_results": total,
            "articles": articles,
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

    fn repositories_value(count: usize) -> Value {
        let items: Vec<Value> = (1..=count)
            .map(|index| {
                json!({
                    "full_name": format!("owner{index}/repo{index}"),
                    "name": format!("repo{index}"),
                    "owner": {"login": format!("owner{index}")},
                    "html_url": format!("https://github.com/owner{index}/repo{index}"),
                    "description": format!("Репозиторий {index}"),
                    "language": "Rust",
                    "stargazers_count": 1000 + index,
                })
            })
            .collect();
        json!({"total_count": count, "incomplete_results": false, "items": items})
    }

    fn issues_value(label: &str) -> Value {
        json!([
            {
                "number": 1,
                "title": format!("{label}: первая"),
                "state": "open",
                "html_url": format!("https://github.com/{label}/issues/1"),
                "updated_at": "2026-11-30T10:00:00Z",
                "user": {"login": "alice"},
            },
            {
                "number": 2,
                "title": format!("{label}: вторая"),
                "state": "open",
                "html_url": format!("https://github.com/{label}/issues/2"),
                "updated_at": "2026-11-29T10:00:00Z",
                "user": {"login": "bob"},
            },
            {
                "number": 3,
                "title": format!("{label}: PR, не issue"),
                "state": "open",
                "html_url": format!("https://github.com/{label}/pull/3"),
                "updated_at": "2026-11-28T10:00:00Z",
                "pull_request": {"url": "https://api.github.com/pulls/3"},
                "user": {"login": "carol"},
            },
            {
                "number": 4,
                "title": format!("{label}: третья"),
                "state": "open",
                "html_url": format!("https://github.com/{label}/issues/4"),
                "updated_at": "2026-11-27T10:00:00Z",
                "user": {"login": "dave"},
            },
        ])
    }

    struct ScriptedAgent {
        has: Vec<&'static str>,
        /// Очередь ответов на каждый инструмент. Ветки работают параллельно,
        /// поэтому общий FIFO перемешал бы вызовы GitHub и новостей.
        runs: Mutex<std::collections::HashMap<String, VecDeque<Result<TurnResult, String>>>>,
        prompts: Mutex<Vec<String>>,
    }

    impl ScriptedAgent {
        fn new(
            has: Vec<&'static str>,
            runs: Vec<(&'static str, Result<TurnResult, String>)>,
        ) -> Self {
            let mut queues: std::collections::HashMap<
                String,
                VecDeque<Result<TurnResult, String>>,
            > = std::collections::HashMap::new();
            for (tool, result) in runs {
                queues
                    .entry(tool.to_string())
                    .or_default()
                    .push_back(result);
            }
            Self {
                has,
                runs: Mutex::new(queues),
                prompts: Mutex::new(Vec::new()),
            }
        }

        /// Сценарий успешного прогона: 1 репозиторий, 2 новости.
        fn success() -> Self {
            Self::new(
                vec![
                    REPOS_TOOL,
                    ISSUES_TOOL,
                    SEARCH_TOOL,
                    SUMMARIZE_TOOL,
                    SAVE_TOOL,
                ],
                vec![
                    (
                        REPOS_TOOL,
                        Ok(tool_turn(
                            REPOS_TOOL,
                            repositories_arguments(at()),
                            repositories_value(1),
                        )),
                    ),
                    (
                        ISSUES_TOOL,
                        Ok(tool_turn(
                            ISSUES_TOOL,
                            json!({"owner": "owner1", "repo": "repo1"}),
                            issues_value("owner1/repo1"),
                        )),
                    ),
                    (
                        SEARCH_TOOL,
                        Ok(tool_turn(
                            SEARCH_TOOL,
                            search_arguments(at()),
                            search_value(success_articles(), 2),
                        )),
                    ),
                    (
                        SUMMARIZE_TOOL,
                        Ok(tool_turn(
                            SUMMARIZE_TOOL,
                            json!({"title": "ВВП вырос"}),
                            json!({"summary": "Экономика выросла на 3%."}),
                        )),
                    ),
                    (
                        SUMMARIZE_TOOL,
                        Ok(tool_turn(
                            SUMMARIZE_TOOL,
                            json!({"title": "Рынок вырос"}),
                            json!({"summary": "Индекс вырос на 2%."}),
                        )),
                    ),
                    (
                        SAVE_TOOL,
                        Ok(tool_turn(
                            SAVE_TOOL,
                            json!({"name": "orchestration-test.md"}),
                            json!({"name": "orchestration-test.md", "bytes": 321}),
                        )),
                    ),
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
            on_event: &mut dyn FnMut(AgentEvent),
        ) -> Result<TurnResult, String> {
            self.prompts.lock().unwrap().push(prompt.to_string());
            let tool = prompt
                .lines()
                .find_map(|line| line.strip_prefix("ИНСТРУМЕНТ: "))
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            on_event(AgentEvent::ToolCall {
                name: tool.clone(),
                source: crate::llm::ToolSource::Mcp,
                arguments: "{}".into(),
            });
            let mut runs = self.runs.lock().unwrap();
            runs.get_mut(&tool)
                .and_then(VecDeque::pop_front)
                .unwrap_or_else(|| Err(format!("нет сценария хода модели для «{tool}»")))
        }
    }

    fn run(agent: &ScriptedAgent) -> (PipelineOutcome, CollectSink) {
        let sink = CollectSink::default();
        let outcome = run_pipeline(agent, &PipelineControl::new(), at(), &sink);
        (outcome, sink)
    }

    #[test]
    fn success_runs_two_parallel_branches_then_saves() {
        let agent = ScriptedAgent::success();
        let (outcome, sink) = run(&agent);
        assert!(outcome.ok, "{outcome:?}");
        assert!(!outcome.partial);
        assert_eq!(outcome.repositories, 1);
        assert_eq!(outcome.issues, 3);
        assert_eq!(outcome.articles, 2);
        assert_eq!(outcome.summarized, 2);
        assert_eq!(agent.prompts().len(), 6);
        assert!(
            agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains("ИНСТРУМЕНТ: search_repositories"))
        );
        assert!(
            agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains("ИНСТРУМЕНТ: list_issues"))
        );
        assert!(
            agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains("ИНСТРУМЕНТ: news_search"))
        );
        assert!(
            agent
                .prompts()
                .iter()
                .any(|prompt| prompt.contains("ИНСТРУМЕНТ: news_summarize"))
        );
        let prompts = agent.prompts();
        let save_prompt = prompts
            .iter()
            .find(|prompt| prompt.contains("ИНСТРУМЕНТ: results_save"))
            .expect("сохранение");
        assert!(save_prompt.contains("owner1/repo1"));
        assert!(save_prompt.contains("Экономика выросла на 3%."));
        assert!(save_prompt.contains("Индекс вырос на 2%."));
        let finished = sink.events().into_iter().any(|event| {
            matches!(
                event,
                PipelineEvent::StepFinished {
                    index: 4,
                    ok: true,
                    ..
                }
            )
        });
        assert!(finished);
        let steps = sink.agent_steps();
        for expected in 0..5 {
            assert!(
                steps.contains(&expected),
                "события шага {expected} должны попасть в sink: {steps:?}"
            );
        }
    }

    #[test]
    fn github_unavailable_keeps_news_branch_and_saves_partial_report() {
        let agent = ScriptedAgent::new(
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-partial.md"}),
                        json!({"name": "orchestration-partial.md", "bytes": 200}),
                    )),
                ),
            ],
        );
        let (outcome, sink) = run(&agent);
        assert!(outcome.ok, "{outcome:?}");
        assert!(outcome.partial);
        assert_eq!(outcome.repositories, 0);
        assert_eq!(outcome.articles, 2);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains("GitHub"))
        );
        assert!(
            agent
                .prompts()
                .iter()
                .all(|prompt| !prompt.contains("ИНСТРУМЕНТ: results_save")
                    || prompt.contains("Недоступно"))
        );
        let prompts = agent.prompts();
        let save_prompt = prompts
            .iter()
            .find(|prompt| prompt.contains("ИНСТРУМЕНТ: results_save"))
            .expect("сохранение");
        assert!(save_prompt.contains("Недоступно"));
        assert!(save_prompt.contains("Экономика выросла на 3%."));
        let events = sink.events();
        assert!(events.iter().any(|event| matches!(
            event,
            PipelineEvent::StepFinished {
                index: 0,
                ok: false,
                ..
            }
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            PipelineEvent::StepFinished {
                index: 3,
                ok: true,
                ..
            }
        )));
    }

    #[test]
    fn both_branches_down_does_not_save_or_fabricate() {
        let agent = ScriptedAgent::new(Vec::new(), Vec::new());
        let (outcome, sink) = run(&agent);
        assert!(!outcome.ok);
        assert!(!outcome.cancelled);
        assert!(outcome.message.contains("обе ветки"));
        assert!(agent.prompts().is_empty());
        assert!(
            !sink
                .events()
                .iter()
                .any(|event| matches!(event, PipelineEvent::StepStarted { index: 4, .. }))
        );
    }

    #[test]
    fn empty_repositories_stops_github_branch_but_news_still_runs() {
        let agent = ScriptedAgent::new(
            vec![REPOS_TOOL, SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
            vec![
                (
                    REPOS_TOOL,
                    Ok(tool_turn(
                        REPOS_TOOL,
                        repositories_arguments(at()),
                        json!({"total_count": 0, "items": []}),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-empty-repos.md"}),
                        json!({"name": "orchestration-empty-repos.md", "bytes": 100}),
                    )),
                ),
            ],
        );
        let (outcome, sink) = run(&agent);
        assert!(outcome.ok);
        assert!(outcome.partial);
        assert_eq!(outcome.repositories, 0);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains("пустой список"))
        );
        assert!(
            !sink
                .events()
                .iter()
                .any(|event| matches!(event, PipelineEvent::StepStarted { index: 1, .. }))
        );
    }

    #[test]
    fn news_empty_stops_summary_but_github_still_saves() {
        let agent = ScriptedAgent::new(
            vec![REPOS_TOOL, ISSUES_TOOL, SEARCH_TOOL, SAVE_TOOL],
            vec![
                (
                    REPOS_TOOL,
                    Ok(tool_turn(
                        REPOS_TOOL,
                        repositories_arguments(at()),
                        repositories_value(1),
                    )),
                ),
                (
                    ISSUES_TOOL,
                    Ok(tool_turn(
                        ISSUES_TOOL,
                        json!({"owner": "owner1", "repo": "repo1"}),
                        issues_value("owner1/repo1"),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(json!([]), 0),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments_for_hours(at(), 48),
                        search_value(json!([]), 0),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments_latest(),
                        search_value(json!([]), 0),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments_any_language(),
                        search_value(json!([]), 0),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-empty-news.md"}),
                        json!({"name": "orchestration-empty-news.md", "bytes": 100}),
                    )),
                ),
            ],
        );
        let (outcome, sink) = run(&agent);
        assert!(outcome.ok);
        assert!(outcome.partial);
        assert_eq!(outcome.repositories, 1);
        assert_eq!(outcome.articles, 0);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains("пустой список новостей"))
        );
        assert!(
            !sink
                .events()
                .iter()
                .any(|event| matches!(event, PipelineEvent::StepStarted { index: 3, .. }))
        );
    }

    #[test]
    fn issues_error_stops_github_branch_before_news_finishes() {
        let agent = ScriptedAgent::new(
            vec![
                REPOS_TOOL,
                ISSUES_TOOL,
                SEARCH_TOOL,
                SUMMARIZE_TOOL,
                SAVE_TOOL,
            ],
            vec![
                (
                    REPOS_TOOL,
                    Ok(tool_turn(
                        REPOS_TOOL,
                        repositories_arguments(at()),
                        repositories_value(1),
                    )),
                ),
                (
                    ISSUES_TOOL,
                    Ok(tool_turn(
                        ISSUES_TOOL,
                        json!({"owner": "owner1", "repo": "repo1"}),
                        json!({"is_error": true, "error": "GitHub API недоступен"}),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-issues-error.md"}),
                        json!({"name": "orchestration-issues-error.md", "bytes": 100}),
                    )),
                ),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(outcome.ok);
        assert!(outcome.partial);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|warning| warning.contains("GitHub API недоступен"))
        );
    }

    #[test]
    fn model_without_tool_call_stops_both_branches() {
        let agent = ScriptedAgent::new(
            vec![
                REPOS_TOOL,
                ISSUES_TOOL,
                SEARCH_TOOL,
                SUMMARIZE_TOOL,
                SAVE_TOOL,
            ],
            vec![
                (REPOS_TOOL, Ok(text_turn("я не буду вызывать инструмент"))),
                (SEARCH_TOOL, Ok(text_turn("я не буду вызывать инструмент"))),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("обе ветки"));
        assert!(outcome.message.contains("не вызвала MCP-инструмент"));
    }

    #[test]
    fn save_error_reports_fifth_step_and_no_file() {
        let agent = ScriptedAgent::new(
            vec![
                REPOS_TOOL,
                ISSUES_TOOL,
                SEARCH_TOOL,
                SUMMARIZE_TOOL,
                SAVE_TOOL,
            ],
            vec![
                (
                    REPOS_TOOL,
                    Ok(tool_turn(
                        REPOS_TOOL,
                        repositories_arguments(at()),
                        repositories_value(1),
                    )),
                ),
                (
                    ISSUES_TOOL,
                    Ok(tool_turn(
                        ISSUES_TOOL,
                        json!({"owner": "owner1", "repo": "repo1"}),
                        issues_value("owner1/repo1"),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-test.md"}),
                        json!({"is_error": true, "error": "диск недоступен"}),
                    )),
                ),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("шаге 5"));
        assert!(outcome.message.contains("диск недоступен"));
        assert!(outcome.file.is_none());
    }

    #[test]
    fn empty_save_result_is_not_success() {
        let agent = ScriptedAgent::new(
            vec![
                REPOS_TOOL,
                ISSUES_TOOL,
                SEARCH_TOOL,
                SUMMARIZE_TOOL,
                SAVE_TOOL,
            ],
            vec![
                (
                    REPOS_TOOL,
                    Ok(tool_turn(
                        REPOS_TOOL,
                        repositories_arguments(at()),
                        repositories_value(1),
                    )),
                ),
                (
                    ISSUES_TOOL,
                    Ok(tool_turn(
                        ISSUES_TOOL,
                        json!({"owner": "owner1", "repo": "repo1"}),
                        issues_value("owner1/repo1"),
                    )),
                ),
                (
                    SEARCH_TOOL,
                    Ok(tool_turn(
                        SEARCH_TOOL,
                        search_arguments(at()),
                        search_value(success_articles(), 2),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "ВВП вырос"}),
                        json!({"summary": "Экономика выросла на 3%."}),
                    )),
                ),
                (
                    SUMMARIZE_TOOL,
                    Ok(tool_turn(
                        SUMMARIZE_TOOL,
                        json!({"title": "Рынок вырос"}),
                        json!({"summary": "Индекс вырос на 2%."}),
                    )),
                ),
                (
                    SAVE_TOOL,
                    Ok(tool_turn(
                        SAVE_TOOL,
                        json!({"name": "orchestration-test.md"}),
                        json!({"name": "", "bytes": 0}),
                    )),
                ),
            ],
        );
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("файл не считается сохранённым"));
    }

    #[test]
    fn missing_branch_tools_are_reported_without_model_calls() {
        let agent = ScriptedAgent::new(vec![SAVE_TOOL], Vec::new());
        let (outcome, _) = run(&agent);
        assert!(!outcome.ok);
        assert!(outcome.message.contains("news_search"));
        assert!(outcome.message.contains("search_repositories"));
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
            PipelineEvent::StepStarted {
                index: 2,
                detail: "новости".into(),
            },
            at(),
        );
        assert_eq!(state.running_steps, vec![0, 2]);
        assert!(state.message.contains("параллельно"));
        state.apply(
            PipelineEvent::StepFinished {
                index: 0,
                ok: true,
                detail: "найдено 1".into(),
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
        assert_eq!(state.progress(), "1 / 5");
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
    fn repository_arguments_use_random_bounded_page() {
        let value = repositories_arguments(at());
        assert_eq!(value["query"], REPOSITORY_QUERY);
        assert_eq!(value["perPage"], PIPELINE_REPO_COUNT);
        let page = value["page"].as_u64().unwrap();
        assert!((1..=REPOSITORY_PAGE_MAX as u64).contains(&page));
        assert_eq!(
            repositories_arguments_for_page(99)["page"],
            REPOSITORY_PAGE_MAX
        );
        assert_eq!(repositories_arguments_for_page(0)["page"], 1);
    }

    #[test]
    fn issues_arguments_request_three_latest_open_issues() {
        let repository = Repository {
            owner: "rust-lang".into(),
            name: "rust".into(),
            full_name: "rust-lang/rust".into(),
            url: String::new(),
            description: String::new(),
            language: String::new(),
            stars: 0,
        };
        let value = issues_arguments(&repository);
        assert_eq!(value["owner"], "rust-lang");
        assert_eq!(value["repo"], "rust");
        assert_eq!(value["state"], "open");
        assert_eq!(value["sort"], "updated");
        assert_eq!(value["direction"], "desc");
        assert_eq!(value["per_page"], PIPELINE_ISSUES_FETCH);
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
    fn repository_and_issue_parsers_filter_pull_requests() {
        let repositories = parse_repositories(&[repositories_value(2)]);
        assert_eq!(repositories.len(), 2);
        assert_eq!(repositories[0].label(), "owner1/repo1");
        let issues = parse_issues(&[issues_value("owner1/repo1")], 3);
        assert_eq!(issues.len(), 3);
        assert_eq!(issues[0].number, 1);
        assert_eq!(issues[2].number, 4);
        assert!(issues.iter().all(|issue| issue.number != 3));
    }

    #[test]
    fn step_for_tool_maps_five_pipeline_tools() {
        assert_eq!(step_for_tool(REPOS_TOOL), Some(0));
        assert_eq!(step_for_tool(ISSUES_TOOL), Some(1));
        assert_eq!(step_for_tool(SEARCH_TOOL), Some(2));
        assert_eq!(step_for_tool(SUMMARIZE_TOOL), Some(3));
        assert_eq!(step_for_tool(SAVE_TOOL), Some(4));
        assert_eq!(step_for_tool("github__list_issues"), Some(1));
        assert_eq!(step_for_tool("calculate"), None);
    }

    #[test]
    fn markdown_marks_unavailable_branch() {
        let news = NewsBundle {
            from: "a".into(),
            to: "b".into(),
            window: "окно".into(),
            articles: vec![Article {
                title: "Новость".into(),
                description: "Текст.".into(),
                content: String::new(),
                url: "https://example.com".into(),
                source: "Мок".into(),
                published_at: "2026-11-30T10:00:00Z".into(),
            }],
            summaries: vec!["Саммари.".into()],
        };
        let warnings = vec!["ветка GitHub недоступна: сервер не подключён".to_string()];
        let markdown = build_markdown(at(), None, Some(&news), &warnings);
        assert!(markdown.contains("Недоступно"));
        assert!(markdown.contains("ветка GitHub недоступна"));
        assert!(markdown.contains("Саммари."));
    }
}
