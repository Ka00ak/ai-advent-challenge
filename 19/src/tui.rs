//! TUI на ratatui: пять вкладок — «1 Чат», «2 API», «3 MCP»,
//! «4 Планировщик» и «5 Пайплайн». В API-вкладке видно точное тело запроса
//! к модели, включая схемы локальных инструментов и MCP-серверов. В MCP-вкладке
//! серверы можно просматривать, подключать, добавлять и удалять. Планировщик
//! запускает несколько фоновых задач по таймерам и сохраняет каждый ответ в
//! отдельный файл. Пайплайн выполняет цепочку news_search → news_summarize →
//! results_save, показывает шаги и позволяет ломать цепочку режимами инструментов.

use std::collections::HashMap;
use std::io::stdout;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use chrono::Local;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent::{Agent, AgentEvent, TurnResult};
use crate::catalog::{ToolCatalog, ToolMode};
use crate::domain::{ChatMessage, Exchange, Role};
use crate::llm::ReqwestClient;
use crate::mcp::McpClient;
use crate::pipeline::{
    self, PipelineControl, PipelineEvent, PipelineState, PipelineStatus, StepKind, ToolInvoker,
};
use crate::results_mcp;
use crate::scheduler::{self, SavedRun, SchedulerState};
use crate::servers::{ServerConfig, ServerManager};
use crate::settings::{Settings, load_api_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Chat,
    Api,
    Mcp,
    Scheduler,
    Pipeline,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Chat, Tab::Api, Tab::Mcp, Tab::Scheduler, Tab::Pipeline];

    pub fn number(self) -> usize {
        match self {
            Tab::Chat => 1,
            Tab::Api => 2,
            Tab::Mcp => 3,
            Tab::Scheduler => 4,
            Tab::Pipeline => 5,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Tab::Chat => "Чат",
            Tab::Api => "API",
            Tab::Mcp => "MCP",
            Tab::Scheduler => "Планировщик",
            Tab::Pipeline => "Пайплайн",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiFocus {
    List,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiSide {
    Request,
    Response,
}

impl ApiSide {
    pub fn title(self) -> &'static str {
        match self {
            ApiSide::Request => "Запрос",
            ApiSide::Response => "Ответ",
        }
    }

    fn other(self) -> Self {
        match self {
            ApiSide::Request => ApiSide::Response,
            ApiSide::Response => ApiSide::Request,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpField {
    Label,
    Command,
    Args,
}

/// Фокус на вкладке MCP: список серверов или одна из нижних панелей.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpFocus {
    List,
    Tools,
    Config,
}

impl McpFocus {
    fn next(self) -> Self {
        match self {
            McpFocus::List => McpFocus::Tools,
            McpFocus::Tools => McpFocus::Config,
            McpFocus::Config => McpFocus::List,
        }
    }

    fn previous(self) -> Self {
        match self {
            McpFocus::List => McpFocus::Config,
            McpFocus::Tools => McpFocus::List,
            McpFocus::Config => McpFocus::Tools,
        }
    }

    fn title(self) -> &'static str {
        match self {
            McpFocus::List => "список серверов",
            McpFocus::Tools => "инструменты",
            McpFocus::Config => "конфигурация",
        }
    }
}

impl McpField {
    fn next(self) -> Self {
        match self {
            McpField::Label => McpField::Command,
            McpField::Command => McpField::Args,
            McpField::Args => McpField::Label,
        }
    }

    fn previous(self) -> Self {
        match self {
            McpField::Label => McpField::Args,
            McpField::Command => McpField::Label,
            McpField::Args => McpField::Command,
        }
    }
}

/// Фокус на вкладке планировщика.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerFocus {
    List,
    Task,
    Interval,
    Button,
}

impl SchedulerFocus {
    pub fn next(self) -> Self {
        match self {
            SchedulerFocus::List => SchedulerFocus::Task,
            SchedulerFocus::Task => SchedulerFocus::Interval,
            SchedulerFocus::Interval => SchedulerFocus::Button,
            SchedulerFocus::Button => SchedulerFocus::List,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            SchedulerFocus::List => SchedulerFocus::Button,
            SchedulerFocus::Task => SchedulerFocus::List,
            SchedulerFocus::Interval => SchedulerFocus::Task,
            SchedulerFocus::Button => SchedulerFocus::Interval,
        }
    }

    fn title(self) -> &'static str {
        match self {
            SchedulerFocus::List => "список задач",
            SchedulerFocus::Task => "задача",
            SchedulerFocus::Interval => "интервал",
            SchedulerFocus::Button => "кнопка",
        }
    }
}

/// Фокус на вкладке пайплайна: шаги, инструменты или кнопки управления.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineFocus {
    Steps,
    Tools,
    Controls,
}

impl PipelineFocus {
    pub fn next(self) -> Self {
        match self {
            PipelineFocus::Steps => PipelineFocus::Tools,
            PipelineFocus::Tools => PipelineFocus::Controls,
            PipelineFocus::Controls => PipelineFocus::Steps,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            PipelineFocus::Steps => PipelineFocus::Controls,
            PipelineFocus::Tools => PipelineFocus::Steps,
            PipelineFocus::Controls => PipelineFocus::Tools,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PipelineFocus::Steps => "шаги",
            PipelineFocus::Tools => "инструменты",
            PipelineFocus::Controls => "кнопки",
        }
    }
}

/// Мини-форма добавления MCP-сервера. Аргументы вводятся одной строкой
/// и разбиваются по пробелам.
#[derive(Debug, Clone)]
struct McpForm {
    label: String,
    command: String,
    args: String,
    field: McpField,
}

impl McpForm {
    fn new() -> Self {
        Self {
            label: String::new(),
            command: String::new(),
            args: String::new(),
            field: McpField::Label,
        }
    }

    fn value_mut(&mut self, field: McpField) -> &mut String {
        match field {
            McpField::Label => &mut self.label,
            McpField::Command => &mut self.command,
            McpField::Args => &mut self.args,
        }
    }

    fn value(&self, field: McpField) -> &str {
        match field {
            McpField::Label => &self.label,
            McpField::Command => &self.command,
            McpField::Args => &self.args,
        }
    }

    fn to_config(&self) -> ServerConfig {
        ServerConfig {
            label: self.label.trim().to_string(),
            command: self.command.trim().to_string(),
            args: self.args.split_whitespace().map(str::to_string).collect(),
            env: Default::default(),
            auto_connect: false,
        }
    }
}

#[derive(Debug)]
enum AppEvent {
    Started,
    Agent(AgentEvent),
    Finished(Result<TurnResult, String>),
    ServerConnected {
        label: String,
        result: Result<Arc<McpClient>, String>,
    },
    SchedulerTick {
        job_id: u64,
        generation: u64,
        iteration: usize,
    },
    SchedulerFinished {
        job_id: u64,
        generation: u64,
        iteration: usize,
        result: Result<SavedRun, String>,
    },
    ResultsReadFinished {
        job_id: u64,
        file_name: String,
        result: Result<String, String>,
    },
    Pipeline {
        generation: u64,
        event: PipelineEvent,
    },
    PipelineApi {
        generation: u64,
        exchange: Exchange,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    None,
    Quit,
    Send(String),
    Connect(usize),
    Disconnect(usize),
    SchedulerToggle,
    SchedulerRunNow,
    SchedulerReadLast,
    PipelineRun,
    PipelinePause,
    PipelineReset,
}

pub struct App {
    pub settings: Settings,
    pub catalog: ToolCatalog,
    pub servers: ServerManager,
    pub history: Vec<ChatMessage>,
    pub exchanges: Vec<Exchange>,
    pub tab: Tab,
    pub chat_input: String,
    pub chat_focused: bool,
    pub chat_scroll: u16,
    pub chat_follow: bool,
    pub pending: Option<String>,
    pub busy: bool,
    pub status: String,
    pub banner: Option<(String, bool)>,
    pub api_selection: usize,
    pub api_focus: ApiFocus,
    pub api_side: ApiSide,
    pub api_scroll: u16,
    pub mcp_selection: usize,
    pub mcp_scroll: u16,
    pub mcp_config_scroll: u16,
    pub mcp_focus: McpFocus,
    mcp_form: Option<McpForm>,
    pub mcp_delete_confirm: bool,
    pub scheduler: SchedulerState,
    pub scheduler_interval: String,
    pub scheduler_focus: SchedulerFocus,
    pub scheduler_editing: bool,
    pub scheduler_scroll: u16,
    pub scheduler_button_area: Rect,
    pub scheduler_task_area: Rect,
    pub scheduler_interval_area: Rect,
    pub scheduler_delete_confirm: bool,
    scheduler_stops: HashMap<u64, Arc<AtomicBool>>,
    pub pipeline: PipelineState,
    pub pipeline_focus: PipelineFocus,
    pub pipeline_tool_selection: usize,
    pub pipeline_button: usize,
    pub pipeline_scroll: u16,
    pub pipeline_tool_modes: HashMap<String, ToolMode>,
    pub pipeline_button_areas: [Rect; 3],
    pipeline_control: Option<PipelineControl>,
    pub should_quit: bool,
}

impl App {
    pub fn new(settings: Settings, servers: ServerManager) -> Self {
        let mut catalog = servers.catalog();
        let mut pipeline_tool_modes = HashMap::new();
        for step in StepKind::ALL {
            let name = step.tool().to_string();
            pipeline_tool_modes.insert(name.clone(), ToolMode::Enabled);
            catalog.set_mode(name, ToolMode::Enabled);
        }
        Self {
            settings,
            catalog,
            servers,
            history: Vec::new(),
            exchanges: Vec::new(),
            tab: Tab::Chat,
            chat_input: String::new(),
            chat_focused: false,
            chat_scroll: 0,
            chat_follow: true,
            pending: None,
            busy: false,
            status: "готов".into(),
            banner: None,
            api_selection: 0,
            api_focus: ApiFocus::List,
            api_side: ApiSide::Request,
            api_scroll: 0,
            mcp_selection: 0,
            mcp_scroll: 0,
            mcp_config_scroll: 0,
            mcp_focus: McpFocus::List,
            mcp_form: None,
            mcp_delete_confirm: false,
            scheduler: SchedulerState::default(),
            scheduler_interval: scheduler::DEFAULT_INTERVAL_MINUTES.to_string(),
            scheduler_focus: SchedulerFocus::Task,
            scheduler_editing: false,
            scheduler_scroll: 0,
            scheduler_button_area: Rect::default(),
            scheduler_task_area: Rect::default(),
            scheduler_interval_area: Rect::default(),
            scheduler_delete_confirm: false,
            scheduler_stops: HashMap::new(),
            pipeline: PipelineState::default(),
            pipeline_focus: PipelineFocus::Steps,
            pipeline_tool_selection: 0,
            pipeline_button: 0,
            pipeline_scroll: 0,
            pipeline_tool_modes,
            pipeline_button_areas: [Rect::default(); 3],
            pipeline_control: None,
            should_quit: false,
        }
    }

    /// Пересобирает каталог после подключения/отключения сервера.
    pub fn rebuild_catalog(&mut self) {
        self.catalog = self.servers.catalog();
        for (name, mode) in &self.pipeline_tool_modes {
            self.catalog.set_mode(name.clone(), *mode);
        }
    }

    pub fn pipeline_tool_name(&self, index: usize) -> Option<&'static str> {
        StepKind::ALL.get(index).map(|step| step.tool())
    }

    /// Переключает режим выбранного MCP-инструмента: вкл → выкл → пусто → ошибка.
    pub fn cycle_pipeline_tool(&mut self) -> Option<ToolMode> {
        let name = self.pipeline_tool_name(self.pipeline_tool_selection)?;
        let mode = self
            .pipeline_tool_modes
            .get(name)
            .copied()
            .unwrap_or_default()
            .next();
        self.pipeline_tool_modes.insert(name.to_string(), mode);
        self.catalog.set_mode(name, mode);
        self.status = format!("инструмент {name}: {}", mode.label());
        Some(mode)
    }

    pub fn pipeline_tool_mode(&self, index: usize) -> ToolMode {
        self.pipeline_tool_name(index)
            .and_then(|name| self.pipeline_tool_modes.get(name).copied())
            .unwrap_or_default()
    }

    pub fn pipeline_tool_modes_list(&self) -> Vec<(&'static str, ToolMode)> {
        StepKind::ALL
            .iter()
            .map(|step| (step.tool(), self.pipeline_tool_mode(step.index())))
            .collect()
    }

    fn clamp_mcp_selection(&mut self) {
        if self.servers.is_empty() {
            self.mcp_selection = 0;
        } else {
            self.mcp_selection = self.mcp_selection.min(self.servers.len() - 1);
        }
    }

    /// Прокрутка нижней панели вкладки MCP. Когда фокус на списке,
    /// PgUp/PgDn по-прежнему прокручивают инструменты.
    fn scroll_mcp_detail(&mut self, delta: i32) {
        let scroll = match self.mcp_focus {
            McpFocus::List | McpFocus::Tools => &mut self.mcp_scroll,
            McpFocus::Config => &mut self.mcp_config_scroll,
        };
        if delta < 0 {
            *scroll = scroll.saturating_sub(delta.unsigned_abs().min(u16::MAX as u32) as u16);
        } else {
            *scroll = scroll.saturating_add(delta.min(u16::MAX as i32) as u16);
        }
    }

    fn set_mcp_detail_scroll(&mut self, value: u16) {
        match self.mcp_focus {
            McpFocus::List | McpFocus::Tools => self.mcp_scroll = value,
            McpFocus::Config => self.mcp_config_scroll = value,
        }
    }

    pub fn begin_chat(&mut self, text: String) {
        self.history.push(ChatMessage::user(text.clone()));
        self.pending = Some(text);
        self.busy = true;
        self.banner = None;
        self.chat_follow = true;
        self.chat_input.clear();
        self.chat_focused = false;
        self.status = "запрос к модели…".into();
    }

    pub fn finish_chat(&mut self, result: TurnResult) {
        self.history = result.history;
        self.pending = None;
        self.busy = false;
        self.chat_follow = true;
        self.status = format!(
            "ответ · {} шаг(ов) · {} токенов",
            result.steps, result.usage.total_tokens
        );
    }

    pub fn fail_chat(&mut self, error: String) {
        self.pending = None;
        self.busy = false;
        self.banner = Some((error, true));
        self.status = "ошибка запроса".into();
    }

    pub fn push_exchange(&mut self, exchange: Exchange) {
        let follow = self.api_selection + 1 >= self.exchanges.len();
        self.exchanges.push(exchange);
        if follow {
            self.api_selection = self.exchanges.len().saturating_sub(1);
            self.api_focus = ApiFocus::List;
            self.api_side = ApiSide::Request;
            self.api_scroll = 0;
        }
    }

    /// Проверяет поля выбранной задачи и возвращает снимок настроек.
    pub fn scheduler_snapshot(&self) -> Result<(u64, u64, String), String> {
        let job = self
            .scheduler
            .selected()
            .ok_or_else(|| "нет выбранной фоновой задачи".to_string())?;
        let interval = scheduler::SchedulerJob::parse_interval(&self.scheduler_interval)?;
        let task = job.task.trim().to_string();
        if task.is_empty() {
            return Err("введите фоновую задачу".into());
        }
        Ok((job.id, interval, task))
    }

