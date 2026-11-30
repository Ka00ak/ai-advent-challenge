//! Планировщик фоновых задач.
//!
//! Пользователь может завести несколько задач. У каждой свой интервал,
//! состояние и таймер: задачи работают параллельно, а результат каждой
//! сохраняется через локальный MCP-сервер `results-mcp` в
//! `scheduler-results/`. Имя файла строится по дате, времени запуска и
//! номеру задачи. Состояние отделено от TUI, поэтому его можно проверить
//! без сети и без запуска потоков.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Local};

use crate::agent::TurnResult;

/// Интервал по умолчанию — одна минута.
pub const DEFAULT_INTERVAL_MINUTES: u64 = 1;
pub const MIN_INTERVAL_MINUTES: u64 = 1;
pub const MAX_INTERVAL_MINUTES: u64 = 24 * 60;

/// Одна фоновая задача со своим интервалом и состоянием.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerJob {
    pub id: u64,
    pub task: String,
    pub interval_minutes: u64,
    pub running: bool,
    pub iteration: usize,
    pub runs: usize,
    pub skipped: usize,
    pub next_run_at: Option<DateTime<Local>>,
    pub last_started_at: Option<DateTime<Local>>,
    pub last_file: Option<String>,
    pub last_error: Option<String>,
    /// Содержимое последнего файла, прочитанное через MCP.
    pub last_result: Option<String>,
    /// Идёт ли сейчас выполнение задачи.
    pub busy: bool,
    /// Поколение таймера: остановка/перезапуск делают старые тики невалидными.
    pub generation: u64,
    /// Поколение выполняющегося запуска.
    pub job_generation: Option<u64>,
    /// Идёт ли чтение файла через MCP.
    pub reading: bool,
}

impl SchedulerJob {
    pub fn draft(id: u64) -> Self {
        Self {
            id,
            task: String::new(),
            interval_minutes: DEFAULT_INTERVAL_MINUTES,
            running: false,
            iteration: 0,
            runs: 0,
            skipped: 0,
            next_run_at: None,
            last_started_at: None,
            last_file: None,
            last_error: None,
            last_result: None,
            busy: false,
            generation: 0,
            job_generation: None,
            reading: false,
        }
    }

    /// Короткое имя для списка задач.
    pub fn title(&self) -> String {
        let text = self.task.lines().next().unwrap_or("").trim();
        if text.is_empty() {
            format!("Задача #{}", self.id)
        } else {
            truncate(text, 70)
        }
    }

    pub fn period(&self) -> Duration {
        Duration::from_secs(self.interval_minutes.max(MIN_INTERVAL_MINUTES) * 60)
    }

    fn chrono_period(&self) -> chrono::Duration {
        chrono::Duration::minutes(self.interval_minutes.max(MIN_INTERVAL_MINUTES) as i64)
    }

    /// Разбирает поле «интервал» и проверяет диапазон.
    pub fn parse_interval(raw: &str) -> Result<u64, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("интервал не задан".into());
        }
        let minutes: u64 = raw
            .parse()
            .map_err(|_| format!("интервал «{raw}» — не целое число минут"))?;
        validate_interval(minutes)?;
        Ok(minutes)
    }

    /// Запускает задачу: фиксирует интервал, ставит первый тик.
    /// Первый запуск выполняется сразу, затем — каждый интервал.
    pub fn start(&mut self, now: DateTime<Local>) -> Result<(), String> {
        validate_interval(self.interval_minutes)?;
        let task = self.task.trim().to_string();
        if task.is_empty() {
            return Err("введите фоновую задачу".into());
        }
        self.task = task;
        self.running = true;
        self.iteration = 0;
        self.runs = 0;
        self.skipped = 0;
        self.next_run_at = Some(now + self.chrono_period());
        self.last_started_at = None;
        self.last_error = None;
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.next_run_at = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Таймер сработал: запоминаем номер и время следующего срабатывания.
    pub fn tick(&mut self, iteration: usize, now: DateTime<Local>) -> bool {
        if !self.running {
            return false;
        }
        self.iteration = iteration;
        self.next_run_at = Some(now + self.chrono_period());
        true
    }

    /// Начался реальный запуск агента (в том числе ручной).
    pub fn start_run(&mut self, iteration: usize, now: DateTime<Local>, generation: u64) {
        self.iteration = iteration;
        self.runs += 1;
        self.last_started_at = Some(now);
        self.busy = true;
        self.job_generation = Some(generation);
    }

    pub fn finish_ok(&mut self, file_name: String, content: String) {
        self.last_file = Some(file_name);
        self.last_result = Some(content);
        self.last_error = None;
    }

    pub fn finish_err(&mut self, error: impl Into<String>) {
        self.last_error = Some(error.into());
    }

    pub fn mark_skipped(&mut self) {
        self.skipped += 1;
    }

    /// Сколько секунд осталось до следующего тика (не меньше нуля).
    pub fn seconds_until_next(&self, now: DateTime<Local>) -> Option<i64> {
        self.next_run_at
            .as_ref()
            .map(|next| next.signed_duration_since(now).num_seconds().max(0))
    }
}

