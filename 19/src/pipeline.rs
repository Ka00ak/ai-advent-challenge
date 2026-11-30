//! Автоматический пайплайн из MCP-инструментов.
//!
//! Три шага выполняются строго последовательно и только через MCP:
//!
//! 1. `news_search` — новости по экономике за последние сутки;
//! 2. `news_summarize` — саммари каждой найденной новости;
//! 3. `results_save` — все саммари в один Markdown-файл.
//!
//! Переход к следующему шагу возможен только при непустом результате
//! предыдущего. Любая ошибка или пустой ответ останавливают цепочку, а
//! состояние фиксирует номер шага и причину. Логика отделена от TUI и
//! MCP-транспорта: она работает через трейт [`ToolInvoker`], поэтому
//! сценарии сбоев проверяются unit-тестами без сети.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};

use crate::catalog::ToolCatalog;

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

/// Минимальный интерфейс вызова MCP-инструмента. Реальный каталог реализует
/// его поверх `ToolCatalog`, а тесты подставляют сценарный ответ.
pub trait ToolInvoker {
    fn has_tool(&self, name: &str) -> bool;
    fn invoke(&self, name: &str, arguments: &Value) -> Result<Value, String>;
}

impl ToolInvoker for ToolCatalog {
    fn has_tool(&self, name: &str) -> bool {
        self.contains(name)
    }

    fn invoke(&self, name: &str, arguments: &Value) -> Result<Value, String> {
        let value = self.execute(name, arguments);
        value_to_result(value)
    }
}

fn value_to_result(value: Value) -> Result<Value, String> {
    if value.get("is_error") == Some(&Value::Bool(true)) {
        let message = value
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
            .unwrap_or("неизвестная ошибка MCP-инструмента");
        return Err(message.to_string());
    }
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(error.to_string());
    }
    Ok(value)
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