    /// Запускает выбранную задачу. Возвращает её id, поколение таймера и
    /// флаг остановки для фонового потока.
    pub fn start_scheduler_job(&mut self) -> Result<(u64, u64, Arc<AtomicBool>), String> {
        let (job_id, interval, _) = self.scheduler_snapshot()?;
        let job = self
            .scheduler
            .get_mut(job_id)
            .ok_or_else(|| "задача не найдена".to_string())?;
        job.interval_minutes = interval;
        job.start(Local::now())?;
        let generation = job.generation;
        self.scheduler_interval = interval.to_string();
        self.scheduler_scroll = 0;
        if let Some(old_stop) = self.scheduler_stops.remove(&job_id) {
            old_stop.store(true, Ordering::Relaxed);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.scheduler_stops.insert(job_id, stop.clone());
        Ok((job_id, generation, stop))
    }

    /// Останавливает таймер одной задачи. Уже начатый запрос к модели
    /// доработает сам, но новые тики игнорируются.
    pub fn stop_scheduler_job(&mut self, job_id: u64) {
        if let Some(stop) = self.scheduler_stops.remove(&job_id) {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(job) = self.scheduler.get_mut(job_id) {
            job.stop();
        }
    }

    /// Останавливает все таймеры (например, при выходе из TUI).
    pub fn stop_all_schedulers(&mut self) {
        for stop in self.scheduler_stops.values() {
            stop.store(true, Ordering::Relaxed);
        }
        self.scheduler_stops.clear();
        for job in &mut self.scheduler.jobs {
            job.stop();
        }
    }

    /// Синхронизирует поле интервала с выбранной задачей.
    fn sync_scheduler_interval(&mut self) {
        self.scheduler_interval = self
            .scheduler
            .selected()
            .map(|job| job.interval_minutes.to_string())
            .unwrap_or_else(|| scheduler::DEFAULT_INTERVAL_MINUTES.to_string());
    }

    /// Пытается сохранить введённый интервал в выбранную задачу.
    pub fn commit_scheduler_interval(&mut self) -> bool {
        let minutes = match scheduler::SchedulerJob::parse_interval(&self.scheduler_interval) {
            Ok(minutes) => minutes,
            Err(error) => {
                self.banner = Some((format!("интервал: {error}"), true));
                return false;
            }
        };
        if let Some(job) = self.scheduler.selected_mut() {
            job.interval_minutes = minutes;
        }
        self.scheduler_interval = minutes.to_string();
        true
    }

    pub fn select_scheduler_job(&mut self, index: usize) {
        if self.scheduler.select(index) {
            self.scheduler_editing = false;
            self.scheduler_delete_confirm = false;
            self.scheduler_scroll = 0;
            self.sync_scheduler_interval();
        }
    }

    pub fn add_scheduler_job(&mut self) -> usize {
        let index = self.scheduler.add_draft();
        self.scheduler_interval = scheduler::DEFAULT_INTERVAL_MINUTES.to_string();
        self.scheduler_focus = SchedulerFocus::Task;
        self.scheduler_editing = true;
        self.scheduler_delete_confirm = false;
        self.scheduler_scroll = 0;
        self.status = format!(
            "добавлена задача #{} · введите текст",
            self.scheduler
                .selected()
                .map(|job| job.id)
                .unwrap_or_default()
        );
        index
    }

    pub fn delete_scheduler_job(&mut self) -> Result<u64, String> {
        let job = self
            .scheduler
            .selected()
            .ok_or_else(|| "нет выбранной задачи".to_string())?;
        let id = job.id;
        self.stop_scheduler_job(id);
        let index = self.scheduler.selected;
        let removed = self
            .scheduler
            .remove(index)
            .ok_or_else(|| "задача не найдена".to_string())?;
        self.scheduler_editing = false;
        self.scheduler_delete_confirm = false;
        self.scheduler_scroll = 0;
        self.sync_scheduler_interval();
        Ok(removed.id)
    }

    fn scheduler_clear_journal(&mut self) {
        if let Some(job) = self.scheduler.selected_mut() {
            job.last_result = None;
            job.last_error = None;
            job.last_file = None;
            job.reading = false;
        }
        self.scheduler_scroll = 0;
        self.status = "результаты выбранной задачи очищены".into();
    }

    /// Готовит пайплайн к запуску и возвращает управление фоновым потоком.
    pub fn begin_pipeline(&mut self) -> Result<PipelineControl, String> {
        if self.pipeline.is_active() {
            return Err("пайплайн уже выполняется: сначала поставьте паузу или сбросьте".into());
        }
        self.pipeline.begin(Local::now());
        let control = PipelineControl::new();
        self.pipeline_control = Some(control.clone());
        self.pipeline_focus = PipelineFocus::Steps;
        self.pipeline_scroll = 0;
        self.status = format!(
            "пайплайн: запуск #{} · {}",
            self.pipeline.run_number, self.pipeline.message
        );
        Ok(control)
    }

    /// Пауза или продолжение. Пауза вступает в силу перед следующим
    /// MCP-вызовом: уже начатый вызов завершится.
    pub fn toggle_pipeline_pause(&mut self) -> Result<bool, String> {
        let Some(control) = self.pipeline_control.clone() else {
            return Err("пайплайн не выполняется".into());
        };
        match self.pipeline.status {
            PipelineStatus::Running => {
                control.pause();
                self.pipeline.set_paused(true);
                self.status = "пайплайн: пауза".into();
                Ok(true)
            }
            PipelineStatus::Paused => {
                control.resume();
                self.pipeline.set_paused(false);
                self.status = "пайплайн: продолжение".into();
                Ok(false)
            }
            _ => Err("пайплайн не выполняется".into()),
        }
    }

    /// Отменяет текущий запуск и очищает состояние шагов.
    pub fn reset_pipeline(&mut self) {
        if let Some(control) = self.pipeline_control.take() {
            control.cancel();
        }
        self.pipeline.reset();
        self.pipeline_scroll = 0;
        self.pipeline_button = 0;
        self.status = "пайплайн сброшен".into();
    }

    pub fn finish_pipeline(&mut self, outcome: pipeline::PipelineOutcome) {
        self.pipeline_control = None;
        if outcome.cancelled {
            self.status = "пайплайн отменён".into();
            self.banner = Some((outcome.message.clone(), false));
        } else if outcome.ok {
            self.status = format!(
                "пайплайн завершён · саммари: {}/{}",
                outcome.summarized, outcome.articles
            );
            self.banner = Some((outcome.message.clone(), false));
        } else {
            self.status = "пайплайн остановлен".into();
            self.banner = Some((outcome.message.clone(), true));
        }
    }

    pub fn apply_pipeline_event(&mut self, event: PipelineEvent) {
        if let PipelineEvent::Finished(outcome) = &event {
            let outcome = outcome.clone();
            self.pipeline.apply(event, Local::now());
            self.finish_pipeline(outcome);
            return;
        }
        self.pipeline.apply(event, Local::now());
    }

    pub fn selected_exchange(&self) -> Option<&Exchange> {
        self.exchanges.get(self.api_selection)
    }

    pub fn clear(&mut self) {
        match self.tab {
            Tab::Chat => {
                self.history.clear();
                self.pending = None;
                self.chat_scroll = 0;
                self.chat_follow = true;
                self.status = "чат очищен".into();
            }
            Tab::Api => {
                self.exchanges.clear();
                self.api_selection = 0;
                self.api_scroll = 0;
                self.status = "API-журнал очищен".into();
            }
            Tab::Mcp => {
                self.mcp_scroll = 0;
                self.mcp_config_scroll = 0;
                self.mcp_delete_confirm = false;
                self.status = "MCP-вкладка".into();
            }
            Tab::Scheduler => self.scheduler_clear_journal(),
            Tab::Pipeline => {
                self.pipeline.clear_log();
                self.pipeline_scroll = 0;
            }
        }
    }
}

pub fn run(
    settings: Settings,
    servers: ServerManager,
    warning: Option<String>,
) -> Result<(), String> {
    let api_key = load_api_key(None);
    let mut app = App::new(settings, servers);
    if let Some(warning) = warning {
        app.banner = Some((warning, true));
    }
    if api_key.is_none() {
        app.banner = Some((
            "API-ключ не задан: экспортируйте DEEPSEEK_API_KEY".into(),
            true,
        ));
    }

    let (tx, rx) = mpsc::channel();
    enable_raw_mode().map_err(|error| error.to_string())?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen, EnableMouseCapture).map_err(|error| error.to_string())?;
    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend).map_err(|error| error.to_string())?;

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture);
        previous_hook(info);
    }));

    let result = event_loop(&mut terminal, &mut app, &tx, &rx, api_key);

    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    );
    let _ = terminal.show_cursor();
    let _ = std::panic::take_hook();
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    app: &mut App,
    tx: &Sender<AppEvent>,
    rx: &Receiver<AppEvent>,
    api_key: Option<String>,
) -> Result<(), String> {
    loop {
        terminal
            .draw(|frame| draw(frame, app))
            .map_err(|error| error.to_string())?;

        if event::poll(Duration::from_millis(50)).map_err(|error| error.to_string())? {
            let action = match event::read().map_err(|error| error.to_string())? {
                Event::Key(key) if key.kind == KeyEventKind::Press => handle_key(app, key),
                Event::Mouse(mouse) => handle_mouse(app, mouse),
                Event::Resize(_, _) => Action::None,
                _ => Action::None,
            };
            apply_action(app, action, tx, api_key.as_ref());
        }

        while let Ok(event) = rx.try_recv() {
            match event {
                AppEvent::Started => {}
                AppEvent::ServerConnected { label, result } => {
                    let ok = result.is_ok();
                    let error = result.as_ref().err().cloned();
                    if let Some(index) = app.servers.finish_connect(&label, result) {
                        app.mcp_selection = index;
                        if ok && let Some(entry) = app.servers.entry_mut(index) {
                            entry.config.auto_connect = true;
                        }
                    }
                    app.rebuild_catalog();
                    if ok {
                        app.status = format!("MCP «{label}» подключён");
                        app.banner = app.servers.save().err().map(|error| {
                            (
                                format!("MCP подключён, но выбор не сохранён: {error}"),
                                true,
                            )
                        });
                    } else {
                        let message = format!(
                            "MCP «{label}» не подключён: {}",
                            error.unwrap_or_else(|| "неизвестная ошибка".into())
                        );
                        app.status = format!("ошибка MCP «{label}»");
                        app.banner = Some((message, true));
                    }
                }
                AppEvent::Agent(AgentEvent::Exchange(exchange)) => {
                    app.push_exchange(exchange);
                    app.status = "ответ модели получен".into();
                }
                AppEvent::Agent(AgentEvent::ToolCall {
                    name,
                    source,
                    arguments,
                }) => {
                    app.status = format!(
                        "вызов {} [{}] · {}",
                        name,
                        source.as_str(),
                        truncate(&arguments, 90)
                    );
                }
                AppEvent::Agent(AgentEvent::ToolResult {
                    name,
                    source,
                    ok,
                    preview,
                }) => {
                    app.status = format!(
                        "{} {} [{}] · {}",
                        if ok {
                            "результат"
                        } else {
                            "ошибка"
                        },
                        name,
                        source.as_str(),
                        truncate(&preview, 110)
                    );
                }
                AppEvent::SchedulerTick {
                    job_id,
                    generation,
                    iteration,
                } => {
                    handle_scheduler_tick(app, tx, api_key.as_ref(), job_id, generation, iteration);
                }
                AppEvent::SchedulerFinished {
                    job_id,
                    generation,
                    iteration,
                    result,
                } => {
                    handle_scheduler_finished(app, job_id, generation, iteration, result);
                }
                AppEvent::ResultsReadFinished {
                    job_id,
                    file_name,
                    result,
                } => {
                    let selected = app.scheduler.selected_id() == Some(job_id);
                    let Some(job) = app.scheduler.get_mut(job_id) else {
                        continue;
                    };
                    job.reading = false;
                    match result {
                        Ok(content) => {
                            job.last_result = Some(content);
                            job.last_file = Some(file_name.clone());
                            job.last_error = None;
                            if selected {
                                app.status =
                                    format!("задача #{job_id}: {file_name} прочитан через MCP");
                                app.banner = Some((
                                    format!(
                                        "задача #{job_id}: файл {file_name} прочитан через MCP results"
                                    ),
                                    false,
                                ));
                            }
                        }
                        Err(error) => {
                            job.last_error = Some(error.clone());
                            if selected {
                                app.status = format!("задача #{job_id}: ошибка чтения файла");
                                app.banner =
                                    Some((format!("не удалось прочитать файл: {error}"), true));
                            }
                        }
                    }
                }
                AppEvent::Pipeline { generation, event } => {
                    if generation == app.pipeline.generation {
                        app.apply_pipeline_event(event);
                    }
                }
                AppEvent::PipelineApi {
                    generation,
                    exchange,
                } => {
                    if generation == app.pipeline.generation {
                        app.push_exchange(exchange);
                    }
                }
                AppEvent::Finished(Ok(result)) => app.finish_chat(result),
                AppEvent::Finished(Err(error)) => app.fail_chat(error),
            }
        }

        if app.should_quit {
            app.stop_all_schedulers();
            if let Some(control) = app.pipeline_control.take() {
                control.cancel();
            }
            return Ok(());
        }
    }
}

/// Выполняет действие, которое вернули клавиатура или мышь.
fn apply_action(app: &mut App, action: Action, tx: &Sender<AppEvent>, api_key: Option<&String>) {
    match action {
        Action::Quit => app.should_quit = true,
        Action::Send(text) => {
            if let Some(key) = api_key {
                let history = app.history.clone();
                let settings = app.settings.clone();
                let catalog = app.catalog.clone();
                let key = key.clone();
                let tx = tx.clone();
                app.begin_chat(text.clone());
                std::thread::spawn(move || {
                    run_chat(settings, catalog, key, history, text, tx);
                });
            } else {
                app.banner = Some((
                    "API-ключ не задан: экспортируйте DEEPSEEK_API_KEY".into(),
                    true,
                ));
            }
        }
        Action::Connect(index) => {
            if let Some(entry) = app.servers.entry_mut(index) {
                entry.connecting = true;
                entry.error = None;
                let label = entry.config.label.clone();
                let config = entry.config.clone();
                app.status = format!("подключение MCP «{label}»…");
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let result = McpClient::connect(config.to_mcp_config())
                        .map(Arc::new)
                        .map_err(|error| error.to_string());
                    let _ = tx.send(AppEvent::ServerConnected { label, result });
                });
            }
        }
        Action::Disconnect(index) => {
            if let Some(entry) = app.servers.entry_mut(index) {
                entry.config.auto_connect = false;
                let label = entry.config.label.clone();
                app.servers.disconnect(index);
                app.rebuild_catalog();
                app.status = format!("MCP «{label}» отключён");
                if let Err(error) = app.servers.save() {
                    app.banner =
                        Some((format!("MCP отключён, но выбор не сохранён: {error}"), true));
                }
            }
        }
        Action::SchedulerToggle => toggle_scheduler(app, tx, api_key),
        Action::SchedulerRunNow => run_scheduler_now(app, tx, api_key),
        Action::SchedulerReadLast => read_scheduler_last(app, tx),
        Action::PipelineRun => start_pipeline(app, tx),
        Action::PipelinePause => {
            if let Err(error) = app.toggle_pipeline_pause() {
                app.banner = Some((error, true));
            }
        }
        Action::PipelineReset => app.reset_pipeline(),
        Action::None => {}
    }
}

/// Запускает пайплайн в фоновом потоке. Все шаги идут через MCP-каталог,
/// поэтому TUI остаётся отзывчивым, а пауза проверяется между вызовами.
/// Каждый MCP-вызов дополнительно попадает в журнал вкладки `2 API`.
fn start_pipeline(app: &mut App, tx: &Sender<AppEvent>) {
    let control = match app.begin_pipeline() {
        Ok(control) => control,
        Err(error) => {
            app.banner = Some((error, true));
            return;
        }
    };
    let generation = app.pipeline.generation;
    let run_number = app.pipeline.run_number;
    app.push_exchange(pipeline_start_exchange(run_number, Local::now()));
    let catalog = app.catalog.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let now = Local::now();
        let logger = PipelineToolLogger {
            catalog,
            tx: tx.clone(),
            generation,
            run_number,
        };
        let mut notify = |event: PipelineEvent| {
            let _ = tx.send(AppEvent::Pipeline { generation, event });
        };
        let outcome = pipeline::run_pipeline(&logger, &control, now, &mut notify);
        let finish = pipeline_finish_exchange(run_number, &outcome);
        let _ = tx.send(AppEvent::PipelineApi {
            generation,
            exchange: finish,
        });
    });
}

/// Обёртка над каталогом: выполняет MCP-вызов и отправляет в API-журнал
/// пару «аргументы → результат». Модель при этом не вызывается.
struct PipelineToolLogger {
    catalog: ToolCatalog,
    tx: Sender<AppEvent>,
    generation: u64,
    run_number: usize,
}

impl ToolInvoker for PipelineToolLogger {
    fn has_tool(&self, name: &str) -> bool {
        self.catalog.contains(name)
    }

    fn invoke(&self, name: &str, arguments: &Value) -> Result<Value, String> {
        let started = Local::now();
        let result = self.catalog.invoke(name, arguments);
        let duration_ms = Local::now()
            .signed_duration_since(started)
            .num_milliseconds()
            .max(0) as u128;
        let exchange = pipeline_call_exchange(
            self.run_number,
            name,
            arguments,
            &result,
            started.format("%H:%M:%S").to_string(),
            duration_ms,
        );
        let _ = self.tx.send(AppEvent::PipelineApi {
            generation: self.generation,
            exchange,
        });
        result
    }
}

fn pipeline_start_exchange(run_number: usize, now: chrono::DateTime<Local>) -> Exchange {
    let steps: Vec<Value> = StepKind::ALL
        .iter()
        .map(|step| {
            json!({
                "number": step.index() + 1,
                "title": step.title(),
                "tool": step.tool(),
            })
        })
        .collect();
    Exchange {
        id: Uuid::new_v4().to_string(),
        iteration: 0,
        started_at: now.format("%H:%M:%S").to_string(),
        duration_ms: 0,
        request: json!({
            "pipeline": {
                "run": run_number,
                "event": "start",
                "steps": steps,
                "orchestrator": "pipeline::run_pipeline",
            },
            "task": "Найти новости по экономике за последние сутки, сделать саммари каждой и сохранить все саммари в один файл",
            "note": "Детерминированный пайплайн MCP: HTTP-запроса к модели нет, ниже будут вызовы MCP-инструментов",
        }),
        response: Some(json!({
            "status": "started",
            "run": run_number,
            "steps": 3,
        })),
        error: None,
        usage: Default::default(),
    }
}

fn pipeline_call_exchange(
    run_number: usize,
    tool: &str,
    arguments: &Value,
    result: &Result<Value, String>,
    started_at: String,
    duration_ms: u128,
) -> Exchange {
    let step = pipeline::step_for_tool(tool);
    let step_number = step.map(|index| index + 1).unwrap_or(0);
    let step_title = step
        .map(|index| StepKind::ALL[index].title())
        .unwrap_or("MCP-вызов");
    let response = match result {
        Ok(value) => json!({"tool": tool, "result": value}),
        Err(error) => json!({"tool": tool, "error": error}),
    };
    Exchange {
        id: Uuid::new_v4().to_string(),
        iteration: step_number.max(1),
        started_at,
        duration_ms,
        request: json!({
            "pipeline": {
                "run": run_number,
                "event": "tool",
                "step": step_number,
                "step_title": step_title,
                "tool": tool,
            },
            "tool": tool,
            "arguments": arguments,
        }),
        response: Some(response),
        error: result.as_ref().err().cloned(),
        usage: Default::default(),
    }
}