/// Набор фоновых задач вместе с выбранной в TUI задачей.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerState {
    pub jobs: Vec<SchedulerJob>,
    pub selected: usize,
    next_id: u64,
}

impl Default for SchedulerState {
    fn default() -> Self {
        Self {
            jobs: vec![SchedulerJob::draft(1)],
            selected: 0,
            next_id: 2,
        }
    }
}

impl SchedulerState {
    /// Добавляет черновик задачи и делает его выбранным.
    pub fn add_draft(&mut self) -> usize {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.jobs.push(SchedulerJob::draft(id));
        self.selected = self.jobs.len() - 1;
        self.selected
    }

    pub fn remove(&mut self, index: usize) -> Option<SchedulerJob> {
        if index >= self.jobs.len() {
            return None;
        }
        let job = self.jobs.remove(index);
        self.clamp_selection();
        Some(job)
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.jobs.len() {
            return false;
        }
        self.selected = index;
        true
    }

    pub fn clamp_selection(&mut self) {
        if self.jobs.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.jobs.len() - 1);
        }
    }

    pub fn selected(&self) -> Option<&SchedulerJob> {
        self.jobs.get(self.selected)
    }

    pub fn selected_mut(&mut self) -> Option<&mut SchedulerJob> {
        self.jobs.get_mut(self.selected)
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected().map(|job| job.id)
    }

    pub fn get(&self, id: u64) -> Option<&SchedulerJob> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut SchedulerJob> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    pub fn running_count(&self) -> usize {
        self.jobs.iter().filter(|job| job.running).count()
    }

    pub fn total_runs(&self) -> usize {
        self.jobs.iter().map(|job| job.runs).sum()
    }

    pub fn total_skipped(&self) -> usize {
        self.jobs.iter().map(|job| job.skipped).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }
}

pub fn validate_interval(minutes: u64) -> Result<(), String> {
    if !(MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&minutes) {
        return Err(format!(
            "интервал должен быть от {MIN_INTERVAL_MINUTES} до {MAX_INTERVAL_MINUTES} минут"
        ));
    }
    Ok(())
}

/// Каталог с результатами фоновых задач. По умолчанию — `scheduler-results/`
/// внутри проекта; переопределяется `LAB18_SCHEDULER_DIR`.
pub fn results_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("LAB18_SCHEDULER_DIR")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
    {
        return path;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scheduler-results")
}

/// Имя файла по дате, времени запроса и номеру задачи:
/// `2026-11-30_12-34-56-job-2.md`.
pub fn result_file_name(at: DateTime<Local>, job_id: u64) -> String {
    format!("{}-job-{job_id}.md", at.format("%Y-%m-%d_%H-%M-%S"))
}

/// Готовый документ для сохранения через `results_save`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultDocument {
    pub job_id: u64,
    pub file_name: String,
    pub markdown: String,
    pub text: String,
    pub steps: usize,
    pub total_tokens: usize,
}

