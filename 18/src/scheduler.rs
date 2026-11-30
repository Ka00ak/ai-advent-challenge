//! Планировщик фоновых задач.
//!
//! Пользователь задаёт задачу и интервал в минутах. Пока планировщик
//! запущен, фоновый поток раз в интервал шлёт TUI событие `Tick`; TUI
//! выполняет ход агента с этой задачей, а готовый ответ сохраняет в
//! `scheduler-results/` отдельным Markdown-файлом. Имя файла строится по
//! дате и времени запуска. Состояние планировщика отделено от TUI, поэтому
//! его можно проверить без сети и без запуска потоков.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local};

use crate::agent::TurnResult;

/// Интервал по умолчанию — одна минута.
pub const DEFAULT_INTERVAL_MINUTES: u64 = 1;
pub const MIN_INTERVAL_MINUTES: u64 = 1;
pub const MAX_INTERVAL_MINUTES: u64 = 24 * 60;

/// Состояние планировщика в текущем запуске приложения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerState {
    pub running: bool,
    pub interval_minutes: u64,
    /// Задача, с которой запущен текущий цикл.
    pub task: String,
    /// Номер последнего тика (растёт при каждом срабатывании таймера).
    pub iteration: usize,
    /// Сколько раз агент реально запускался.
    pub runs: usize,
    /// Сколько тиков пропущено, потому что предыдущий запуск ещё шёл.
    pub skipped: usize,
    pub next_run_at: Option<DateTime<Local>>,
    pub last_started_at: Option<DateTime<Local>>,
    pub last_file: Option<PathBuf>,
    pub last_error: Option<String>,
    /// Последний ответ модели — для панели «Последний результат».
    pub last_result: Option<String>,
}

impl Default for SchedulerState {
    fn default() -> Self {
        Self {
            running: false,
            interval_minutes: DEFAULT_INTERVAL_MINUTES,
            task: String::new(),
            iteration: 0,
            runs: 0,
            skipped: 0,
            next_run_at: None,
            last_started_at: None,
            last_file: None,
            last_error: None,
            last_result: None,
        }
    }
}

impl SchedulerState {
    /// Интервал в виде `Duration` для фонового потока.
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

    /// Запускает цикл: фиксирует задачу и интервал, ставит первый тик.
    /// Первый запуск выполняется сразу, затем — каждый интервал.
    pub fn start(
        &mut self,
        interval_minutes: u64,
        task: impl Into<String>,
        now: DateTime<Local>,
    ) -> Result<(), String> {
        validate_interval(interval_minutes)?;
        let task = task.into().trim().to_string();
        if task.is_empty() {
            return Err("введите фоновую задачу".into());
        }
        self.running = true;
        self.interval_minutes = interval_minutes;
        self.task = task;
        self.iteration = 0;
        self.runs = 0;
        self.skipped = 0;
        self.next_run_at = Some(now + self.chrono_period());
        self.last_started_at = None;
        self.last_error = None;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.next_run_at = None;
    }

    /// Таймер сработал: запоминаем номер и время следующего срабатывания.
    /// Возвращает `true`, если тик относится к запущенному планировщику.
    pub fn tick(&mut self, iteration: usize, now: DateTime<Local>) -> bool {
        if !self.running {
            return false;
        }
        self.iteration = iteration;
        self.next_run_at = Some(now + self.chrono_period());
        true
    }

    /// Начался реальный запуск агента (в том числе ручной).
    pub fn run_started(&mut self, iteration: usize, now: DateTime<Local>) {
        self.iteration = iteration;
        self.runs += 1;
        self.last_started_at = Some(now);
    }