fn pipeline_finish_exchange(run_number: usize, outcome: &pipeline::PipelineOutcome) -> Exchange {
    Exchange {
        id: Uuid::new_v4().to_string(),
        iteration: 0,
        started_at: Local::now().format("%H:%M:%S").to_string(),
        duration_ms: 0,
        request: json!({
            "pipeline": {
                "run": run_number,
                "event": "finish",
            },
        }),
        response: Some(json!({
            "ok": outcome.ok,
            "cancelled": outcome.cancelled,
            "message": outcome.message,
            "file": outcome.file,
            "articles": outcome.articles,
            "summarized": outcome.summarized,
        })),
        error: if !outcome.ok && !outcome.cancelled {
            Some(outcome.message.clone())
        } else {
            None
        },
        usage: Default::default(),
    }
}

fn toggle_scheduler(app: &mut App, tx: &Sender<AppEvent>, api_key: Option<&String>) {
    let Some(job_id) = app.scheduler.selected_id() else {
        app.banner = Some(("нет фоновых задач: нажмите a, чтобы добавить".into(), true));
        return;
    };
    let running = app
        .scheduler
        .get(job_id)
        .map(|job| job.running)
        .unwrap_or(false);
    if running {
        app.stop_scheduler_job(job_id);
        app.status = format!("задача #{job_id} остановлена");
        app.banner = None;
        return;
    }
    if api_key.is_none() {
        app.banner = Some((
            "планировщик не запущен: нет API-ключа (DEEPSEEK_API_KEY)".into(),
            true,
        ));
        return;
    }
    if !results_mcp::is_ready(&app.catalog) {
        app.banner = Some((
            "планировщик не запущен: MCP-сервер results не подключён \
             (вкладка 3 MCP → results)"
                .into(),
            true,
        ));
        return;
    }
    match app.start_scheduler_job() {
        Ok((job_id, generation, stop)) => {
            let interval = app
                .scheduler
                .get(job_id)
                .map(|job| job.period())
                .unwrap_or(Duration::from_secs(60));
            spawn_scheduler_ticker(tx.clone(), stop, interval, job_id, generation);
            let minutes = app
                .scheduler
                .get(job_id)
                .map(|job| job.interval_minutes)
                .unwrap_or(scheduler::DEFAULT_INTERVAL_MINUTES);
            app.status =
                format!("задача #{job_id} запущена · каждые {minutes} мин · первый запуск сразу");
            app.banner = Some((
                format!("задача #{job_id} запущена: будет выполняться каждые {minutes} мин"),
                false,
            ));
        }
        Err(error) => {
            app.banner = Some((format!("задача не запущена: {error}"), true));
        }
    }
}

fn run_scheduler_now(app: &mut App, tx: &Sender<AppEvent>, api_key: Option<&String>) {
    let Some(key) = api_key else {
        app.banner = Some(("нет API-ключа для запуска задачи".into(), true));
        return;
    };
    if !results_mcp::is_ready(&app.catalog) {
        app.banner = Some((
            "MCP-сервер results не подключён: сохранение результата невозможно".into(),
            true,
        ));
        return;
    }
    let (job_id, interval, task) = match app.scheduler_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            app.banner = Some((format!("задача не запущена: {error}"), true));
            return;
        }
    };
    let Some(job) = app.scheduler.get(job_id) else {
        app.banner = Some(("задача не найдена".into(), true));
        return;
    };
    if job.busy || job.job_generation.is_some() {
        app.banner = Some((
            format!("задача #{job_id}: предыдущий запуск ещё выполняется"),
            true,
        ));
        return;
    }
    let generation = job.generation;
    let iteration = job.iteration + 1;
    let now = Local::now();
    if let Some(job) = app.scheduler.get_mut(job_id) {
        job.interval_minutes = interval;
        job.start_run(iteration, now, generation);
    }
    app.scheduler_interval = interval.to_string();
    app.scheduler_scroll = 0;
    app.status = format!("задача #{job_id}: ручной запуск #{iteration}");
    launch_scheduler_job(
        app.settings.clone(),
        app.catalog.clone(),
        key.clone(),
        job_id,
        task,
        interval,
        iteration,
        generation,
        now,
        tx.clone(),
    );
}

/// Читает последний сохранённый файл выбранной задачи через MCP.
fn read_scheduler_last(app: &mut App, tx: &Sender<AppEvent>) {
    let Some(job_id) = app.scheduler.selected_id() else {
        app.banner = Some(("нет выбранной задачи".into(), true));
        return;
    };
    let Some(job) = app.scheduler.get(job_id) else {
        return;
    };
    if job.reading {
        app.banner = Some((format!("задача #{job_id}: файл уже читается"), true));
        return;
    }
    let Some(file_name) = job.last_file.clone() else {
        app.banner = Some((
            format!("задача #{job_id}: сохранённых файлов пока нет"),
            true,
        ));
        return;
    };
    if !results_mcp::is_ready(&app.catalog) {
        app.banner = Some((
            "MCP-сервер results не подключён: чтение невозможно".into(),
            true,
        ));
        return;
    }
    if let Some(job) = app.scheduler.get_mut(job_id) {
        job.reading = true;
    }
    app.scheduler_scroll = 0;
    app.status = format!("задача #{job_id}: чтение {file_name} через MCP…");
    let catalog = app.catalog.clone();
    let request_name = file_name.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let result = results_mcp::read_via_mcp(&catalog, &request_name)
            .map(|read| read.content)
            .map_err(|error| error.to_string());
        let _ = tx.send(AppEvent::ResultsReadFinished {
            job_id,
            file_name,
            result,
        });
    });
}

/// Обрабатывает тик таймера одной задачи. Устаревшие тики (после остановки
/// или перезапуска) игнорируются по номеру поколения.
fn handle_scheduler_tick(
    app: &mut App,
    tx: &Sender<AppEvent>,
    api_key: Option<&String>,
    job_id: u64,
    generation: u64,
    iteration: usize,
) {
    let now = Local::now();
    let (task, interval, skipped) = {
        let Some(job) = app.scheduler.get_mut(job_id) else {
            return;
        };
        if generation != job.generation || !job.running {
            return;
        }
        if !job.tick(iteration, now) {
            return;
        }
        if job.busy {
            job.mark_skipped();
            (String::new(), 0, true)
        } else {
            (job.task.clone(), job.interval_minutes, false)
        }
    };
    if skipped {
        app.status =
            format!("задача #{job_id}: тик #{iteration} пропущен — предыдущий запуск ещё идёт");
        return;
    }
    if api_key.is_none() {
        app.stop_scheduler_job(job_id);
        app.banner = Some((format!("задача #{job_id} остановлена: нет API-ключа"), true));
        return;
    }
    if !results_mcp::is_ready(&app.catalog) {
        app.stop_scheduler_job(job_id);
        app.banner = Some((
            format!("задача #{job_id} остановлена: MCP-сервер results не подключён"),
            true,
        ));
        return;
    }
    if let Some(job) = app.scheduler.get_mut(job_id) {
        job.start_run(iteration, now, generation);
    }
    if app.scheduler.selected_id() == Some(job_id) {
        app.scheduler_scroll = 0;
    }
    app.status = format!("задача #{job_id}: запуск #{iteration}");
    launch_scheduler_job(
        app.settings.clone(),
        app.catalog.clone(),
        api_key.cloned().unwrap_or_default(),
        job_id,
        task,
        interval,
        iteration,
        generation,
        now,
        tx.clone(),
    );
}

fn handle_scheduler_finished(
    app: &mut App,
    job_id: u64,
    generation: u64,
    iteration: usize,
    result: Result<SavedRun, String>,
) {
    let selected = app.scheduler.selected_id() == Some(job_id);
    let current = app
        .scheduler
        .get(job_id)
        .map(|job| job.job_generation == Some(generation))
        .unwrap_or(false);
    if current && let Some(job) = app.scheduler.get_mut(job_id) {
        job.busy = false;
        job.job_generation = None;
    }
    match result {
        Ok(saved) => {
            if current {
                let content = saved.content.clone().unwrap_or_else(|| saved.text.clone());
                if let Some(job) = app.scheduler.get_mut(job_id) {
                    job.finish_ok(saved.file_name.clone(), content);
                }
                if selected {
                    app.status = format!(
                        "задача #{job_id}: запуск #{iteration} сохранён через MCP · \
                         {} шаг(ов) · {} токенов",
                        saved.steps, saved.total_tokens
                    );
                    app.banner = Some((
                        format!(
                            "задача #{job_id}: файл сохранён: {}",
                            scheduler::result_path(&saved.file_name).display()
                        ),
                        false,
                    ));
                }
            }
        }
        Err(error) => {
            if current {
                if let Some(job) = app.scheduler.get_mut(job_id) {
                    job.finish_err(error.clone());
                }
                if selected {
                    app.status = format!("задача #{job_id}: ошибка запуска #{iteration}");
                    app.banner = Some((format!("задача #{job_id}: {error}"), true));
                }
            }
        }
    }
}