/// Сохранённый результат одного запуска. `content` — данные, прочитанные
/// обратно через MCP-инструмент `results_read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRun {
    pub file_name: String,
    pub text: String,
    pub content: Option<String>,
    pub steps: usize,
    pub total_tokens: usize,
}

/// Путь к результату — только для отображения. Само чтение и запись идут
/// через MCP-сервер `results-mcp`.
pub fn result_path(file_name: &str) -> PathBuf {
    results_dir().join(file_name)
}

/// Собирает Markdown-документ и имя файла. Файл не трогает: запись
/// выполняет MCP-сервер `results-mcp`.
pub fn build_result(
    at: DateTime<Local>,
    job_id: u64,
    interval_minutes: u64,
    model: &str,
    task: &str,
    turn: &TurnResult,
) -> ResultDocument {
    ResultDocument {
        job_id,
        file_name: result_file_name(at, job_id),
        markdown: result_markdown(at, job_id, interval_minutes, model, task, turn),
        text: turn.final_text.clone(),
        steps: turn.steps,
        total_tokens: turn.usage.total_tokens,
    }
}

fn result_markdown(
    at: DateTime<Local>,
    job_id: u64,
    interval_minutes: u64,
    model: &str,
    task: &str,
    turn: &TurnResult,
) -> String {
    let mut body = String::new();
    body.push_str("# Фоновая задача\n\n");
    body.push_str(&format!("- Задача: #{job_id}\n"));
    body.push_str(&format!(
        "- Дата и время запроса: {}\n",
        at.format("%Y-%m-%d %H:%M:%S")
    ));
    body.push_str(&format!("- Интервал: {interval_minutes} мин\n"));
    body.push_str(&format!("- Модель: {model}\n"));
    body.push_str(&format!(
        "- Шагов: {} · токенов: {}\n\n",
        turn.steps, turn.usage.total_tokens
    ));
    body.push_str("## Задача\n\n");
    body.push_str(task.trim());
    body.push_str("\n\n## Ответ\n\n");
    body.push_str(turn.final_text.trim());
    body.push('\n');

    let calls = tool_calls(turn);
    if !calls.is_empty() {
        body.push_str("\n## Инструменты\n\n");
        for (name, arguments) in calls {
            body.push_str(&format!("- `{name}` {}\n", truncate(&arguments, 500)));
        }
    }
    body
}

fn tool_calls(turn: &TurnResult) -> Vec<(String, String)> {
    turn.history
        .iter()
        .flat_map(|message| message.tool_calls.iter())
        .map(|call| (call.name.clone(), call.arguments.clone()))
        .collect()
}