    pub fn finish_ok(&mut self, path: PathBuf, text: String) {
        self.last_file = Some(path);
        self.last_result = Some(text);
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

/// Имя файла по дате и времени запроса: `2026-11-30_12-34-56.md`.
pub fn result_file_name(at: DateTime<Local>) -> String {
    format!("{}.md", at.format("%Y-%m-%d_%H-%M-%S"))
}

/// Сохранённый результат одного запуска.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRun {
    pub path: PathBuf,
    pub text: String,
    pub steps: usize,
    pub total_tokens: usize,
}

/// Пишет ответ агента в Markdown-файл. Если файл с таким именем уже есть,
/// добавляет числовой суффикс, чтобы не перезаписать соседний запуск.
pub fn write_result(
    directory: &Path,
    at: DateTime<Local>,
    interval_minutes: u64,
    model: &str,
    task: &str,
    turn: &TurnResult,
) -> Result<SavedRun, String> {
    std::fs::create_dir_all(directory).map_err(|error| {
        format!(
            "не удалось создать каталог результатов {}: {error}",
            directory.display()
        )
    })?;

    let base = result_file_name(at);
    let stem = base.trim_end_matches(".md");
    let mut path = directory.join(&base);
    let mut suffix = 2;
    while path.exists() {
        path = directory.join(format!("{stem}-{suffix}.md"));
        suffix += 1;
    }

    let markdown = result_markdown(at, interval_minutes, model, task, turn);
    std::fs::write(&path, markdown)
        .map_err(|error| format!("не удалось записать {}: {error}", path.display()))?;

    Ok(SavedRun {
        path,
        text: turn.final_text.clone(),
        steps: turn.steps,
        total_tokens: turn.usage.total_tokens,
    })
}

fn result_markdown(
    at: DateTime<Local>,
    interval_minutes: u64,
    model: &str,
    task: &str,
    turn: &TurnResult,
) -> String {
    let mut body = String::new();
    body.push_str("# Фоновая задача\n\n");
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
    fn default_interval_is_one_minute() {
        let state = SchedulerState::default();
        assert_eq!(state.interval_minutes, 1);
        assert!(!state.running);
        assert_eq!(state.period(), Duration::from_secs(60));
    }

    #[test]
    fn parse_interval_rejects_bad_values() {
        assert_eq!(SchedulerState::parse_interval("5").unwrap(), 5);
        assert_eq!(SchedulerState::parse_interval(" 60 ").unwrap(), 60);
        assert!(SchedulerState::parse_interval("").is_err());
        assert!(SchedulerState::parse_interval("0").is_err());
        assert!(SchedulerState::parse_interval("abc").is_err());
        assert!(SchedulerState::parse_interval("1441").is_err());
    }

    #[test]
    fn start_requires_task_and_sets_next_run() {
        let mut state = SchedulerState::default();
        let now = at(12, 0, 0);
        assert!(state.start(5, "  ", now).is_err());
        state.start(5, "собирай новости", now).unwrap();
        assert!(state.running);
        assert_eq!(state.interval_minutes, 5);
        assert_eq!(state.task, "собирай новости");
        assert_eq!(state.next_run_at, Some(at(12, 5, 0)));
        assert_eq!(state.seconds_until_next(now), Some(300));
        state.run_started(1, now);
        assert_eq!(state.runs, 1);
        assert_eq!(state.last_started_at, Some(now));
    }

    #[test]
    fn tick_reschedules_and_stop_clears_timer() {
        let mut state = SchedulerState::default();
        let now = at(12, 0, 0);
        state.start(1, "задача", now).unwrap();
        assert!(state.tick(1, now));
        assert_eq!(state.iteration, 1);
        assert_eq!(state.next_run_at, Some(at(12, 1, 0)));
        state.mark_skipped();
        assert_eq!(state.skipped, 1);
        state.stop();
        assert!(!state.running);
        assert_eq!(state.next_run_at, None);
        assert!(!state.tick(2, now));
    }

    #[test]
    fn countdown_never_goes_negative() {
        let mut state = SchedulerState::default();
        let now = at(12, 0, 0);
        state.start(1, "задача", now).unwrap();
        assert_eq!(state.seconds_until_next(at(12, 2, 0)), Some(0));
    }

    #[test]
    fn result_file_name_uses_request_time() {
        assert_eq!(result_file_name(at(9, 5, 7)), "2026-11-30_09-05-07.md");
    }

    #[test]
    fn write_result_creates_markdown_and_avoids_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let first = write_result(
            directory.path(),
            at(12, 0, 0),
            5,
            "deepseek-chat",
            "собирай новости по экономике",
            &turn(),
        )
        .unwrap();
        assert_eq!(
            first.path.file_name().unwrap().to_string_lossy(),
            "2026-11-30_12-00-00.md"
        );
        let text = std::fs::read_to_string(&first.path).unwrap();
        assert!(text.contains("собирай новости по экономике"));
        assert!(text.contains("Экономика: главное за день."));
        assert!(text.contains("- Интервал: 5 мин"));
        assert!(text.contains("токенов: 30"));

        let second = write_result(
            directory.path(),
            at(12, 0, 0),
            5,
            "deepseek-chat",
            "собирай новости по экономике",
            &turn(),
        )
        .unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(
            second.path.file_name().unwrap().to_string_lossy(),
            "2026-11-30_12-00-00-2.md"
        );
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
        let text = result_markdown(at(12, 0, 0), 1, "model", "задача", &turn);
        assert!(text.contains("## Инструменты"));
        assert!(text.contains("`news_search`"));
        assert!(text.contains("экономика"));
    }
}