/// Фоновый таймер: первый тик сразу, затем раз в `interval`. Проверка флага
/// остановки идёт мелкими шагами, чтобы остановка была быстрой.
fn spawn_scheduler_ticker(
    tx: Sender<AppEvent>,
    stop: Arc<AtomicBool>,
    interval: Duration,
    job_id: u64,
    generation: u64,
) {
    std::thread::spawn(move || {
        let mut iteration = 0usize;
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            iteration += 1;
            if tx
                .send(AppEvent::SchedulerTick {
                    job_id,
                    generation,
                    iteration,
                })
                .is_err()
            {
                break;
            }
            let mut waited = Duration::ZERO;
            while waited < interval {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let step = (interval - waited).min(Duration::from_millis(200));
                std::thread::sleep(step);
                waited += step;
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn launch_scheduler_job(
    settings: Settings,
    catalog: ToolCatalog,
    api_key: String,
    job_id: u64,
    task: String,
    interval_minutes: u64,
    iteration: usize,
    generation: u64,
    started_at: chrono::DateTime<Local>,
    tx: Sender<AppEvent>,
) {
    std::thread::spawn(move || {
        run_scheduler_job(
            settings,
            catalog,
            api_key,
            job_id,
            task,
            interval_minutes,
            iteration,
            generation,
            started_at,
            tx,
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn run_scheduler_job(
    settings: Settings,
    catalog: ToolCatalog,
    api_key: String,
    job_id: u64,
    task: String,
    interval_minutes: u64,
    iteration: usize,
    generation: u64,
    started_at: chrono::DateTime<Local>,
    tx: Sender<AppEvent>,
) {
    let client = match ReqwestClient::new(&settings.base_url, Some(api_key)) {
        Ok(client) => client,
        Err(error) => {
            let _ = tx.send(AppEvent::SchedulerFinished {
                job_id,
                generation,
                iteration,
                result: Err(error.to_string()),
            });
            return;
        }
    };
    let agent = Agent {
        settings: &settings,
        client: &client,
        catalog: &catalog,
    };
    let result = agent
        .run(&[], &task, &mut |event| {
            let _ = tx.send(AppEvent::Agent(event));
        })
        .map_err(|error| error.to_string())
        .and_then(|turn| {
            let document = scheduler::build_result(
                started_at,
                job_id,
                interval_minutes,
                &settings.model,
                &task,
                &turn,
            );
            let saved =
                results_mcp::save_via_mcp(&catalog, &document.file_name, &document.markdown)?;
            let content = results_mcp::read_via_mcp(&catalog, &saved.name)
                .map(|read| read.content)
                .unwrap_or_else(|_| document.markdown.clone());
            Ok(SavedRun {
                file_name: saved.name,
                text: document.text,
                content: Some(content),
                steps: document.steps,
                total_tokens: document.total_tokens,
            })
        });
    let _ = tx.send(AppEvent::SchedulerFinished {
        job_id,
        generation,
        iteration,
        result,
    });
}

fn run_chat(
    settings: Settings,
    catalog: ToolCatalog,
    api_key: String,
    history: Vec<ChatMessage>,
    text: String,
    tx: Sender<AppEvent>,
) {
    let _ = tx.send(AppEvent::Started);
    let client = match ReqwestClient::new(&settings.base_url, Some(api_key)) {
        Ok(client) => client,
        Err(error) => {
            let _ = tx.send(AppEvent::Finished(Err(error.to_string())));
            return;
        }
    };
    let agent = Agent {
        settings: &settings,
        client: &client,
        catalog: &catalog,
    };
    let result = agent
        .run(&history, &text, &mut |event| {
            let _ = tx.send(AppEvent::Agent(event));
        })
        .map_err(|error| error.to_string());
    let _ = tx.send(AppEvent::Finished(result));
}

fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Action::Quit;
    }
    if app.mcp_form.is_some() {
        return handle_mcp_form_key(app, key);
    }
    if app.chat_focused {
        match key.code {
            KeyCode::Esc => app.chat_focused = false,
            KeyCode::Enter => {
                let text = app.chat_input.trim().to_string();
                if text.is_empty() || app.busy {
                    return Action::None;
                }
                return Action::Send(text);
            }
            KeyCode::Backspace => {
                app.chat_input.pop();
            }
            KeyCode::Char(ch) if app.chat_input.chars().count() < 2000 => {
                app.chat_input.push(ch);
            }
            _ => {}
        }
        return Action::None;
    }
    if app.scheduler_editing && app.tab == Tab::Scheduler {
        return handle_scheduler_edit_key(app, key);
    }

    match key.code {
        KeyCode::Char('q') => return Action::Quit,
        KeyCode::Char('1') => app.tab = Tab::Chat,
        KeyCode::Char('2') => app.tab = Tab::Api,
        KeyCode::Char('3') => app.tab = Tab::Mcp,
        KeyCode::Char('4') => app.tab = Tab::Scheduler,
        KeyCode::Char('5') => app.tab = Tab::Pipeline,
        _ => match app.tab {
            Tab::Chat => match key.code {
                KeyCode::Tab => app.tab = Tab::Api,
                KeyCode::Char('i') | KeyCode::Enter => app.chat_focused = true,
                KeyCode::Char('c') => app.clear(),
                KeyCode::Up => {
                    app.chat_follow = false;
                    app.chat_scroll = app.chat_scroll.saturating_sub(1);
                }
                KeyCode::Down => {
                    app.chat_scroll = app.chat_scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    app.chat_follow = false;
                    app.chat_scroll = app.chat_scroll.saturating_sub(12);
                }
                KeyCode::PageDown => {
                    app.chat_scroll = app.chat_scroll.saturating_add(12);
                }
                KeyCode::Home => {
                    app.chat_follow = false;
                    app.chat_scroll = 0;
                }
                KeyCode::End => {
                    app.chat_follow = true;
                    app.chat_scroll = u16::MAX;
                }
                _ => {}
            },
            Tab::Api => match key.code {
                KeyCode::Up if app.api_focus == ApiFocus::Body => {
                    app.api_scroll = app.api_scroll.saturating_sub(1);
                }
                KeyCode::Down if app.api_focus == ApiFocus::Body => {
                    app.api_scroll = app.api_scroll.saturating_add(1);
                }
                KeyCode::Up => {
                    app.api_selection = app.api_selection.saturating_sub(1);
                    app.api_scroll = 0;
                }
                KeyCode::Down => {
                    if app.api_selection + 1 < app.exchanges.len() {
                        app.api_selection += 1;
                    }
                    app.api_scroll = 0;
                }
                KeyCode::Tab | KeyCode::Enter => {
                    app.api_focus = match app.api_focus {
                        ApiFocus::List => ApiFocus::Body,
                        ApiFocus::Body => ApiFocus::List,
                    };
                }
                KeyCode::Esc => app.api_focus = ApiFocus::List,
                KeyCode::Left | KeyCode::Right => {
                    app.api_side = app.api_side.other();
                    app.api_scroll = 0;
                }
                KeyCode::PageUp => {
                    app.api_scroll = app.api_scroll.saturating_sub(15);
                }
                KeyCode::PageDown => {
                    app.api_scroll = app.api_scroll.saturating_add(15);
                }
                KeyCode::Home => app.api_scroll = 0,
                KeyCode::End => app.api_scroll = u16::MAX,
                KeyCode::Char('c') => app.clear(),
                _ => {}
            },
            Tab::Mcp => return handle_mcp_key(app, key),
            Tab::Scheduler => return handle_scheduler_key(app, key),
            Tab::Pipeline => return handle_pipeline_key(app, key),
        },
    }
    Action::None
}

fn handle_scheduler_key(app: &mut App, key: KeyEvent) -> Action {
    if app.scheduler_delete_confirm {
        match key.code {
            KeyCode::Char('y') => {
                match app.delete_scheduler_job() {
                    Ok(id) => app.status = format!("задача #{id} удалена"),
                    Err(error) => app.banner = Some((error, true)),
                }
                app.scheduler_delete_confirm = false;
                return Action::None;
            }
            KeyCode::Char('n') | KeyCode::Esc => {
                app.scheduler_delete_confirm = false;
                app.status = "удаление отменено".into();
                return Action::None;
            }
            _ => app.scheduler_delete_confirm = false,
        }
    }

    match key.code {
        KeyCode::Tab => {
            if app.scheduler_focus == SchedulerFocus::Interval {
                app.commit_scheduler_interval();
            }
            app.scheduler_focus = app.scheduler_focus.next();
            app.status = format!("планировщик · фокус: {}", app.scheduler_focus.title());
        }
        KeyCode::BackTab => {
            if app.scheduler_focus == SchedulerFocus::Interval {
                app.commit_scheduler_interval();
            }
            app.scheduler_focus = app.scheduler_focus.previous();
            app.status = format!("планировщик · фокус: {}", app.scheduler_focus.title());
        }
        KeyCode::Enter => match app.scheduler_focus {
            SchedulerFocus::List => {
                if app.scheduler.selected().is_some() {
                    app.scheduler_focus = SchedulerFocus::Task;
                    app.scheduler_editing = true;
                    app.status = "ввод: задача".into();
                } else {
                    app.banner = Some(("нет задач: нажмите a, чтобы добавить".into(), true));
                }
            }
            SchedulerFocus::Button => return Action::SchedulerToggle,
            SchedulerFocus::Task => {
                if app.scheduler.selected().is_some() {
                    app.scheduler_editing = true;
                    app.status = "ввод: задача".into();
                } else {
                    app.banner = Some(("нет задач: нажмите a, чтобы добавить".into(), true));
                }
            }
            SchedulerFocus::Interval => {
                let running = app
                    .scheduler
                    .selected()
                    .map(|job| job.running)
                    .unwrap_or(false);
                if running {
                    app.banner = Some(("остановите задачу, чтобы изменить интервал".into(), true));
                } else if app.scheduler.selected().is_some() {
                    app.scheduler_editing = true;
                    app.status = "ввод: интервал".into();
                } else {
                    app.banner = Some(("нет задач: нажмите a, чтобы добавить".into(), true));
                }
            }
        },
        KeyCode::Char('s') | KeyCode::Char(' ') => return Action::SchedulerToggle,
        KeyCode::Char('a') => {
            app.add_scheduler_job();
        }
        KeyCode::Char('d') => {
            let Some(job) = app.scheduler.selected() else {
                app.banner = Some(("нет задач для удаления".into(), true));
                return Action::None;
            };
            app.scheduler_delete_confirm = true;
            app.status = format!("удалить задачу #{}? y — да, n/Esc — отмена", job.id);
        }
        KeyCode::Char('r') => return Action::SchedulerRunNow,
        KeyCode::Char('l') => return Action::SchedulerReadLast,
        KeyCode::Char('c') => app.clear(),
        KeyCode::Up if app.scheduler_focus == SchedulerFocus::List => {
            let current = app.scheduler.selected;
            if current > 0 {
                app.select_scheduler_job(current - 1);
                app.status = format!(
                    "задача #{}",
                    app.scheduler.selected_id().unwrap_or_default()
                );
            }
        }
        KeyCode::Down if app.scheduler_focus == SchedulerFocus::List => {
            let current = app.scheduler.selected;
            if current + 1 < app.scheduler.len() {
                app.select_scheduler_job(current + 1);
                app.status = format!(
                    "задача #{}",
                    app.scheduler.selected_id().unwrap_or_default()
                );
            }
        }
        KeyCode::Up => app.scheduler_scroll = app.scheduler_scroll.saturating_sub(1),
        KeyCode::Down => app.scheduler_scroll = app.scheduler_scroll.saturating_add(1),
        KeyCode::PageUp => app.scheduler_scroll = app.scheduler_scroll.saturating_sub(12),
        KeyCode::PageDown => app.scheduler_scroll = app.scheduler_scroll.saturating_add(12),
        KeyCode::Home => app.scheduler_scroll = 0,
        KeyCode::End => app.scheduler_scroll = u16::MAX,
        KeyCode::Esc => {
            app.scheduler_editing = false;
            app.scheduler_delete_confirm = false;
            app.scheduler_focus = SchedulerFocus::List;
            app.status = "фокус: список задач".into();
        }
        _ => {}
    }
    Action::None
}

/// Ввод в поле задачи или интервала. Enter/Tab завершают редактирование,
/// Esc возвращает управление вкладке.
fn handle_scheduler_edit_key(app: &mut App, key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Esc => {
            app.scheduler_editing = false;
            if app.scheduler_focus == SchedulerFocus::Interval
                && let Some(job) = app.scheduler.selected()
            {
                app.scheduler_interval = job.interval_minutes.to_string();
            }
            app.status = "планировщик: ввод отменён".into();
        }
        KeyCode::Enter => {
            app.scheduler_editing = false;
            if app.scheduler_focus == SchedulerFocus::Interval {
                app.commit_scheduler_interval();
            }
            app.status = "планировщик: ввод завершён".into();
        }
        KeyCode::Tab | KeyCode::BackTab => {
            app.scheduler_editing = false;
            if app.scheduler_focus == SchedulerFocus::Interval {
                app.commit_scheduler_interval();
            }
            app.scheduler_focus = if key.code == KeyCode::Tab {
                app.scheduler_focus.next()
            } else {
                app.scheduler_focus.previous()
            };
            app.status = format!("планировщик · фокус: {}", app.scheduler_focus.title());
        }
        KeyCode::Backspace => match app.scheduler_focus {
            SchedulerFocus::Task => {
                if let Some(job) = app.scheduler.selected_mut() {
                    job.task.pop();
                }
            }
            SchedulerFocus::Interval => {
                app.scheduler_interval.pop();
            }
            SchedulerFocus::List | SchedulerFocus::Button => {}
        },
        KeyCode::Char(ch) => match app.scheduler_focus {
            SchedulerFocus::Task => {
                if let Some(job) = app.scheduler.selected_mut()
                    && job.task.chars().count() < 2000
                {
                    job.task.push(ch);
                }
            }
            SchedulerFocus::Interval
                if ch.is_ascii_digit() && app.scheduler_interval.chars().count() < 4 =>
            {
                app.scheduler_interval.push(ch);
            }
            _ => {}
        },
        _ => {}
    }
    Action::None
}

/// Управление вкладкой пайплайна: выбор шага/инструмента, режимы
/// инструментов и кнопки запуска, паузы и сброса.
fn handle_pipeline_key(app: &mut App, key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Tab => {
            app.pipeline_focus = app.pipeline_focus.next();
            app.status = format!("пайплайн · фокус: {}", app.pipeline_focus.title());
        }
        KeyCode::BackTab => {
            app.pipeline_focus = app.pipeline_focus.previous();
            app.status = format!("пайплайн · фокус: {}", app.pipeline_focus.title());
        }
        KeyCode::Up => match app.pipeline_focus {
            PipelineFocus::Steps => {
                app.pipeline.select_previous();
            }
            PipelineFocus::Tools => {
                app.pipeline_tool_selection = app.pipeline_tool_selection.saturating_sub(1);
            }
            PipelineFocus::Controls => {
                app.pipeline_button = app.pipeline_button.saturating_sub(1);
            }
        },
        KeyCode::Down => match app.pipeline_focus {
            PipelineFocus::Steps => {
                app.pipeline.select_next();
            }
            PipelineFocus::Tools => {
                if app.pipeline_tool_selection + 1 < StepKind::ALL.len() {
                    app.pipeline_tool_selection += 1;
                }
            }
            PipelineFocus::Controls => {
                app.pipeline_button = (app.pipeline_button + 1).min(2);
            }
        },
        KeyCode::Left if app.pipeline_focus == PipelineFocus::Controls => {
            app.pipeline_button = app.pipeline_button.saturating_sub(1);
        }
        KeyCode::Right if app.pipeline_focus == PipelineFocus::Controls => {
            app.pipeline_button = (app.pipeline_button + 1).min(2);
        }
        KeyCode::Enter => match app.pipeline_focus {
            PipelineFocus::Steps => {
                if let Some(step) = app.pipeline.selected() {
                    app.status = format!(
                        "шаг {}: {} · {}",
                        step.kind.index() + 1,
                        step.title(),
                        step.status.label()
                    );
                }
            }
            PipelineFocus::Tools => {
                app.cycle_pipeline_tool();
            }
            PipelineFocus::Controls => {
                return match app.pipeline_button {
                    0 => Action::PipelineRun,
                    1 => Action::PipelinePause,
                    _ => Action::PipelineReset,
                };
            }
        },
        KeyCode::Char('r') => return Action::PipelineRun,
        KeyCode::Char('p') | KeyCode::Char(' ') => return Action::PipelinePause,
        KeyCode::Char('x') => return Action::PipelineReset,
        KeyCode::Char('c') => app.clear(),
        KeyCode::PageUp => app.pipeline_scroll = app.pipeline_scroll.saturating_sub(10),
        KeyCode::PageDown => app.pipeline_scroll = app.pipeline_scroll.saturating_add(10),
        KeyCode::Home => app.pipeline_scroll = 0,
        KeyCode::End => app.pipeline_scroll = u16::MAX,
        KeyCode::Esc => {
            app.pipeline_focus = PipelineFocus::Steps;
            app.status = "пайплайн · фокус: шаги".into();
        }
        _ => {}
    }
    Action::None
}

/// Мышь: кнопка планировщика реагирует на клик, колесо прокручивает
/// активную область текущей вкладки.
fn handle_mouse(app: &mut App, mouse: MouseEvent) -> Action {
    if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
        if app.tab == Tab::Scheduler {
            let position = Position::new(mouse.column, mouse.row);
            if app.scheduler_button_area.contains(position) {
                return Action::SchedulerToggle;
            }
            if app.scheduler_task_area.contains(position) {
                if app.scheduler.selected().is_some() {
                    app.scheduler_focus = SchedulerFocus::Task;
                    app.scheduler_editing = true;
                } else {
                    app.banner = Some(("нет задач: нажмите a, чтобы добавить".into(), true));
                }
                return Action::None;
            }
            if app.scheduler_interval_area.contains(position) {
                if app.scheduler.selected().is_none() {
                    app.banner = Some(("нет задач: нажмите a, чтобы добавить".into(), true));
                } else if app
                    .scheduler
                    .selected()
                    .map(|job| job.running)
                    .unwrap_or(false)
                {
                    app.banner = Some(("остановите задачу, чтобы изменить интервал".into(), true));
                } else {
                    app.scheduler_focus = SchedulerFocus::Interval;
                    app.scheduler_editing = true;
                }
                return Action::None;
            }
        }
        if app.tab == Tab::Pipeline {
            let position = Position::new(mouse.column, mouse.row);
            for (index, area) in app.pipeline_button_areas.iter().enumerate() {
                if area.contains(position) {
                    app.pipeline_focus = PipelineFocus::Controls;
                    app.pipeline_button = index;
                    return match index {
                        0 => Action::PipelineRun,
                        1 => Action::PipelinePause,
                        _ => Action::PipelineReset,
                    };
                }
            }
        }
        return Action::None;
    }
    let (up, lines) = match mouse.kind {
        MouseEventKind::ScrollUp => (true, 3u16),
        MouseEventKind::ScrollDown => (false, 3u16),
        _ => return Action::None,
    };
    match app.tab {
        Tab::Chat => {
            app.chat_follow = false;
            app.chat_scroll = if up {
                app.chat_scroll.saturating_sub(lines)
            } else {
                app.chat_scroll.saturating_add(lines)
            };
        }
        Tab::Api => {
            app.api_scroll = if up {
                app.api_scroll.saturating_sub(lines)
            } else {
                app.api_scroll.saturating_add(lines)
            };
        }
        Tab::Mcp => {
            let delta = lines as i32;
            app.scroll_mcp_detail(if up { -delta } else { delta });
        }
        Tab::Scheduler => {
            app.scheduler_scroll = if up {
                app.scheduler_scroll.saturating_sub(lines)
            } else {
                app.scheduler_scroll.saturating_add(lines)
            };
        }
        Tab::Pipeline => {
            app.pipeline_scroll = if up {
                app.pipeline_scroll.saturating_sub(lines)
            } else {
                app.pipeline_scroll.saturating_add(lines)
            };
        }
    }
    Action::None
}

fn handle_mcp_key(app: &mut App, key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Up if app.mcp_focus == McpFocus::List => {
            app.mcp_selection = app.mcp_selection.saturating_sub(1);
            app.mcp_scroll = 0;
            app.mcp_delete_confirm = false;
        }
        KeyCode::Down if app.mcp_focus == McpFocus::List => {
            if app.mcp_selection + 1 < app.servers.len() {
                app.mcp_selection += 1;
            }
            app.mcp_scroll = 0;
            app.mcp_delete_confirm = false;
        }
        KeyCode::Up => app.scroll_mcp_detail(-1),
        KeyCode::Down => app.scroll_mcp_detail(1),
        KeyCode::Tab => {
            app.mcp_focus = app.mcp_focus.next();
            app.status = format!("фокус: {}", app.mcp_focus.title());
        }
        KeyCode::BackTab => {
            app.mcp_focus = app.mcp_focus.previous();
            app.status = format!("фокус: {}", app.mcp_focus.title());
        }
        KeyCode::PageUp => app.scroll_mcp_detail(-10),
        KeyCode::PageDown => app.scroll_mcp_detail(10),
        KeyCode::Home => app.set_mcp_detail_scroll(0),
        KeyCode::End => app.set_mcp_detail_scroll(u16::MAX),
        KeyCode::Char('a') => {
            app.mcp_form = Some(McpForm::new());
            app.mcp_delete_confirm = false;
        }
        KeyCode::Char('d') => {
            let Some(entry) = app.servers.entry(app.mcp_selection) else {
                return Action::None;
            };
            if entry.connecting {
                app.banner = Some(("дождитесь завершения подключения".into(), true));
                return Action::None;
            }
            if app.mcp_delete_confirm {
                let index = app.mcp_selection;
                match app.servers.remove(index) {
                    Ok(config) => {
                        app.clamp_mcp_selection();
                        app.rebuild_catalog();
                        if let Err(error) = app.servers.save() {
                            app.banner =
                                Some((format!("сервер удалён, но не сохранён: {error}"), true));
                        } else {
                            app.banner = None;
                        }
                        app.status = format!("MCP «{}» удалён", config.label);
                    }
                    Err(error) => app.banner = Some((error, true)),
                }
                app.mcp_delete_confirm = false;
            } else {
                app.mcp_delete_confirm = true;
                app.status = format!("удалить «{}»? y — да, n/Esc — отмена", entry.config.label);
            }
        }
        KeyCode::Char('y') if app.mcp_delete_confirm => {
            let index = app.mcp_selection;
            match app.servers.remove(index) {
                Ok(config) => {
                    app.clamp_mcp_selection();
                    app.rebuild_catalog();
                    if let Err(error) = app.servers.save() {
                        app.banner =
                            Some((format!("сервер удалён, но не сохранён: {error}"), true));
                    }
                    app.status = format!("MCP «{}» удалён", config.label);
                }
                Err(error) => app.banner = Some((error, true)),
            }
            app.mcp_delete_confirm = false;
        }
        KeyCode::Char('n') if app.mcp_delete_confirm => {
            app.mcp_delete_confirm = false;
            app.status = "удаление отменено".into();
        }
        KeyCode::Esc => {
            app.mcp_delete_confirm = false;
            app.mcp_focus = McpFocus::List;
            app.status = "фокус: список серверов".into();
        }
        KeyCode::Enter => {
            let Some(entry) = app.servers.entry(app.mcp_selection) else {
                return Action::None;
            };
            let index = app.mcp_selection;
            if entry.connecting {
                app.status = "подключение уже идёт…".into();
                return Action::None;
            }
            if entry.is_connected() {
                return Action::Disconnect(index);
            }
            return Action::Connect(index);
        }
        _ => {}
    }
    Action::None
}

fn handle_mcp_form_key(app: &mut App, key: KeyEvent) -> Action {
    let Some(mut form) = app.mcp_form.take() else {
        return Action::None;
    };
    match key.code {
        KeyCode::Esc => {
            app.status = "добавление отменено".into();
            return Action::None;
        }
        KeyCode::Tab | KeyCode::Down => form.field = form.field.next(),
        KeyCode::BackTab | KeyCode::Up => form.field = form.field.previous(),
        KeyCode::Backspace => {
            form.value_mut(form.field).pop();
        }
        KeyCode::Enter => {
            if form.field == McpField::Args {
                let config = form.to_config();
                match app.servers.add(config) {
                    Ok(index) => {
                        app.mcp_selection = index;
                        app.mcp_scroll = 0;
                        app.rebuild_catalog();
                        let saved = app.servers.save();
                        app.banner = saved.err().map(|error| {
                            (format!("сервер добавлен, но не сохранён: {error}"), true)
                        });
                        app.status = format!(
                            "MCP «{}» добавлен · Enter — подключить",
                            app.servers.entries()[index].config.label
                        );
                        return Action::None;
                    }
                    Err(error) => {
                        app.banner = Some((error, true));
                    }
                }
            } else {
                form.field = form.field.next();
            }
        }
        KeyCode::Char(ch) if form.value(form.field).chars().count() < 300 => {
            form.value_mut(form.field).push(ch);
        }
        _ => {}
    }
    app.mcp_form = Some(form);
    Action::None
}

fn draw(frame: &mut ratatui::Frame, app: &mut App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(8),
            Constraint::Length(3),
            Constraint::Length(2),
        ])
        .split(area);

    draw_header(frame, chunks[0], app);
    draw_tabs(frame, chunks[1], app);
    match app.tab {
        Tab::Chat => draw_chat(frame, chunks[2], app),
        Tab::Api => draw_api(frame, chunks[2], app),
        Tab::Mcp => draw_mcp(frame, chunks[2], app),
        Tab::Scheduler => draw_scheduler(frame, chunks[2], app),
        Tab::Pipeline => draw_pipeline(frame, chunks[2], app),
    }
    draw_input(frame, chunks[3], app);
    draw_footer(frame, chunks[4], app);
    if app.mcp_form.is_some() {
        draw_mcp_form(frame, area, app);
    }
}