fn truncate(text: &str, limit: usize) -> String {
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    use crate::domain::{ChatMessage, Usage};

    fn at(hour: u32, minute: u32, second: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, 30, hour, minute, second)
            .single()
            .expect("валидное локальное время")
    }

    fn turn() -> TurnResult {
        TurnResult {
            final_text: "Экономика: главное за день.".into(),
            history: vec![
                ChatMessage::user("собирай новости по экономике"),
                ChatMessage::assistant("Экономика: главное за день."),
            ],
            exchanges: Vec::new(),
            usage: Usage {
                prompt_tokens: 10,
                completion_tokens: 20,
                total_tokens: 30,
            },
            steps: 1,
        }
    }

    #[test]
    fn default_state_has_one_job_with_one_minute() {
        let state = SchedulerState::default();
        assert_eq!(state.len(), 1);
        let job = state.selected().expect("задача");
        assert_eq!(job.id, 1);
        assert_eq!(job.interval_minutes, 1);
        assert!(!job.running);
        assert_eq!(job.period(), Duration::from_secs(60));
    }

    #[test]
    fn add_select_and_remove_jobs() {
        let mut state = SchedulerState::default();
        let index = state.add_draft();
        assert_eq!(index, 1);
        assert_eq!(state.len(), 2);
        assert_eq!(state.selected, 1);
        state.jobs[1].task = "вторая".into();
        assert!(state.select(0));
        assert_eq!(state.selected_id(), Some(1));
        let removed = state.remove(0).unwrap();
        assert_eq!(removed.id, 1);
        assert_eq!(state.len(), 1);
        assert_eq!(state.selected_id(), Some(2));
        assert!(state.remove(0).is_some());
        assert!(state.is_empty());
        let index = state.add_draft();
        assert_eq!(index, 0);
        assert_eq!(state.selected_id(), Some(3));
    }

    #[test]
    fn parse_interval_rejects_bad_values() {
        assert_eq!(SchedulerJob::parse_interval("5").unwrap(), 5);
        assert_eq!(SchedulerJob::parse_interval(" 60 ").unwrap(), 60);
        assert!(SchedulerJob::parse_interval("").is_err());
        assert!(SchedulerJob::parse_interval("0").is_err());
        assert!(SchedulerJob::parse_interval("abc").is_err());
        assert!(SchedulerJob::parse_interval("1441").is_err());
    }

    #[test]
    fn start_requires_task_and_sets_next_run() {
        let mut job = SchedulerJob::draft(1);
        let now = at(12, 0, 0);
        assert!(job.start(now).is_err());
        job.task = "  собирай новости ".into();
        job.interval_minutes = 5;
        job.start(now).unwrap();
        assert!(job.running);
        assert_eq!(job.task, "собирай новости");
        assert_eq!(job.next_run_at, Some(at(12, 5, 0)));
        assert_eq!(job.seconds_until_next(now), Some(300));
        job.start_run(1, now, job.generation);
        assert_eq!(job.runs, 1);
        assert_eq!(job.last_started_at, Some(now));
        assert!(job.busy);
    }

    #[test]
    fn tick_reschedules_and_stop_clears_timer() {
        let mut job = SchedulerJob::draft(1);
        let now = at(12, 0, 0);
        job.task = "задача".into();
        job.interval_minutes = 1;
        job.start(now).unwrap();
        assert!(job.tick(1, now));
        assert_eq!(job.iteration, 1);
        assert_eq!(job.next_run_at, Some(at(12, 1, 0)));
        job.mark_skipped();
        assert_eq!(job.skipped, 1);
        job.stop();
        assert!(!job.running);
        assert_eq!(job.next_run_at, None);
        assert!(!job.tick(2, now));
    }

    #[test]
    fn countdown_never_goes_negative() {
        let mut job = SchedulerJob::draft(1);
        let now = at(12, 0, 0);
        job.task = "задача".into();
        job.interval_minutes = 1;
        job.start(now).unwrap();
        assert_eq!(job.seconds_until_next(at(12, 2, 0)), Some(0));
    }

    #[test]
    fn result_file_name_uses_request_time_and_job_id() {
        assert_eq!(
            result_file_name(at(9, 5, 7), 2),
            "2026-11-30_09-05-07-job-2.md"
        );
    }

    #[test]
    fn build_result_uses_request_time_and_markdown() {
        let document = build_result(
            at(12, 0, 0),
            3,
            5,
            "deepseek-chat",
            "собирай новости по экономике",
            &turn(),
        );
        assert_eq!(document.job_id, 3);
        assert_eq!(document.file_name, "2026-11-30_12-00-00-job-3.md");
        assert!(document.markdown.contains("- Задача: #3"));
        assert!(document.markdown.contains("собирай новости по экономике"));
        assert!(document.markdown.contains("Экономика: главное за день."));
        assert!(document.markdown.contains("- Интервал: 5 мин"));
        assert!(document.markdown.contains("токенов: 30"));
        assert_eq!(document.text, "Экономика: главное за день.");
        assert_eq!(document.steps, 1);
        assert_eq!(document.total_tokens, 30);
    }

    #[test]
    fn markdown_lists_tool_calls() {
        let mut turn = turn();
        turn.history.push(ChatMessage::assistant_tool_calls(
            None,
            vec![crate::domain::ToolCall {
                id: "call_1".into(),
                name: "news_search".into(),
                arguments: r#"{"q":"экономика"}"#.into(),
            }],
        ));
        let text = result_markdown(at(12, 0, 0), 1, 1, "model", "задача", &turn);
        assert!(text.contains("## Инструменты"));
        assert!(text.contains("`news_search`"));
        assert!(text.contains("экономика"));
    }
}