/// Выполняет пайплайн. События отдаются в `emit`, итог возвращается вызывающему.
pub fn run_pipeline(
    invoker: &dyn ToolInvoker,
    control: &PipelineControl,
    now: DateTime<Local>,
    emit: &mut dyn FnMut(PipelineEvent),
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

    // Шаг 1. Поиск новостей.
    if let Err(error) = control.wait() {
        return cancel(0, error, 0, 0, emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 0,
        detail: format!("{} · {} · {} — {}", SEARCH_TOOL, PIPELINE_QUERY, from, to),
    });
    if !invoker.has_tool(SEARCH_TOOL) {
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
        match invoker.invoke(SEARCH_TOOL, &arguments) {
            Ok(value) => {
                let total = value
                    .get("total_results")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let parsed = parse_articles(&value);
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
            Err(error) => {
                let lower = error.to_ascii_lowercase();
                if error.contains("NEWS_API_KEY") || lower.contains("api key") {
                    return fail(
                        0,
                        format!("поиск новостей завершился ошибкой: {error}"),
                        0,
                        0,
                        emit,
                    );
                }
                attempts.push(format!("{label}: ошибка: {error}"));
                emit(PipelineEvent::StepLog {
                    index: 0,
                    line: format!("окно «{label}»: ошибка: {error}"),
                });
            }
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

    // Шаг 2. Саммари каждой новости.
    if let Err(error) = control.wait() {
        return cancel(1, error, articles.len(), 0, emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 1,
        detail: format!("{} · статей: {}", SUMMARIZE_TOOL, articles.len()),
    });
    if !invoker.has_tool(SUMMARIZE_TOOL) {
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
        match invoker
            .invoke(SUMMARIZE_TOOL, &summarize_arguments(article))
            .and_then(|value| summary_from_value(&value))
        {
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

    // Шаг 3. Сохранение всех саммари в один файл.
    let file_name = result_file_name(now);
    let markdown = build_markdown(now, &from, &to, &articles, &summaries);
    if let Err(error) = control.wait() {
        return cancel(2, error, articles.len(), summaries.len(), emit);
    }
    emit(PipelineEvent::StepStarted {
        index: 2,
        detail: format!("{} · {} · {} байт", SAVE_TOOL, file_name, markdown.len()),
    });
    if !invoker.has_tool(SAVE_TOOL) {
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
    let save_result = match invoker.invoke(
        SAVE_TOOL,
        &json!({"name": file_name, "content": markdown, "overwrite": false}),
    ) {
        Ok(value) => value,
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
    use std::sync::Mutex;

    use chrono::TimeZone;

    struct Scripted {
        has: Vec<&'static str>,
        search: Mutex<Vec<Result<Value, String>>>,
        summarize: Mutex<Vec<Result<Value, String>>>,
        save: Result<Value, String>,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl Scripted {
        fn success() -> Self {
            Self {
                has: vec![SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL],
                search: Mutex::new(vec![Ok(json!({
                    "status": "ok",
                    "articles": [
                        {
                            "title": "ВВП вырос",
                            "description": "Экономика выросла на 3%. Инфляция замедлилась.",
                            "url": "https://example.com/gdp",
                            "source": "Мок",
                            "published_at": "2026-11-30T10:00:00Z"
                        },
                        {
                            "title": "Рынок вырос",
                            "description": "Индекс вырос на 2%. Инвесторы довольны.",
                            "url": "https://example.com/market",
                            "source": "Мок",
                            "published_at": "2026-11-30T11:00:00Z"
                        }
                    ]
                }))]),
                summarize: Mutex::new(vec![
                    Ok(json!({"summary": "Экономика выросла на 3%."})),
                    Ok(json!({"summary": "Индекс вырос на 2%."})),
                ]),
                save: Ok(json!({"name": "pipeline-test.md", "bytes": 321})),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _)| name.clone())
                .collect()
        }

        fn set_search(&self, results: Vec<Result<Value, String>>) {
            *self.search.lock().unwrap() = results;
        }
    }

    impl ToolInvoker for Scripted {
        fn has_tool(&self, name: &str) -> bool {
            self.has.contains(&name)
        }

        fn invoke(&self, name: &str, arguments: &Value) -> Result<Value, String> {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_string(), arguments.clone()));
            match name {
                SEARCH_TOOL => {
                    let mut searches = self.search.lock().unwrap();
                    if searches.is_empty() {
                        Err("нет сценария поиска".into())
                    } else {
                        searches.remove(0)
                    }
                }
                SUMMARIZE_TOOL => {
                    let mut summaries = self.summarize.lock().unwrap();
                    if summaries.is_empty() {
                        Err("нет сценария саммари".into())
                    } else {
                        summaries.remove(0)
                    }
                }
                SAVE_TOOL => self.save.clone(),
                _ => Err(format!("неизвестный инструмент {name}")),
            }
        }
    }

    fn at() -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
            .single()
            .expect("валидное время")
    }

    fn events() -> Vec<PipelineEvent> {
        Vec::new()
    }

    #[test]
    fn success_runs_three_tools_in_order_and_passes_summaries() {
        let invoker = Scripted::success();
        let mut emitted = events();
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |event| {
            emitted.push(event)
        });
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.articles, 2);
        assert_eq!(outcome.summarized, 2);
        assert_eq!(
            invoker.calls(),
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SUMMARIZE_TOOL, SAVE_TOOL]
        );
        let calls = invoker.calls.lock().unwrap();
        let save_args = &calls.last().unwrap().1;
        let content = save_args["content"].as_str().unwrap();
        assert!(content.contains("Экономика выросла на 3%."), "{content}");
        assert!(content.contains("Индекс вырос на 2%."), "{content}");
        assert_eq!(save_args["name"], "pipeline-2026-11-30_12-00-00.md");
        assert!(emitted.iter().any(|event| matches!(
            event,
            PipelineEvent::Finished(outcome) if outcome.file.as_deref() == Some("pipeline-test.md")
        )));
    }

    #[test]
    fn empty_search_stops_before_summarize_and_save() {
        let invoker = Scripted::success();
        invoker.set_search(vec![
            Ok(json!({"status": "ok", "articles": [], "total_results": 0})),
            Ok(json!({"status": "ok", "articles": [], "total_results": 0})),
            Ok(json!({"status": "ok", "articles": [], "total_results": 0})),
            Ok(json!({"status": "ok", "articles": [], "total_results": 0})),
        ]);
        let mut emitted = events();
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |event| {
            emitted.push(event)
        });
        assert!(!outcome.ok);
        assert!(outcome.message.contains("пустой список"));
        assert!(outcome.message.contains("последние 48 часов"));
        assert!(outcome.message.contains("последние доступные"));
        assert!(outcome.message.contains("любой язык"));
        assert_eq!(
            invoker.calls(),
            vec![SEARCH_TOOL, SEARCH_TOOL, SEARCH_TOOL, SEARCH_TOOL]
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
        let mut invoker = Scripted::success();
        invoker.set_search(vec![
            Ok(json!({"status": "ok", "articles": [], "total_results": 0})),
            Ok(json!({
                "status": "ok",
                "articles": [{
                    "title": "ВВП вырос",
                    "description": "Экономика выросла на 3%.",
                    "url": "https://example.com/gdp",
                    "source": "Мок",
                    "published_at": "2026-11-30T10:00:00Z"
                }]
            })),
        ]);
        *invoker.summarize.get_mut().unwrap() =
            vec![Ok(json!({"summary": "Экономика выросла на 3%."}))];
        let mut emitted = events();
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |event| {
            emitted.push(event)
        });
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.articles, 1);
        assert_eq!(
            invoker.calls(),
            vec![SEARCH_TOOL, SEARCH_TOOL, SUMMARIZE_TOOL, SAVE_TOOL]
        );
        assert!(emitted.iter().any(|event| matches!(
            event,
            PipelineEvent::StepLog { index: 0, line } if line.contains("последние 48 часов")
        )));
    }

    #[test]
    fn summarize_error_stops_before_save() {
        let mut invoker = Scripted::success();
        *invoker.summarize.get_mut().unwrap() = vec![Err("саммари недоступно".into())];
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("шаге 2"));
        assert!(outcome.message.contains("саммари недоступно"));
        assert_eq!(invoker.calls(), vec![SEARCH_TOOL, SUMMARIZE_TOOL]);
    }

    #[test]
    fn empty_summary_stops_before_save() {
        let mut invoker = Scripted::success();
        *invoker.summarize.get_mut().unwrap() = vec![Ok(json!({"summary": "   "}))];
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("пустое саммари"));
        assert_eq!(invoker.calls(), vec![SEARCH_TOOL, SUMMARIZE_TOOL]);
    }

    #[test]
    fn article_without_text_stops_before_summarize_call() {
        let invoker = Scripted::success();
        invoker.set_search(vec![Ok(json!({
            "articles": [{"title": "Только заголовок", "url": "https://example.com"}]
        }))]);
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("не содержит текста"));
        assert_eq!(invoker.calls(), vec![SEARCH_TOOL]);
    }

    #[test]
    fn save_error_reports_third_step() {
        let mut invoker = Scripted::success();
        invoker.save = Err("диск недоступен".into());
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("шаге 3"));
        assert!(outcome.message.contains("диск недоступен"));
        assert_eq!(
            invoker.calls(),
            vec![SEARCH_TOOL, SUMMARIZE_TOOL, SUMMARIZE_TOOL, SAVE_TOOL]
        );
    }

    #[test]
    fn empty_save_result_is_not_success() {
        let mut invoker = Scripted::success();
        invoker.save = Ok(json!({"name": "", "bytes": 0}));
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("файл не считается сохранённым"));
    }

    #[test]
    fn missing_search_tool_reports_step_one() {
        let mut invoker = Scripted::success();
        invoker.has = vec![SUMMARIZE_TOOL, SAVE_TOOL];
        let outcome = run_pipeline(&invoker, &PipelineControl::new(), at(), &mut |_| {});
        assert!(!outcome.ok);
        assert!(outcome.message.contains("news_search"));
        assert!(invoker.calls().is_empty());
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
}