fn draw_header(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mcp = if app.servers.is_empty() {
        "MCP-серверов нет".to_string()
    } else {
        format!(
            "MCP {}/{} · {} инстр.",
            app.servers.connected_count(),
            app.servers.len(),
            app.catalog.mcp_count()
        )
    };
    let busy = if app.busy { " · [busy]" } else { "" };
    let scheduler = if app.scheduler.running_count() > 0 {
        format!(
            " · планировщик {}/{}",
            app.scheduler.running_count(),
            app.scheduler.len()
        )
    } else {
        String::new()
    };
    let pipeline = if app.pipeline.is_active() {
        format!(" · пайплайн: {}", app.pipeline.status.label())
    } else if !app.pipeline_tool_modes.is_empty()
        && app
            .pipeline_tool_modes
            .values()
            .any(|mode| !mode.is_normal())
    {
        let changed = app
            .pipeline_tool_modes
            .values()
            .filter(|mode| !mode.is_normal())
            .count();
        format!(" · режимы инструментов: {changed}")
    } else {
        String::new()
    };
    let text = format!(
        " lab16 · {} · {} · {}{}{}{}",
        app.settings.model, mcp, app.status, scheduler, pipeline, busy
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(text, accent()))),
        area,
    );
}

fn draw_tabs(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    for tab in Tab::ALL {
        let style = if tab == app.tab {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        spans.push(Span::styled(
            format!(" {} {} ", tab.number(), tab.title()),
            style,
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        "  · чат, журнал API, MCP-серверы, планировщик и пайплайн",
        Style::default().fg(Color::DarkGray),
    ));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_chat(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    for message in &app.history {
        match message.role {
            Role::System => {}
            Role::User => {
                lines.push(Line::from(Span::styled(
                    "Вы",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )));
                push_text(&mut lines, message.text(), 0);
                lines.push(Line::from(""));
            }
            Role::Assistant => {
                lines.push(Line::from(Span::styled(
                    "Ассистент",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )));
                if !message.text().trim().is_empty() {
                    push_text(&mut lines, message.text(), 0);
                }
                for call in &message.tool_calls {
                    lines.push(Line::from(Span::styled(
                        format!("  → {}({})", call.name, truncate(&call.arguments, 160)),
                        Style::default().fg(Color::Yellow),
                    )));
                }
                lines.push(Line::from(""));
            }
            Role::Tool => {
                let name = message.name.as_deref().unwrap_or("tool");
                lines.push(Line::from(Span::styled(
                    format!("← {name} · результат"),
                    Style::default().fg(Color::DarkGray),
                )));
                let text = message.text();
                let preview: String = text.chars().take(900).collect();
                for line in preview.lines().take(24) {
                    lines.push(Line::from(Span::styled(
                        format!("  {line}"),
                        Style::default().fg(Color::DarkGray),
                    )));
                }
                if text.chars().count() > 900 {
                    lines.push(Line::from(Span::styled(
                        "  … (полный ответ инструмента в контексте модели)",
                        Style::default().fg(Color::DarkGray),
                    )));
                }
                lines.push(Line::from(""));
            }
        }
    }
    if app.busy {
        lines.push(Line::from(Span::styled(
            "Ассистент · …",
            Style::default().fg(Color::Green),
        )));
        lines.push(Line::from(""));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "Начните диалог: i или Enter — ввод, Enter — отправить.",
            Style::default().fg(Color::Gray),
        )));
        lines.push(Line::from(Span::styled(
            "Модель получает схемы локальных инструментов и GitHub MCP.",
            Style::default().fg(Color::Gray),
        )));
    }

    let block = Block::default().borders(Borders::ALL).title(" Диалог ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = paragraph.line_count(inner.width);
    let max_scroll = total.saturating_sub(inner.height as usize);
    if app.chat_follow {
        app.chat_scroll = max_scroll.min(u16::MAX as usize) as u16;
    } else {
        app.chat_scroll = (app.chat_scroll as usize).min(max_scroll) as u16;
    }
    frame.render_widget(paragraph.scroll((app.chat_scroll, 0)), inner);
}

fn draw_input(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    if app.tab != Tab::Chat {
        let (title, hint) = match app.tab {
            Tab::Api => (
                " API-журнал ",
                "Tab/Enter — фокус · ←→ — запрос/ответ · ↑↓ — выбор",
            ),
            Tab::Mcp => (
                " MCP-серверы ",
                "Enter — подключить/отключить · a — добавить · d — удалить · Tab — фокус и прокрутка",
            ),
            Tab::Scheduler => (
                " Планировщик ",
                "список: ↑↓ выбор · a добавить · d удалить · Tab фокус · s старт/стоп · l MCP",
            ),
            Tab::Pipeline => (
                " Пайплайн MCP ",
                "r запуск · p пауза/продолжить · x сброс · Tab фокус · Enter режим инструмента",
            ),
            Tab::Chat => unreachable!(),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::DarkGray));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("> {hint}"),
                Style::default().fg(Color::DarkGray),
            )))
            .block(block),
            area,
        );
        return;
    }
    let title = if app.chat_focused {
        " Сообщение · Enter отправить · Esc выйти "
    } else if app.busy {
        " Ассистент отвечает… "
    } else {
        " Сообщение · i или Enter "
    };
    let line = if app.chat_focused {
        Line::from(vec![
            Span::styled("> ", accent()),
            Span::raw(app.chat_input.clone()),
            Span::styled("▏", Style::default().bg(Color::Cyan)),
        ])
    } else {
        Line::from(Span::styled(
            "> нажмите i или Enter, чтобы написать модели",
            Style::default().fg(Color::DarkGray),
        ))
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(if app.chat_focused {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        });
    frame.render_widget(Paragraph::new(line).block(block), area);
    if app.chat_focused {
        let width = area.width.saturating_sub(2);
        let cursor = 2 + app.chat_input.chars().count() as u16;
        frame.set_cursor_position(Position {
            x: area.x + cursor.min(width.saturating_sub(1)),
            y: area.y + 1,
        });
    }
}

fn is_pipeline_exchange(exchange: &Exchange) -> bool {
    exchange.request.get("pipeline").is_some()
}

fn draw_api(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(area);
    draw_api_list(frame, chunks[0], app);
    draw_api_details(frame, chunks[1], app);
}

fn draw_api_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mut lines = vec![Line::from(Span::styled(
        "#  время  тип итер статус  мс".to_string(),
        Style::default().fg(Color::DarkGray),
    ))];
    if app.exchanges.is_empty() {
        lines.push(Line::from(Span::styled(
            "Запросов ещё нет",
            Style::default().fg(Color::Gray),
        )));
    }
    for (index, exchange) in app.exchanges.iter().enumerate() {
        let marker = if index == app.api_selection { ">" } else { " " };
        let style = if index == app.api_selection {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let source = if is_pipeline_exchange(exchange) {
            "П"
        } else {
            "М"
        };
        lines.push(Line::from(Span::styled(
            format!(
                "{marker}{}  {}  {} {:>3}   {:<7} {:>5}",
                index + 1,
                exchange.started_at,
                source,
                exchange.iteration,
                exchange.status(),
                exchange.duration_ms
            ),
            style,
        )));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Журнал API: модель и пайплайн ")
        .border_style(if app.api_focus == ApiFocus::List {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        });
    let inner_height = area.height.saturating_sub(2) as usize;
    let total = lines.len();
    let selected_line = app.api_selection + 1;
    let scroll = if total > inner_height {
        (selected_line + 1)
            .saturating_sub(inner_height)
            .min(total.saturating_sub(inner_height))
    } else {
        0
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((scroll as u16, 0)),
        area,
    );
}

fn draw_api_details(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let Some(exchange) = app.selected_exchange().cloned() else {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Тело запроса ");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Сделайте запрос в чате или запустите пайплайн — здесь появятся \
                 запросы к модели и вызовы MCP-инструментов.",
                Style::default().fg(Color::Gray),
            )))
            .block(block)
            .wrap(Wrap { trim: false }),
            area,
        );
        return;
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .split(area);

    let pipeline = exchange.request.get("pipeline");
    let is_pipeline = pipeline.is_some();
    let pipeline_event = pipeline
        .and_then(|meta| meta.get("event"))
        .and_then(Value::as_str)
        .unwrap_or("tool");
    let pipeline_step = pipeline
        .and_then(|meta| meta.get("step"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let pipeline_tool = pipeline
        .and_then(|meta| meta.get("tool"))
        .and_then(Value::as_str)
        .unwrap_or("—");
    let pipeline_step_title = pipeline
        .and_then(|meta| meta.get("step_title"))
        .and_then(Value::as_str)
        .unwrap_or("—");

    let usage = &exchange.usage;
    let headline = if is_pipeline {
        match pipeline_event {
            "start" => format!("#{} · пайплайн · запуск", exchange.iteration),
            "finish" => format!("#{} · пайплайн · завершение", exchange.iteration),
            _ => format!(
                "#{} · пайплайн · шаг {} · {}",
                exchange.iteration, pipeline_step, pipeline_step_title
            ),
        }
    } else {
        format!(
            "#{} · HTTP-запрос {}",
            exchange.iteration, exchange.iteration
        )
    };
    let summary = vec![
        Line::from(vec![
            Span::styled(headline, accent()),
            Span::raw(format!(
                " · {} · {} мс · {}",
                exchange.started_at,
                exchange.duration_ms,
                exchange.status()
            )),
        ]),
        if is_pipeline {
            Line::from(format!(
                "источник: пайплайн MCP · инструмент: {pipeline_tool} · \
                 HTTP-запроса к модели нет"
            ))
        } else {
            Line::from(format!(
                "модель: {} · инструментов в запросе: {}",
                app.settings.model,
                exchange.tool_names().len()
            ))
        },
        if is_pipeline {
            Line::from("tokens: — · шаг выполняется детерминированно".to_string())
        } else {
            Line::from(format!(
                "tokens: prompt {} · completion {} · total {}",
                usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
            ))
        },
        Line::from(format!(
            "request: {} символов · response: {} символов",
            exchange.request.to_string().chars().count(),
            exchange
                .response
                .as_ref()
                .map(|value| value.to_string().chars().count())
                .unwrap_or(0)
        )),
        Line::from(Span::styled(
            if let Some(error) = &exchange.error {
                format!("error: {error}")
            } else {
                "→ Enter/Tab: перейти к телу · ←→: запрос/ответ".into()
            },
            Style::default().fg(if exchange.error.is_some() {
                Color::Red
            } else {
                Color::DarkGray
            }),
        )),
    ];
    frame.render_widget(
        Paragraph::new(summary).block(Block::default().borders(Borders::ALL).title(" Сводка ")),
        chunks[0],
    );

    let (request_tab, response_tab) = if is_pipeline {
        match pipeline_event {
            "start" => ("Описание", "Статус"),
            "finish" => ("Итог", "Результат"),
            _ => ("Аргументы", "Результат"),
        }
    } else {
        ("Запрос", "Ответ")
    };
    let mut tabs = Vec::new();
    for (side, title) in [
        (ApiSide::Request, request_tab),
        (ApiSide::Response, response_tab),
    ] {
        let style = if side == app.api_side {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        tabs.push(Span::styled(format!(" {title} "), style));
        tabs.push(Span::raw(" "));
    }
    tabs.push(Span::styled(
        "Tab/Enter — фокус · ←→ — сторона",
        Style::default().fg(Color::DarkGray),
    ));
    frame.render_widget(Paragraph::new(Line::from(tabs)), chunks[1]);

    let body_value = match app.api_side {
        ApiSide::Request => Some(exchange.request.clone()),
        ApiSide::Response => exchange.response.clone(),
    };
    let lines: Vec<Line<'static>> = match body_value {
        Some(value) => {
            let body = serde_json::to_string_pretty(&value)
                .unwrap_or_else(|error| format!("не удалось сериализовать JSON: {error}"));
            highlight_json_text(&body)
        }
        None => exchange
            .error
            .clone()
            .unwrap_or_else(|| "Тело ответа не сохранено.".into())
            .lines()
            .map(|line| Line::from(line.to_string()))
            .collect(),
    };
    let block_title = if is_pipeline {
        match (pipeline_event, app.api_side) {
            ("start", ApiSide::Request) => " Описание пайплайна ",
            ("start", ApiSide::Response) => " Статус запуска ",
            ("finish", _) => " Итог пайплайна ",
            (_, ApiSide::Request) => " Аргументы MCP-вызова ",
            (_, ApiSide::Response) => " Результат MCP-вызова ",
        }
    } else {
        match app.api_side {
            ApiSide::Request => " Тело запроса к модели ",
            ApiSide::Response => " Тело ответа ",
        }
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(block_title)
        .border_style(if app.api_focus == ApiFocus::Body {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        });
    let inner_height = chunks[2].height.saturating_sub(2) as usize;
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(block);
    let total = paragraph.line_count(chunks[2].width.saturating_sub(2));
    let max_scroll = total.saturating_sub(inner_height);
    let scroll = if app.api_scroll == u16::MAX {
        max_scroll
    } else {
        (app.api_scroll as usize).min(max_scroll)
    };
    app.api_scroll = scroll.min(u16::MAX as usize) as u16;
    frame.render_widget(paragraph.scroll((app.api_scroll, 0)), chunks[2]);
}

fn draw_mcp(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(area);
    draw_mcp_list(frame, chunks[0], app);
    draw_mcp_details(frame, chunks[1], app);
}

fn draw_mcp_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mut lines = vec![Line::from(Span::styled(
        "   сервер            инстр.  команда",
        Style::default().fg(Color::DarkGray),
    ))];
    if app.servers.is_empty() {
        lines.push(Line::from(Span::styled(
            "Серверов нет. Нажмите a, чтобы добавить.",
            Style::default().fg(Color::Gray),
        )));
    }
    let width = area.width.saturating_sub(2) as usize;
    for (index, entry) in app.servers.entries().iter().enumerate() {
        let selected = index == app.mcp_selection;
        let marker = if selected { ">" } else { " " };
        let icon = if entry.connecting {
            "…"
        } else if entry.is_connected() {
            "●"
        } else if entry.error.is_some() {
            "!"
        } else {
            "○"
        };
        let text = truncate(
            &format!(
                "{marker}{icon} {:<16} {:>4}  {}",
                entry.config.label,
                entry.tool_count(),
                entry.config.command_line()
            ),
            width.max(8),
        );
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if entry.is_connected() {
            Style::default().fg(Color::Green)
        } else if entry.error.is_some() {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" MCP-серверы ")
        .border_style(pane_border_style(app.mcp_focus == McpFocus::List));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_mcp_details(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let entry = app.servers.entry(app.mcp_selection).cloned();
    let Some(entry) = entry else {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(4), Constraint::Min(4)])
            .split(area);
        let block = Block::default().borders(Borders::ALL).title(" Сервер ");
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    "MCP-серверы не настроены.",
                    Style::default().fg(Color::Gray),
                )),
                Line::from(Span::styled(
                    "Нажмите a и укажите метку, команду и аргументы.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(block)
            .wrap(Wrap { trim: false }),
            chunks[0],
        );
        draw_mcp_config(frame, chunks[1], app);
        return;
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(6),
            Constraint::Percentage(40),
            Constraint::Min(5),
        ])
        .split(area);

    let status_color = if entry.connecting {
        Color::Yellow
    } else if entry.is_connected() {
        Color::Green
    } else if entry.error.is_some() {
        Color::Red
    } else {
        Color::Gray
    };
    let mut summary = vec![Line::from(vec![
        Span::styled(
            format!("{} · {}", entry.config.label, entry.status()),
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · {}", entry.config.command_line()),
            Style::default().fg(Color::DarkGray),
        ),
    ])];
    if let Some(server) = entry.server_name() {
        summary.push(Line::from(server));
        summary.push(Line::from(format!(
            "инструментов: {} · метка: {}",
            entry.tool_count(),
            entry
                .client
                .as_ref()
                .map(|client| client.config().label.clone())
                .unwrap_or_else(|| "—".into())
        )));
    } else if let Some(error) = &entry.error {
        summary.push(Line::from(Span::styled(
            format!("ошибка: {error}"),
            Style::default().fg(Color::Red),
        )));
        summary.push(Line::from(Span::styled(
            "Enter — повторить подключение",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        summary.push(Line::from(Span::styled(
            "Сервер не подключён. Enter — запустить и получить tools/list.",
            Style::default().fg(Color::Gray),
        )));
        summary.push(Line::from(Span::styled(
            "Команда запускается по stdio; токены берутся из окружения.",
            Style::default().fg(Color::DarkGray),
        )));
    }
    if let Some(path) = app.servers.path() {
        summary.push(Line::from(Span::styled(
            format!("конфиг: {}", path.display()),
            Style::default().fg(Color::DarkGray),
        )));
    }
    frame.render_widget(
        Paragraph::new(summary)
            .block(Block::default().borders(Borders::ALL).title(" Сервер "))
            .wrap(Wrap { trim: false }),
        chunks[0],
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(client) = &entry.client {
        for (index, tool) in client.tools().iter().enumerate() {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{:>3}. ", index + 1),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled(
                    tool.name.clone(),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            let description = tool.description.lines().next().unwrap_or("").trim();
            if !description.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("     {}", truncate(description, 160)),
                    Style::default().fg(Color::Gray),
                )));
            }
        }
        if client.tools().is_empty() {
            lines.push(Line::from(Span::styled(
                "Сервер не объявил инструментов.",
                Style::default().fg(Color::Gray),
            )));
        }
        if let Some(instructions) = &client.server().instructions {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "Инструкции сервера:",
                Style::default().fg(Color::DarkGray),
            )));
            for line in instructions.lines().take(20) {
                lines.push(Line::from(Span::styled(
                    format!("  {line}"),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "Инструменты появятся после подключения.",
            Style::default().fg(Color::Gray),
        )));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Инструменты MCP ")
        .border_style(pane_border_style(app.mcp_focus == McpFocus::Tools));
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(block);
    let inner_height = chunks[1].height.saturating_sub(2) as usize;
    let total = paragraph.line_count(chunks[1].width.saturating_sub(2));
    let max_scroll = total.saturating_sub(inner_height);
    let scroll = if app.mcp_scroll == u16::MAX {
        max_scroll
    } else {
        (app.mcp_scroll as usize).min(max_scroll)
    };
    app.mcp_scroll = scroll.min(u16::MAX as usize) as u16;
    frame.render_widget(paragraph.scroll((app.mcp_scroll, 0)), chunks[1]);

    draw_mcp_config(frame, chunks[2], app);
}

/// JSON-конфигурация `mcp-servers.json` как она сейчас сохранена в памяти.
/// Подключение/отключение меняет `auto_connect`, добавление и удаление —
/// список `servers`, поэтому панель обновляется после каждой операции.
fn draw_mcp_config(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let body = app.servers.config_json();
    let lines = highlight_json_text(&body);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Конфиг MCP (JSON) ")
        .border_style(pane_border_style(app.mcp_focus == McpFocus::Config));
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(block);
    let inner_height = area.height.saturating_sub(2) as usize;
    let total = paragraph.line_count(area.width.saturating_sub(2));
    let max_scroll = total.saturating_sub(inner_height);
    let scroll = if app.mcp_config_scroll == u16::MAX {
        max_scroll
    } else {
        (app.mcp_config_scroll as usize).min(max_scroll)
    };
    app.mcp_config_scroll = scroll.min(u16::MAX as usize) as u16;
    frame.render_widget(paragraph.scroll((app.mcp_config_scroll, 0)), area);
}

fn pane_border_style(focused: bool) -> Style {
    if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

fn draw_scheduler(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(12)])
        .split(area);
    draw_scheduler_summary(frame, chunks[0], app);

    let main = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(chunks[1]);
    draw_scheduler_list(frame, main[0], app);

    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(9),
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Min(3),
        ])
        .split(main[1]);
    draw_scheduler_job_status(frame, right[0], app);
    draw_scheduler_task(frame, right[1], app);
    draw_scheduler_controls(frame, right[2], app);
    draw_scheduler_result(frame, right[3], app);
}

fn draw_scheduler_summary(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let results_ready = results_mcp::is_ready(&app.catalog);
    let line = Line::from(vec![
        Span::styled("задач: ", Style::default().fg(Color::DarkGray)),
        Span::raw(app.scheduler.len().to_string()),
        Span::styled(" · работает: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            app.scheduler.running_count().to_string(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · MCP results: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if results_ready {
                "подключён"
            } else {
                "не подключён"
            },
            Style::default().fg(if results_ready {
                Color::Green
            } else {
                Color::Red
            }),
        ),
        Span::styled(" · запусков: ", Style::default().fg(Color::DarkGray)),
        Span::raw(app.scheduler.total_runs().to_string()),
        Span::styled(" · пропущено: ", Style::default().fg(Color::DarkGray)),
        Span::raw(app.scheduler.total_skipped().to_string()),
    ]);
    frame.render_widget(
        Paragraph::new(line).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Планировщик "),
        ),
        area,
    );
}

fn draw_scheduler_list(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let now = Local::now();
    let mut lines = vec![Line::from(Span::styled(
        "   #  состояние   инт   след.   задача",
        Style::default().fg(Color::DarkGray),
    ))];
    if app.scheduler.is_empty() {
        lines.push(Line::from(Span::styled(
            "Задач нет. Нажмите a, чтобы добавить.",
            Style::default().fg(Color::Gray),
        )));
    }
    let width = area.width.saturating_sub(2) as usize;
    for (index, job) in app.scheduler.jobs.iter().enumerate() {
        let selected = index == app.scheduler.selected;
        let marker = if selected { ">" } else { " " };
        let icon = if job.busy {
            "…"
        } else if job.running {
            "●"
        } else {
            "○"
        };
        let next = if job.running {
            job.seconds_until_next(now)
                .map(format_countdown)
                .unwrap_or_else(|| "--:--".into())
        } else {
            "--:--".into()
        };
        let text = truncate(
            &format!(
                "{marker}{icon} #{:<2}  {:<11} {:>3} мин  {:>5}  {}",
                job.id,
                if job.busy {
                    "выполняется"
                } else if job.running {
                    "работает"
                } else {
                    "выключена"
                },
                job.interval_minutes,
                next,
                job.title()
            ),
            width.max(8),
        );
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if job.busy {
            Style::default().fg(Color::Yellow)
        } else if job.last_error.is_some() {
            Style::default().fg(Color::Red)
        } else if job.running {
            Style::default().fg(Color::Green)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Задачи · a добавить · d удалить ")
        .border_style(pane_border_style(
            app.scheduler_focus == SchedulerFocus::List,
        ));
    let inner_height = area.height.saturating_sub(2) as usize;
    let total = lines.len();
    let selected_line = app.scheduler.selected + 1;
    let scroll = if total > inner_height {
        (selected_line + 1)
            .saturating_sub(inner_height)
            .min(total.saturating_sub(inner_height))
    } else {
        0
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((scroll as u16, 0)),
        area,
    );
}

fn draw_scheduler_job_status(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let Some(job) = app.scheduler.selected() else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Задач нет. Нажмите a, чтобы добавить фоновую задачу.",
                Style::default().fg(Color::Gray),
            )))
            .block(Block::default().borders(Borders::ALL).title(" Задача "))
            .wrap(Wrap { trim: false }),
            area,
        );
        return;
    };
    let now = Local::now();
    let (state_color, state_text) = if job.running {
        (Color::Green, "работает")
    } else {
        (Color::Gray, "остановлена")
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(format!("Задача #{}", job.id), accent()),
            Span::styled(" · ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                state_text,
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" · интервал {} мин", job.interval_minutes),
                Style::default().fg(Color::DarkGray),
            ),
        ]),
        if job.running {
            if let Some(seconds) = job.seconds_until_next(now) {
                let next = job
                    .next_run_at
                    .map(|next| next.format("%H:%M:%S").to_string())
                    .unwrap_or_else(|| "—".into());
                Line::from(format!(
                    "следующий запуск: через {} · в {next}",
                    format_countdown(seconds)
                ))
            } else {
                Line::from("следующий запуск: —")
            }
        } else {
            Line::from(Span::styled(
                "s или кнопка «Запустить» — начать задачу",
                Style::default().fg(Color::DarkGray),
            ))
        },
        Line::from(format!(
            "запусков: {} · тиков: {} · пропущено: {}",
            job.runs, job.iteration, job.skipped
        )),
    ];
    if job.busy {
        lines.push(Line::from(Span::styled(
            "выполняется запрос к модели…",
            Style::default().fg(Color::Yellow),
        )));
    }
    if job.reading {
        lines.push(Line::from(Span::styled(
            "чтение файла через MCP…",
            Style::default().fg(Color::Yellow),
        )));
    }
    if let Some(started) = &job.last_started_at {
        lines.push(Line::from(format!(
            "последний запуск: {}",
            started.format("%Y-%m-%d %H:%M:%S")
        )));
    }
    if let Some(file_name) = &job.last_file {
        lines.push(Line::from(Span::styled(
            format!("файл: {}", scheduler::result_path(file_name).display()),
            Style::default().fg(Color::Green),
        )));
    }
    if let Some(error) = &job.last_error {
        lines.push(Line::from(Span::styled(
            format!("ошибка: {error}"),
            Style::default().fg(Color::Red),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" Задача #{} ", job.id)),
            )
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_scheduler_task(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let focused = app.scheduler_focus == SchedulerFocus::Task;
    let job = app.scheduler.selected();
    let title = if app.scheduler_editing && focused {
        " Текст задачи · ввод · Enter завершить · Esc выйти "
    } else {
        " Текст задачи "
    };
    let line = match job {
        None => Line::from(Span::styled(
            "Нет задачи — нажмите a",
            Style::default().fg(Color::DarkGray),
        )),
        Some(job) if job.task.is_empty() => Line::from(Span::styled(
            "> например: собирай новости по экономике в мире",
            Style::default().fg(Color::DarkGray),
        )),
        Some(job) => Line::from(vec![
            Span::styled("> ", accent()),
            Span::raw(job.task.clone()),
        ]),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(pane_border_style(focused));
    frame.render_widget(Paragraph::new(line).block(block), area);
    app.scheduler_task_area = area;
    if focused
        && app.scheduler_editing
        && let Some(selected) = app.scheduler.selected()
    {
        set_input_cursor(frame, area, selected.task.chars().count());
    }
}

fn draw_scheduler_controls(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(38),
            Constraint::Percentage(28),
            Constraint::Percentage(34),
        ])
        .split(area);

    let interval_focused = app.scheduler_focus == SchedulerFocus::Interval;
    let interval_block = Block::default()
        .borders(Borders::ALL)
        .title(" Интервал (мин) ")
        .border_style(pane_border_style(interval_focused));
    let interval_line = Line::from(vec![
        Span::styled("> ", accent()),
        Span::raw(app.scheduler_interval.clone()),
        Span::styled(" мин", Style::default().fg(Color::DarkGray)),
    ]);
    frame.render_widget(
        Paragraph::new(interval_line).block(interval_block),
        chunks[0],
    );
    app.scheduler_interval_area = chunks[0];
    if interval_focused && app.scheduler_editing {
        set_input_cursor(frame, chunks[0], app.scheduler_interval.chars().count());
    }

    app.scheduler_button_area = chunks[1];
    let running = app
        .scheduler
        .selected()
        .map(|job| job.running)
        .unwrap_or(false);
    let (label, color) = if app.scheduler.selected().is_none() {
        ("нет задачи", Color::DarkGray)
    } else if running {
        ("■ Остановить", Color::Red)
    } else {
        ("▶ Запустить", Color::Green)
    };
    let button = Paragraph::new(Line::from(Span::styled(
        format!("[ {label} ]"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )))
    .alignment(ratatui::layout::Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Кнопка ")
            .border_style(pane_border_style(
                app.scheduler_focus == SchedulerFocus::Button,
            )),
    );
    frame.render_widget(button, chunks[1]);

    let hints = vec![
        Line::from(Span::styled(
            "Tab — фокус · ↑↓ — выбор задачи",
            Style::default().fg(Color::Gray),
        )),
        Line::from(Span::styled(
            "a — добавить · d — удалить · s — старт/стоп",
            Style::default().fg(Color::Gray),
        )),
        Line::from(Span::styled(
            "r — сейчас · l — чтение через MCP",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    frame.render_widget(
        Paragraph::new(hints).block(Block::default().borders(Borders::ALL).title(" Подсказки ")),
        chunks[2],
    );
}

fn draw_scheduler_result(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let job = app.scheduler.selected();
    let mut lines: Vec<Line<'static>> = Vec::new();
    match job.and_then(|job| job.last_result.as_ref()) {
        Some(text) if !text.trim().is_empty() => push_text(&mut lines, text, 1),
        Some(_) => lines.push(Line::from(Span::styled(
            "Модель вернула пустой ответ.",
            Style::default().fg(Color::Gray),
        ))),
        None => {
            lines.push(Line::from(Span::styled(
                "Здесь появится содержимое файла результатов выбранной задачи.",
                Style::default().fg(Color::Gray),
            )));
            lines.push(Line::from(Span::styled(
                "Запись и чтение идут через MCP results; l — перечитать файл.",
                Style::default().fg(Color::DarkGray),
            )));
        }
    }
    let title = match job {
        Some(job) => format!(" Последний файл (MCP results) · задача #{} ", job.id),
        None => " Последний файл (MCP results) ".into(),
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    let inner_height = area.height.saturating_sub(2) as usize;
    let total = paragraph.line_count(area.width.saturating_sub(2));
    let max_scroll = total.saturating_sub(inner_height);
    let scroll = if app.scheduler_scroll == u16::MAX {
        max_scroll
    } else {
        (app.scheduler_scroll as usize).min(max_scroll)
    };
    app.scheduler_scroll = scroll.min(u16::MAX as usize) as u16;
    frame.render_widget(paragraph.scroll((app.scheduler_scroll, 0)), area);
}

fn draw_pipeline(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(12)])
        .split(area);
    draw_pipeline_summary(frame, chunks[0], app);

    let main = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(chunks[1]);
    draw_pipeline_steps(frame, main[0], app);

    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Min(5),
        ])
        .split(main[1]);
    draw_pipeline_controls(frame, right[0], app);
    draw_pipeline_tools(frame, right[1], app);
    draw_pipeline_details(frame, right[2], app);
}

fn draw_pipeline_summary(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let status_color = match app.pipeline.status {
        PipelineStatus::Running => Color::Yellow,
        PipelineStatus::Paused => Color::Magenta,
        PipelineStatus::Completed => Color::Green,
        PipelineStatus::Failed | PipelineStatus::Cancelled => Color::Red,
        PipelineStatus::Idle => Color::Gray,
    };
    let current = app
        .pipeline
        .current_step
        .map(|index| {
            format!(
                "{} из 3: {}",
                index + 1,
                pipeline::StepKind::ALL[index].title()
            )
        })
        .unwrap_or_else(|| "—".into());
    let news_ready = app.catalog.contains(pipeline::SEARCH_TOOL)
        && app.catalog.contains(pipeline::SUMMARIZE_TOOL);
    let results_ready = app.catalog.contains(pipeline::SAVE_TOOL);
    let first = Line::from(vec![
        Span::styled("статус: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            app.pipeline.status.label(),
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · шаги: ", Style::default().fg(Color::DarkGray)),
        Span::raw(app.pipeline.progress()),
        Span::styled(" · сейчас: ", Style::default().fg(Color::DarkGray)),
        Span::raw(current),
        Span::styled(" · MCP news: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if news_ready { "да" } else { "нет" },
            Style::default().fg(if news_ready { Color::Green } else { Color::Red }),
        ),
        Span::styled(" · results: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if results_ready { "да" } else { "нет" },
            Style::default().fg(if results_ready {
                Color::Green
            } else {
                Color::Red
            }),
        ),
    ]);
    let mut second = vec![Span::styled(
        app.pipeline.message.clone(),
        Style::default().fg(Color::Gray),
    )];
    if let Some(file) = &app.pipeline.last_file {
        second.push(Span::styled(
            format!(" · файл: {}", scheduler::result_path(file).display()),
            Style::default().fg(Color::Green),
        ));
    }
    let third = Line::from(Span::styled(
        "Пайплайн: news_search → news_summarize → results_save. \
         Следующий шаг запускается только на непустом результате предыдущего.",
        Style::default().fg(Color::DarkGray),
    ));
    frame.render_widget(
        Paragraph::new(vec![first, Line::from(second), third]).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Пайплайн MCP "),
        ),
        area,
    );
}

fn draw_pipeline_steps(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mut lines = vec![Line::from(Span::styled(
        "   #  шаг                            состояние",
        Style::default().fg(Color::DarkGray),
    ))];
    let width = area.width.saturating_sub(2) as usize;
    for (index, step) in app.pipeline.steps.iter().enumerate() {
        let selected = index == app.pipeline.selected_step;
        let marker = if selected { ">" } else { " " };
        let text = truncate(
            &format!(
                "{marker}{} {}  {:<28}  {}",
                step.status.icon(),
                index + 1,
                step.title(),
                step.status.label()
            ),
            width.max(8),
        );
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            match step.status {
                pipeline::StepStatus::Done => Style::default().fg(Color::Green),
                pipeline::StepStatus::Running => Style::default().fg(Color::Yellow),
                pipeline::StepStatus::Failed => Style::default().fg(Color::Red),
                pipeline::StepStatus::Pending => Style::default().fg(Color::Gray),
            }
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "✓ выполнен · … выполняется · ○ будет · ✗ остановлен",
        Style::default().fg(Color::DarkGray),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Шаги пайплайна ")
        .border_style(pane_border_style(
            app.pipeline_focus == PipelineFocus::Steps,
        ));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_pipeline_controls(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Percentage(40),
            Constraint::Percentage(26),
        ])
        .split(area);
    let active = app.pipeline.is_active();
    let paused = app.pipeline.status == PipelineStatus::Paused;
    let labels = [
        (
            "▶ Запустить",
            if active {
                Color::DarkGray
            } else {
                Color::Green
            },
        ),
        (
            if paused {
                "▶ Продолжить"
            } else {
                "⏸ Пауза"
            },
            if active {
                Color::Yellow
            } else {
                Color::DarkGray
            },
        ),
        ("↺ Сброс", Color::Gray),
    ];
    for (index, chunk) in chunks.iter().enumerate() {
        let focused = app.pipeline_focus == PipelineFocus::Controls && app.pipeline_button == index;
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", index + 1))
            .border_style(pane_border_style(focused));
        let (label, color) = labels[index];
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("[ {label} ]"),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )))
            .alignment(ratatui::layout::Alignment::Center)
            .block(block),
            *chunk,
        );
        app.pipeline_button_areas[index] = *chunk;
    }
}

fn draw_pipeline_tools(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let mut lines = vec![Line::from(Span::styled(
        "   инструмент        режим",
        Style::default().fg(Color::DarkGray),
    ))];
    for (index, (name, mode)) in app.pipeline_tool_modes_list().iter().enumerate() {
        let selected =
            app.pipeline_focus == PipelineFocus::Tools && index == app.pipeline_tool_selection;
        let marker = if selected { ">" } else { " " };
        let text = format!("{marker}  {:<16}  {}", name, mode.label());
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            match mode {
                ToolMode::Enabled => Style::default().fg(Color::Green),
                ToolMode::Disabled => Style::default().fg(Color::Red),
                ToolMode::Empty => Style::default().fg(Color::Yellow),
                ToolMode::Error => Style::default().fg(Color::Magenta),
            }
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    lines.push(Line::from(Span::styled(
        "выкл: нет в запросе · пусто/ошибка: сбой в цепочке",
        Style::default().fg(Color::DarkGray),
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Инструменты · Enter режим ")
        .border_style(pane_border_style(
            app.pipeline_focus == PipelineFocus::Tools,
        ));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_pipeline_details(frame: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let title = match app.pipeline.selected() {
        Some(step) => {
            let status_color = match step.status {
                pipeline::StepStatus::Done => Color::Green,
                pipeline::StepStatus::Running => Color::Yellow,
                pipeline::StepStatus::Failed => Color::Red,
                pipeline::StepStatus::Pending => Color::Gray,
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("Шаг {}: {}", step.kind.index() + 1, step.title()),
                    accent(),
                ),
                Span::styled(" · ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    step.status.label(),
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(Span::styled(
                format!("инструмент: {}", step.tool()),
                Style::default().fg(Color::DarkGray),
            )));
            if let Some(started) = step.started_at {
                lines.push(Line::from(Span::styled(
                    format!(
                        "начат: {} · длительность: {} мс",
                        started.format("%H:%M:%S"),
                        step.duration_ms
                    ),
                    Style::default().fg(Color::DarkGray),
                )));
            }
            lines.push(Line::from(format!("описание: {}", step.detail)));
            if let Some(error) = &step.error {
                lines.push(Line::from(Span::styled(
                    format!("причина остановки: {error}"),
                    Style::default().fg(Color::Red),
                )));
            }
            lines.push(Line::from(""));
            if step.log.is_empty() {
                lines.push(Line::from(Span::styled(
                    if step.status == pipeline::StepStatus::Pending {
                        "Шаг ещё впереди: его детали появятся во время выполнения."
                    } else {
                        "Детали шага пока пусты."
                    },
                    Style::default().fg(Color::Gray),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    "Журнал шага:",
                    Style::default().fg(Color::DarkGray),
                )));
                for line in &step.log {
                    push_text(&mut lines, line, 1);
                }
            }
            format!(" Детали шага {} ", step.kind.index() + 1)
        }
        None => {
            lines.push(Line::from(Span::styled(
                "Выберите шаг слева.",
                Style::default().fg(Color::Gray),
            )));
            " Детали шага ".into()
        }
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    let inner_height = area.height.saturating_sub(2) as usize;
    let total = paragraph.line_count(area.width.saturating_sub(2));
    let max_scroll = total.saturating_sub(inner_height);
    let scroll = if app.pipeline_scroll == u16::MAX {
        max_scroll
    } else {
        (app.pipeline_scroll as usize).min(max_scroll)
    };
    app.pipeline_scroll = scroll.min(u16::MAX as usize) as u16;
    frame.render_widget(paragraph.scroll((app.pipeline_scroll, 0)), area);
}

fn set_input_cursor(frame: &mut ratatui::Frame, area: Rect, chars: usize) {
    let inner_width = area.width.saturating_sub(2);
    let used = 2u16.saturating_add(chars.min(u16::MAX as usize) as u16);
    let x = area.x + 1 + used.min(inner_width.saturating_sub(1));
    frame.set_cursor_position(Position::new(x, area.y + 1));
}

fn format_countdown(seconds: i64) -> String {
    let total = seconds.max(0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn draw_mcp_form(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let Some(form) = &app.mcp_form else {
        return;
    };
    let width = area.width.saturating_sub(4).min(84);
    let height = 11.min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);

    let field_line = |field: McpField, placeholder: &str| {
        let active = form.field == field;
        let raw = form.value(field);
        let value = if raw.is_empty() {
            placeholder.to_string()
        } else {
            raw.to_string()
        };
        let mut spans = vec![
            Span::styled(
                if active { "> " } else { "  " },
                Style::default().fg(Color::Cyan),
            ),
            Span::styled(
                format!(
                    "{:<10}",
                    match field {
                        McpField::Label => "Метка:",
                        McpField::Command => "Команда:",
                        McpField::Args => "Аргументы:",
                    }
                ),
                Style::default().fg(Color::Gray),
            ),
            Span::styled(
                value,
                Style::default().fg(if raw.is_empty() {
                    Color::DarkGray
                } else if active {
                    Color::White
                } else {
                    Color::Gray
                }),
            ),
        ];
        if active {
            spans.push(Span::styled("▏", Style::default().bg(Color::Cyan)));
        }
        Line::from(spans)
    };

    let lines = vec![
        field_line(McpField::Label, "например memory"),
        field_line(McpField::Command, "например npx"),
        field_line(McpField::Args, "-y @modelcontextprotocol/server-memory"),
        Line::from(""),
        Line::from(Span::styled(
            "Таб/↑↓ — поле · Enter — сохранить · Esc — отмена",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "Аргументы разделяются пробелами. Токены берутся из окружения.",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Добавить MCP-сервер ")
        .border_style(Style::default().fg(Color::Cyan));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn draw_footer(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let hint = match app.tab {
        Tab::Chat if app.chat_focused => "Enter отправить · Esc выйти из ввода · Backspace удалить",
        Tab::Chat => "i/Enter ввод · ↑↓/PgUp/PgDn прокрутка · End низ · c очистить · Tab API",
        Tab::Api if app.api_focus == ApiFocus::Body => {
            "↑↓/PgUp/PgDn тело · Home/End · ←→ запрос/ответ · Tab/Esc к списку"
        }
        Tab::Api => "↑↓ выбрать · Tab/Enter к телу · ←→ сторона · c очистить · 1 чат",
        Tab::Mcp if app.mcp_form.is_some() => "Tab/↑↓ поле · Enter сохранить · Esc отмена",
        Tab::Mcp if app.mcp_delete_confirm => "y — удалить сервер · n/Esc — отмена",
        Tab::Mcp if app.mcp_focus == McpFocus::Tools => {
            "↑↓/PgUp/PgDn прокрутка инструментов · Tab к JSON · Esc к списку"
        }
        Tab::Mcp if app.mcp_focus == McpFocus::Config => {
            "↑↓/PgUp/PgDn прокрутка JSON · Tab к списку · Esc к списку"
        }
        Tab::Mcp => {
            "↑↓ выбор · Enter вкл/выкл · a добавить · d удалить · Tab фокус (список/инструменты/JSON)"
        }
        Tab::Scheduler if app.scheduler_editing => {
            "ввод текста · Enter завершить · Esc выйти · Tab сменить поле"
        }
        Tab::Scheduler if app.scheduler_delete_confirm => "y — удалить задачу · n/Esc — отмена",
        Tab::Scheduler => {
            "↑↓ выбор · a добавить · d удалить · Enter редактировать/запустить · s старт/стоп · r сейчас · l MCP"
        }
        Tab::Pipeline if app.pipeline_focus == PipelineFocus::Tools => {
            "↑↓ выбрать инструмент · Enter: вкл → выкл → пусто → ошибка · Tab к кнопкам"
        }
        Tab::Pipeline if app.pipeline_focus == PipelineFocus::Controls => {
            "←→ выбрать кнопку · Enter нажать · r запуск · p пауза/продолжить · x сброс"
        }
        Tab::Pipeline => {
            "↑↓ выбрать шаг · PgUp/PgDn детали · r запуск · p пауза · x сброс · Tab фокус"
        }
    };
    let first = match &app.banner {
        Some((message, true)) => Line::from(Span::styled(
            format!(" {message}"),
            Style::default().fg(Color::Red),
        )),
        Some((message, false)) => Line::from(Span::styled(
            format!(" {message}"),
            Style::default().fg(Color::Green),
        )),
        None => Line::from(Span::styled(
            format!(" {hint}"),
            Style::default().fg(Color::DarkGray),
        )),
    };
    let second = if app.busy {
        " q/Ctrl+C выход · идёт запрос к модели"
    } else if app.scheduler.jobs.iter().any(|job| job.busy) {
        " q выход · идёт фоновая задача · 1 Чат · 2 API · 3 MCP · 4 Планировщик · 5 Пайплайн"
    } else {
        " q выход · 1 Чат · 2 API · 3 MCP · 4 Планировщик · 5 Пайплайн"
    };
    frame.render_widget(
        Paragraph::new(vec![
            first,
            Line::from(Span::styled(second, Style::default().fg(Color::DarkGray))),
        ]),
        area,
    );
}

/// Подсветка JSON: ключи, строки, числа и литералы получают разные цвета.
/// Исходный текст сохраняется посимвольно, меняются только стили.
fn highlight_json_text(text: &str) -> Vec<Line<'static>> {
    text.lines().map(highlight_json_line).collect()
}

fn highlight_json_line(line: &str) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut plain = String::new();
    let mut rest = line;
    while !rest.is_empty() {
        let ch = rest.chars().next().expect("rest не пуст");
        match ch {
            '"' => {
                flush_plain(&mut spans, &mut plain);
                let mut escaped = false;
                let mut end = ch.len_utf8();
                for (offset, symbol) in rest[end..].char_indices() {
                    end = ch.len_utf8() + offset + symbol.len_utf8();
                    if escaped {
                        escaped = false;
                    } else if symbol == '\\' {
                        escaped = true;
                    } else if symbol == '"' {
                        break;
                    }
                }
                let token = &rest[..end];
                let is_key = rest[end..].trim_start().starts_with(':');
                spans.push(Span::styled(
                    token.to_string(),
                    if is_key {
                        json_key_style()
                    } else {
                        json_string_style()
                    },
                ));
                rest = &rest[end..];
            }
            '{' | '}' | '[' | ']' | ',' | ':' => {
                flush_plain(&mut spans, &mut plain);
                spans.push(Span::styled(
                    ch.to_string(),
                    Style::default().fg(Color::DarkGray),
                ));
                rest = &rest[ch.len_utf8()..];
            }
            '0'..='9' | '-' => {
                flush_plain(&mut spans, &mut plain);
                let end = rest
                    .char_indices()
                    .take_while(|(_, symbol)| {
                        symbol.is_ascii_digit() || matches!(symbol, '-' | '+' | '.' | 'e' | 'E')
                    })
                    .map(|(offset, symbol)| offset + symbol.len_utf8())
                    .last()
                    .unwrap_or(ch.len_utf8());
                spans.push(Span::styled(rest[..end].to_string(), json_number_style()));
                rest = &rest[end..];
            }
            't' | 'f' | 'n' => {
                if let Some(literal) = ["true", "false", "null"]
                    .into_iter()
                    .find(|literal| rest.starts_with(literal))
                {
                    flush_plain(&mut spans, &mut plain);
                    spans.push(Span::styled(
                        literal.to_string(),
                        Style::default().fg(Color::Magenta),
                    ));
                    rest = &rest[literal.len()..];
                } else {
                    plain.push(ch);
                    rest = &rest[ch.len_utf8()..];
                }
            }
            _ => {
                plain.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    flush_plain(&mut spans, &mut plain);
    Line::from(spans)
}

fn flush_plain(spans: &mut Vec<Span<'static>>, plain: &mut String) {
    if !plain.is_empty() {
        spans.push(Span::raw(std::mem::take(plain)));
    }
}

fn json_key_style() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

fn json_string_style() -> Style {
    Style::default().fg(Color::Green)
}

fn json_number_style() -> Style {
    Style::default().fg(Color::Yellow)
}

fn push_text(lines: &mut Vec<Line<'static>>, text: &str, indent: usize) {
    let prefix = " ".repeat(indent);
    for line in text.lines() {
        lines.push(Line::from(format!("{prefix}{line}")));
    }
}

fn truncate(text: &str, limit: usize) -> String {
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

fn accent() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

pub fn render_for_test(frame: &mut ratatui::Frame, app: &mut App) {
    draw(frame, app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app() -> App {
        App::new(Settings::default(), ServerManager::empty())
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn five_tabs_exist() {
        assert_eq!(Tab::ALL.len(), 5);
        assert_eq!(Tab::Chat.number(), 1);
        assert_eq!(Tab::Api.number(), 2);
        assert_eq!(Tab::Mcp.number(), 3);
        assert_eq!(Tab::Scheduler.number(), 4);
        assert_eq!(Tab::Pipeline.number(), 5);
        assert_eq!(Tab::Mcp.title(), "MCP");
        assert_eq!(Tab::Scheduler.title(), "Планировщик");
        assert_eq!(Tab::Pipeline.title(), "Пайплайн");
    }

    #[test]
    fn scheduler_defaults_to_one_minute() {
        let app = app();
        assert_eq!(app.scheduler_interval, "1");
        assert_eq!(app.scheduler.len(), 1);
        let job = app.scheduler.selected().expect("задача по умолчанию");
        assert_eq!(job.interval_minutes, 1);
        assert!(!job.running);
        assert!(job.next_run_at.is_none());
    }

    #[test]
    fn tab_switch_and_input_are_pure_state() {
        let mut app = app();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.tab, Tab::Api);
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('1'))), Action::None);
        assert_eq!(app.tab, Tab::Chat);
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('i'))), Action::None);
        assert!(app.chat_focused);
        for ch in "2+2".chars() {
            assert_eq!(handle_key(&mut app, key(KeyCode::Char(ch))), Action::None);
        }
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::Send("2+2".into())
        );
    }

    #[test]
    fn mcp_tab_adds_server_without_network() {
        let mut app = app();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.tab = Tab::Mcp;
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('a'))), Action::None);
        assert!(app.mcp_form.is_some());
        for ch in "memory".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        handle_key(&mut app, key(KeyCode::Tab));
        for ch in "npx".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        handle_key(&mut app, key(KeyCode::Tab));
        for ch in "-y @modelcontextprotocol/server-memory".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert!(app.mcp_form.is_none());
        assert_eq!(app.servers.len(), 1);
        let entry = &app.servers.entries()[0];
        assert_eq!(entry.config.label, "memory");
        assert_eq!(entry.config.args.len(), 2);
        assert_eq!(entry.status(), "выключен");
        assert_eq!(app.mcp_selection, 0);
    }

    #[test]
    fn api_tab_uses_tab_for_body_focus() {
        let mut app = app();
        app.tab = Tab::Api;
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.api_focus, ApiFocus::Body);
        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.api_focus, ApiFocus::List);
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('1'))), Action::None);
        assert_eq!(app.tab, Tab::Chat);
    }

    #[test]
    fn mcp_tab_focus_cycles_and_scrolls_panels() {
        let mut app = app();
        app.tab = Tab::Mcp;
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(app.mcp_focus, McpFocus::List);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.mcp_focus, McpFocus::Tools);
        assert_eq!(handle_key(&mut app, key(KeyCode::PageDown)), Action::None);
        assert_eq!(app.mcp_scroll, 10);
        assert_eq!(handle_key(&mut app, key(KeyCode::Up)), Action::None);
        assert_eq!(app.mcp_scroll, 9);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.mcp_focus, McpFocus::Config);
        assert_eq!(handle_key(&mut app, key(KeyCode::PageDown)), Action::None);
        assert_eq!(app.mcp_config_scroll, 10);
        assert_eq!(handle_key(&mut app, key(KeyCode::Up)), Action::None);
        assert_eq!(app.mcp_config_scroll, 9);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.mcp_focus, McpFocus::List);
    }

    #[test]
    fn mouse_wheel_scrolls_mcp_panels() {
        let mut app = app();
        app.tab = Tab::Mcp;
        assert_eq!(app.mcp_focus, McpFocus::List);
        handle_mouse(&mut app, mouse(MouseEventKind::ScrollDown, 0, 0));
        assert_eq!(app.mcp_scroll, 3);
        handle_mouse(&mut app, mouse(MouseEventKind::ScrollUp, 0, 0));
        assert_eq!(app.mcp_scroll, 0);

        app.mcp_focus = McpFocus::Config;
        handle_mouse(&mut app, mouse(MouseEventKind::ScrollDown, 0, 0));
        assert_eq!(app.mcp_config_scroll, 3);
    }

    #[test]
    fn mcp_config_scroll_changes_rendered_text() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        for index in 0..6 {
            app.servers
                .add(ServerConfig {
                    label: format!("server-{index}"),
                    command: "npx".into(),
                    args: vec!["-y".into(), format!("@modelcontextprotocol/server-{index}")],
                    env: Default::default(),
                    auto_connect: false,
                })
                .unwrap();
        }
        app.tab = Tab::Mcp;
        app.mcp_focus = McpFocus::Config;
        let render = |terminal: &mut Terminal<TestBackend>, app: &mut App| {
            terminal.draw(|frame| render_for_test(frame, app)).unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<Vec<_>>()
                .join("")
        };
        let before = render(&mut terminal, &mut app);
        assert_eq!(
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)
            ),
            Action::None
        );
        let after = render(&mut terminal, &mut app);
        assert!(app.mcp_config_scroll > 0);
        assert_ne!(before, after);
    }

    #[test]
    fn json_highlight_preserves_text_and_colors_parts() {
        let line = highlight_json_line("  \"label\": \"github\",");
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(text, "  \"label\": \"github\",");

        let key = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "\"label\"")
            .expect("ключ");
        assert_eq!(key.style.fg, Some(Color::Cyan));
        let value = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "\"github\"")
            .expect("значение");
        assert_eq!(value.style.fg, Some(Color::Green));

        let number = highlight_json_line("  \"version\": 1,");
        assert!(
            number
                .spans
                .iter()
                .any(|span| span.content.as_ref() == "1" && span.style.fg == Some(Color::Yellow))
        );
        let literal = highlight_json_line("  \"auto_connect\": true");
        assert!(
            literal.spans.iter().any(
                |span| span.content.as_ref() == "true" && span.style.fg == Some(Color::Magenta)
            )
        );
    }

    #[test]
    fn finished_turn_replaces_history() {
        let mut app = app();
        app.begin_chat("привет".into());
        assert_eq!(app.history.len(), 1);
        app.finish_chat(TurnResult {
            final_text: "ответ".into(),
            history: vec![ChatMessage::user("привет"), ChatMessage::assistant("ответ")],
            exchanges: Vec::new(),
            usage: Default::default(),
            steps: 1,
        });
        assert_eq!(app.history.len(), 2);
        assert!(!app.busy);
        assert!(app.pending.is_none());
    }

    #[test]
    fn render_shows_five_tabs() {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("1 Чат"));
        assert!(text.contains("2 API"));
        assert!(text.contains("3 MCP"));
        assert!(text.contains("4 Планировщик"));
        assert!(text.contains("5 Пайплайн"));
        assert!(!text.contains("Память"));
        assert!(!text.contains("Настройки"));
    }

    #[test]
    fn mcp_tab_renders_servers_and_tools_hint() {
        let backend = TestBackend::new(120, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.servers
            .add(ServerConfig {
                label: "memory".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                env: Default::default(),
                auto_connect: false,
            })
            .unwrap();
        app.tab = Tab::Mcp;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("MCP-серверы"));
        assert!(text.contains("memory"));
        assert!(text.contains("npx"));
        assert!(text.contains("не подключён"));
    }

    #[test]
    fn mcp_tab_renders_config_json() {
        let backend = TestBackend::new(140, 60);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.servers
            .add(ServerConfig {
                label: "memory".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                env: Default::default(),
                auto_connect: false,
            })
            .unwrap();
        app.tab = Tab::Mcp;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Конфиг MCP (JSON)"));
        assert!(text.contains("\"version\""));
        assert!(text.contains("\"servers\""));
        assert!(text.contains("\"memory\""));
        assert!(text.contains("\"auto_connect\""));
    }

    #[test]
    fn api_tab_renders_request_body() {
        let backend = TestBackend::new(140, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.exchanges.push(Exchange {
            id: "1".into(),
            iteration: 1,
            started_at: "12:00:00".into(),
            duration_ms: 10,
            request: serde_json::json!({
                "model": "deepseek-chat",
                "messages": [{"role": "user", "content": "привет"}],
                "tools": [{"type": "function", "function": {"name": "calculate"}}]
            }),
            response: None,
            error: None,
            usage: Default::default(),
        });
        app.tab = Tab::Api;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Тело запроса"));
        assert!(text.contains("deepseek-chat"));
        assert!(text.contains("calculate"));
    }

    #[test]
    fn scheduler_tab_edits_task_interval_and_button() {
        let mut app = app();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

        assert_eq!(handle_key(&mut app, key(KeyCode::Char('4'))), Action::None);
        assert_eq!(app.tab, Tab::Scheduler);
        assert_eq!(app.scheduler_focus, SchedulerFocus::Task);

        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert!(app.scheduler_editing);
        for ch in "собирай новости по экономике".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert!(!app.scheduler_editing);
        assert_eq!(
            app.scheduler.selected().unwrap().task,
            "собирай новости по экономике"
        );

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.scheduler_focus, SchedulerFocus::Interval);
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(handle_key(&mut app, key(KeyCode::Backspace)), Action::None);
        for ch in "5".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.scheduler_interval, "5");
        assert_eq!(app.scheduler.selected().unwrap().interval_minutes, 5);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.scheduler_focus, SchedulerFocus::Button);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::SchedulerToggle
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('r'))),
            Action::SchedulerRunNow
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('l'))),
            Action::SchedulerReadLast
        );
    }

    #[test]
    fn scheduler_tab_adds_deletes_and_selects_jobs() {
        let mut app = app();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.tab = Tab::Scheduler;

        assert_eq!(handle_key(&mut app, key(KeyCode::Char('a'))), Action::None);
        assert_eq!(app.scheduler.len(), 2);
        assert_eq!(app.scheduler.selected, 1);
        assert!(app.scheduler_editing);
        for ch in "вторая задача".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch)));
        }
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.scheduler.selected().unwrap().task, "вторая задача");

        assert_eq!(handle_key(&mut app, key(KeyCode::Esc)), Action::None);
        assert_eq!(app.scheduler_focus, SchedulerFocus::List);
        assert_eq!(handle_key(&mut app, key(KeyCode::Up)), Action::None);
        assert_eq!(app.scheduler.selected, 0);
        assert_eq!(handle_key(&mut app, key(KeyCode::Down)), Action::None);
        assert_eq!(app.scheduler.selected, 1);

        assert_eq!(handle_key(&mut app, key(KeyCode::Char('d'))), Action::None);
        assert!(app.scheduler_delete_confirm);
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('y'))), Action::None);
        assert_eq!(app.scheduler.len(), 1);
        assert!(!app.scheduler_delete_confirm);
        assert_eq!(app.scheduler.selected_id(), Some(1));
    }

    #[test]
    fn scheduler_starts_multiple_jobs_independently() {
        let mut app = app();
        let first_id = app.scheduler.selected_id().unwrap();
        app.scheduler.selected_mut().unwrap().task = "собирай новости".into();
        app.scheduler_interval = "5".into();
        let (job_id, _, first_stop) = app.start_scheduler_job().unwrap();
        assert_eq!(job_id, first_id);

        let index = app.add_scheduler_job();
        assert_eq!(index, 1);
        let second_id = app.scheduler.selected_id().unwrap();
        assert_ne!(first_id, second_id);
        app.scheduler.selected_mut().unwrap().task = "следи за курсом".into();
        app.scheduler_interval = "1".into();
        let (job_id, _, second_stop) = app.start_scheduler_job().unwrap();
        assert_eq!(job_id, second_id);

        let first = app.scheduler.get(first_id).unwrap();
        let second = app.scheduler.get(second_id).unwrap();
        assert!(first.running);
        assert!(second.running);
        assert_eq!(first.interval_minutes, 5);
        assert_eq!(second.interval_minutes, 1);
        assert!(first.next_run_at.is_some());
        assert!(second.next_run_at.is_some());

        app.stop_scheduler_job(first_id);
        assert!(!app.scheduler.get(first_id).unwrap().running);
        assert!(app.scheduler.get(second_id).unwrap().running);
        assert!(first_stop.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!second_stop.load(std::sync::atomic::Ordering::Relaxed));

        app.stop_all_schedulers();
        assert!(!app.scheduler.get(second_id).unwrap().running);
        assert!(second_stop.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn scheduler_rejects_invalid_configuration() {
        let mut app = app();
        app.scheduler.selected_mut().unwrap().task = "задача".into();

        app.scheduler_interval = "0".into();
        assert!(app.start_scheduler_job().is_err());
        app.scheduler_interval = "abc".into();
        assert!(app.start_scheduler_job().is_err());
        app.scheduler_interval = "1".into();
        app.scheduler.selected_mut().unwrap().task = "   ".into();
        assert!(app.start_scheduler_job().is_err());
        assert!(!app.scheduler.selected().unwrap().running);
    }

    #[test]
    fn mouse_click_on_scheduler_button_returns_toggle() {
        let backend = TestBackend::new(140, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.tab = Tab::Scheduler;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let area = app.scheduler_button_area;
        assert!(area.width > 2 && area.height > 2);
        assert_eq!(
            handle_mouse(
                &mut app,
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    area.x + 1,
                    area.y + 1
                )
            ),
            Action::SchedulerToggle
        );
        assert_eq!(
            handle_mouse(&mut app, mouse(MouseEventKind::ScrollDown, 0, 0)),
            Action::None
        );
        assert_eq!(app.scheduler_scroll, 3);
    }

    #[test]
    fn scheduler_ticker_fires_and_stops() {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        spawn_scheduler_ticker(tx, stop.clone(), Duration::from_millis(50), 7, 11);

        match rx.recv_timeout(Duration::from_secs(2)).expect("первый тик") {
            AppEvent::SchedulerTick {
                job_id,
                generation,
                iteration,
            } => {
                assert_eq!(job_id, 7);
                assert_eq!(generation, 11);
                assert_eq!(iteration, 1);
            }
            other => panic!("неожиданное событие: {other:?}"),
        }
        match rx.recv_timeout(Duration::from_secs(2)).expect("второй тик") {
            AppEvent::SchedulerTick {
                job_id,
                generation,
                iteration,
            } => {
                assert_eq!(job_id, 7);
                assert_eq!(generation, 11);
                assert_eq!(iteration, 2);
            }
            other => panic!("неожиданное событие: {other:?}"),
        }

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(250));
        while rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(100));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn scheduler_tab_renders_configuration_and_result() {
        let backend = TestBackend::new(140, 42);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.tab = Tab::Scheduler;
        app.scheduler.selected_mut().unwrap().task = "собирай новости по экономике".into();
        app.scheduler.selected_mut().unwrap().last_result =
            Some("Экономика: главное за день.".into());
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Планировщик"));
        assert!(text.contains("Задачи"));
        assert!(text.contains("Текст задачи"));
        assert!(text.contains("Интервал (мин)"));
        assert!(text.contains("Запустить"));
        assert!(text.contains("собирай новости по экономике"));
        assert!(text.contains("Последний файл (MCP results)"));
        assert!(text.contains("MCP results:"));
        assert!(text.contains("Экономика: главное за день."));

        app.start_scheduler_job().unwrap();
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Остановить"));
        assert!(text.contains("работает"));
    }

    #[test]
    fn scheduler_tab_renders_multiple_jobs() {
        let backend = TestBackend::new(140, 42);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.tab = Tab::Scheduler;
        app.scheduler.selected_mut().unwrap().task = "первая задача".into();
        let second = app.add_scheduler_job();
        app.scheduler.jobs[second].task = "вторая задача".into();
        app.scheduler.jobs[second].interval_minutes = 7;
        app.select_scheduler_job(0);
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("#1"));
        assert!(text.contains("#2"));
        assert!(text.contains("первая задача"));
        assert!(text.contains("вторая задача"));
        assert!(text.contains("7 мин"));
    }

    #[test]
    fn pipeline_tab_switches_modes_and_controls() {
        let mut app = app();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(handle_key(&mut app, key(KeyCode::Char('5'))), Action::None);
        assert_eq!(app.tab, Tab::Pipeline);
        assert_eq!(app.pipeline_focus, PipelineFocus::Steps);
        assert_eq!(app.pipeline_tool_mode(0), ToolMode::Enabled);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.pipeline_focus, PipelineFocus::Tools);
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.pipeline_tool_mode(0), ToolMode::Disabled);
        assert_eq!(
            app.catalog.mode(app.pipeline_tool_name(0).unwrap()),
            ToolMode::Disabled
        );
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.pipeline_tool_mode(0), ToolMode::Empty);
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.pipeline_tool_mode(0), ToolMode::Error);
        assert_eq!(handle_key(&mut app, key(KeyCode::Enter)), Action::None);
        assert_eq!(app.pipeline_tool_mode(0), ToolMode::Enabled);

        assert_eq!(handle_key(&mut app, key(KeyCode::Tab)), Action::None);
        assert_eq!(app.pipeline_focus, PipelineFocus::Controls);
        app.pipeline_button = 0;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::PipelineRun
        );
        app.pipeline_button = 1;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::PipelinePause
        );
        app.pipeline_button = 2;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Action::PipelineReset
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('r'))),
            Action::PipelineRun
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('p'))),
            Action::PipelinePause
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('x'))),
            Action::PipelineReset
        );
    }

    #[test]
    fn pipeline_begin_pause_resume_and_reset() {
        let mut app = app();
        let control = app.begin_pipeline().unwrap();
        assert_eq!(app.pipeline.status, PipelineStatus::Running);
        assert!(app.pipeline.is_active());
        assert!(app.begin_pipeline().is_err());

        assert!(app.toggle_pipeline_pause().unwrap());
        assert_eq!(app.pipeline.status, PipelineStatus::Paused);
        assert!(control.is_paused());
        assert!(!app.toggle_pipeline_pause().unwrap());
        assert_eq!(app.pipeline.status, PipelineStatus::Running);
        assert!(!control.is_paused());

        app.reset_pipeline();
        assert_eq!(app.pipeline.status, PipelineStatus::Idle);
        assert!(control.is_cancelled());
        assert!(app.pipeline.steps.iter().all(|step| {
            step.status == pipeline::StepStatus::Pending && step.started_at.is_none()
        }));
    }

    #[test]
    fn pipeline_events_render_steps_tools_and_details() {
        let backend = TestBackend::new(150, 48);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.tab = Tab::Pipeline;
        app.begin_pipeline().unwrap();
        app.apply_pipeline_event(PipelineEvent::StepStarted {
            index: 0,
            detail: "news_search · экономика · последние 24 часа".into(),
        });
        app.apply_pipeline_event(PipelineEvent::StepLog {
            index: 0,
            line: "ВВП вырос на 3% — Мок".into(),
        });
        app.apply_pipeline_event(PipelineEvent::StepFinished {
            index: 0,
            ok: true,
            detail: "найдено новостей: 1".into(),
            error: None,
        });
        app.apply_pipeline_event(PipelineEvent::StepStarted {
            index: 1,
            detail: "news_summarize · статей: 1".into(),
        });
        app.toggle_pipeline_pause().unwrap();
        app.pipeline.selected_step = 0;

        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Пайплайн MCP"));
        assert!(text.contains("Поиск новостей по экономике"));
        assert!(text.contains("Саммари каждой новости"));
        assert!(text.contains("Сохранение саммари"));
        assert!(text.contains("news_search"));
        assert!(text.contains("news_summarize"));
        assert!(text.contains("results_save"));
        assert!(text.contains("пусто"));
        assert!(text.contains("ошибка"));
        assert!(text.contains("Запустить"));
        assert!(text.contains("Продолжить"));
        assert!(text.contains("Сброс"));
        assert!(text.contains("пауза"));
        assert!(text.contains("Детали шага 1"));
        assert!(text.contains("ВВП вырос"));
    }

    #[test]
    fn mouse_click_on_pipeline_run_button() {
        let backend = TestBackend::new(150, 48);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.tab = Tab::Pipeline;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let area = app.pipeline_button_areas[0];
        assert!(area.width > 2 && area.height > 2);
        assert_eq!(
            handle_mouse(
                &mut app,
                mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    area.x + 1,
                    area.y + 1
                )
            ),
            Action::PipelineRun
        );
        assert_eq!(app.pipeline_focus, PipelineFocus::Controls);
        assert_eq!(app.pipeline_button, 0);
    }

    #[test]
    fn pipeline_calls_are_visible_in_api_tab() {
        let backend = TestBackend::new(160, 44);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = app();
        app.push_exchange(pipeline_start_exchange(1, Local::now()));
        let arguments = json!({"query": "экономика", "language": "ru"});
        app.push_exchange(pipeline_call_exchange(
            1,
            pipeline::SEARCH_TOOL,
            &arguments,
            &Ok(json!({"articles": [{"title": "ВВП вырос"}]})),
            "12:00:00".into(),
            17,
        ));
        assert!(is_pipeline_exchange(&app.exchanges[1]));
        assert_eq!(app.exchanges[1].request["pipeline"]["step"], 1);
        assert_eq!(
            app.exchanges[1].response.as_ref().unwrap()["result"]["articles"][0]["title"],
            "ВВП вырос"
        );

        app.tab = Tab::Api;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Журнал API: модель и пайплайн"));
        assert!(text.contains("пайплайн · шаг 1"));
        assert!(text.contains("источник: пайплайн MCP"));
        assert!(text.contains("news_search"));
        assert!(text.contains("Аргументы MCP-вызова"));
        assert!(text.contains("экономика"));

        app.api_side = ApiSide::Response;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Результат MCP-вызова"));
        assert!(text.contains("ВВП вырос"));

        app.api_selection = 0;
        app.api_side = ApiSide::Request;
        terminal
            .draw(|frame| render_for_test(frame, &mut app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("пайплайн · запуск"));
        assert!(text.contains("Описание пайплайна"));
        assert!(text.contains("HTTP-запроса к модели нет"));
    }

    #[test]
    fn pipeline_tool_logger_sends_exchange_to_api_journal() {
        let (tx, rx) = mpsc::channel();
        let logger = PipelineToolLogger {
            catalog: ToolCatalog::local_only(),
            tx,
            generation: 7,
            run_number: 2,
        };
        let result = logger.invoke("calculate", &json!({"expression": "2+2"}));
        assert_eq!(result.unwrap()["result"], 4.0);
        match rx
            .recv_timeout(Duration::from_secs(2))
            .expect("событие API")
        {
            AppEvent::PipelineApi {
                generation,
                exchange,
            } => {
                assert_eq!(generation, 7);
                assert_eq!(exchange.request["pipeline"]["run"], 2);
                assert_eq!(exchange.request["tool"], "calculate");
                assert_eq!(exchange.request["arguments"]["expression"], "2+2");
                assert_eq!(exchange.response.unwrap()["result"]["result"], 4.0);
                assert!(exchange.error.is_none());
            }
            other => panic!("неожиданное событие: {other:?}"),
        }
    }

    #[test]
    fn failed_pipeline_call_exchange_has_error_status() {
        let exchange = pipeline_call_exchange(
            3,
            pipeline::SUMMARIZE_TOOL,
            &json!({"title": "Новость"}),
            &Err("саммари недоступно".into()),
            "12:00:01".into(),
            5,
        );
        assert_eq!(exchange.status(), "error");
        assert_eq!(exchange.error.as_deref(), Some("саммари недоступно"));
        assert_eq!(exchange.request["pipeline"]["step"], 2);
        assert_eq!(
            exchange.request["pipeline"]["step_title"],
            "Саммари каждой новости"
        );
    }
}
