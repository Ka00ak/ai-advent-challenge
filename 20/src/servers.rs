//! Реестр MCP-серверов и их подключений.
//!
//! Конфигурация хранится в JSON-файле `mcp-servers.json` рядом с проектом
//! (переопределяется `LAB17_MCP_CONFIG`). Сам процесс сервера запускается
//! только по команде пользователя или для записей с `auto_connect: true`.
//! Состояние подключения и список инструментов живут в памяти: в файл
//! попадают только команда запуска и аргументы, но не токены.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::catalog::ToolCatalog;
use crate::mcp::{McpClient, McpConfig};
use crate::tools::LocalToolRegistry;

/// Описание одного MCP-сервера из конфигурации.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Дополнительные переменные окружения. Токены сюда лучше не записывать:
    /// сервер наследует окружение процесса.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Подключать при старте TUI/CLI.
    #[serde(default)]
    pub auto_connect: bool,
}

impl ServerConfig {
    /// GitHub MCP с учётом переменных `LAB16_MCP_*`.
    /// Токен не копируется в конфигурацию: дочерний процесс наследует
    /// окружение приложения, поэтому `save()` не запишет секрет на диск.
    pub fn github() -> Self {
        let config = McpConfig::github();
        Self {
            label: config.label,
            command: config.command,
            args: config.args,
            env: BTreeMap::new(),
            auto_connect: true,
        }
    }

    /// Локальный MCP-сервер файлов планировщика.
    pub fn results() -> Self {
        Self {
            label: "results".into(),
            command: "{exe}".into(),
            args: vec!["results-mcp".into()],
            env: BTreeMap::new(),
            auto_connect: true,
        }
    }

    /// Локальный NewsAPI MCP-сервер.
    pub fn news() -> Self {
        Self {
            label: "news".into(),
            command: "{exe}".into(),
            args: vec!["news-mcp".into()],
            env: BTreeMap::new(),
            auto_connect: true,
        }
    }

    pub fn command_line(&self) -> String {
        let mut parts = vec![expand_exe(&self.command)];
        parts.extend(self.args.iter().map(|arg| expand_exe(arg)));
        parts.join(" ")
    }

    pub fn to_mcp_config(&self) -> McpConfig {
        McpConfig {
            label: self.label.clone(),
            command: expand_exe(&self.command),
            args: self.args.iter().map(|arg| expand_exe(arg)).collect(),
            env: self
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            cwd: None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.label.trim().is_empty() {
            return Err("метка сервера не может быть пустой".into());
        }
        if self.command.trim().is_empty() {
            return Err("команда запуска не может быть пустой".into());
        }
        Ok(())
    }
}

/// Состояние одного сервера в текущем запуске приложения.
#[derive(Debug, Clone)]
pub struct ServerEntry {
    pub config: ServerConfig,
    pub client: Option<Arc<McpClient>>,
    pub error: Option<String>,
    pub connecting: bool,
}

impl ServerEntry {
    pub fn new(config: ServerConfig) -> Self {
        Self {
            config,
            client: None,
            error: None,
            connecting: false,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn status(&self) -> &'static str {
        if self.connecting {
            "подключение…"
        } else if self.client.is_some() {
            "подключён"
        } else if self.error.is_some() {
            "ошибка"
        } else {
            "выключен"
        }
    }

    pub fn tool_count(&self) -> usize {
        self.client
            .as_ref()
            .map(|client| client.tools().len())
            .unwrap_or(0)
    }

    pub fn server_name(&self) -> Option<String> {
        self.client.as_ref().map(|client| {
            format!(
                "{} {} · протокол {}",
                client.server().name,
                client.server().version,
                client.server().protocol
            )
        })
    }
}

/// Реестр серверов вместе с каталогом локальных инструментов.
pub struct ServerManager {
    path: Option<PathBuf>,
    entries: Vec<ServerEntry>,
    local: LocalToolRegistry,
}

impl ServerManager {
    /// Пустой реестр без чтения диска. Используется в тестах и при `--no-mcp`.
    pub fn empty() -> Self {
        Self {
            path: None,
            entries: Vec::new(),
            local: LocalToolRegistry::day6(),
        }
    }

    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
            ..Self::empty()
        }
    }

    /// Читает конфигурацию. Если файла нет — возвращает встроенный GitHub MCP.
    /// Ошибку разбора не скрывает: она уходит в предупреждение TUI.
    pub fn load(path: Option<PathBuf>) -> (Self, Option<String>) {
        let Some(path) = path else {
            return (Self::empty(), None);
        };
        let (mut configs, warning) = match read_configs(&path) {
            Ok(Some(configs)) => (configs, None),
            Ok(None) => (default_configs(), None),
            Err(error) => (
                default_configs(),
                Some(format!(
                    "не удалось прочитать {}: {error}; используется встроенный набор GitHub, news и results",
                    path.display()
                )),
            ),
        };
        apply_github_env(&mut configs);
        let manager = Self {
            path: Some(path),
            entries: configs.into_iter().map(ServerEntry::new).collect(),
            local: LocalToolRegistry::day6(),
        };
        (manager, warning)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn entries(&self) -> &[ServerEntry] {
        &self.entries
    }

    pub fn entry(&self, index: usize) -> Option<&ServerEntry> {
        self.entries.get(index)
    }

    pub fn entry_mut(&mut self, index: usize) -> Option<&mut ServerEntry> {
        self.entries.get_mut(index)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn connected_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.is_connected())
            .count()
    }

    pub fn clients(&self) -> Vec<Arc<McpClient>> {
        self.entries
            .iter()
            .filter_map(|entry| entry.client.clone())
            .collect()
    }

    /// Каталог локальных инструментов + все подключённые MCP-серверы.
    pub fn catalog(&self) -> ToolCatalog {
        ToolCatalog::with_clients(self.local.clone(), self.clients())
    }

    /// Подключает сервер синхронно. В TUI вызывается из worker-потока.
    pub fn connect(&mut self, index: usize) -> Result<(), String> {
        let Some(entry) = self.entries.get_mut(index) else {
            return Err("сервер не найден".into());
        };
        entry.connecting = true;
        entry.error = None;
        let config = entry.config.to_mcp_config();
        match McpClient::connect(config) {
            Ok(client) => {
                entry.client = Some(Arc::new(client));
                entry.connecting = false;
                Ok(())
            }
            Err(error) => {
                entry.client = None;
                entry.connecting = false;
                entry.error = Some(error.to_string());
                Err(error.to_string())
            }
        }
    }

    /// Завершает асинхронное подключение, начатое в TUI.
    pub fn finish_connect(
        &mut self,
        label: &str,
        result: Result<Arc<McpClient>, String>,
    ) -> Option<usize> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.config.label == label)?;
        let entry = &mut self.entries[index];
        entry.connecting = false;
        match result {
            Ok(client) => {
                entry.client = Some(client);
                entry.error = None;
            }
            Err(error) => {
                entry.client = None;
                entry.error = Some(error);
            }
        }
        Some(index)
    }

    pub fn disconnect(&mut self, index: usize) -> bool {
        let Some(entry) = self.entries.get_mut(index) else {
            return false;
        };
        entry.client = None;
        entry.connecting = false;
        entry.error = None;
        true
    }

    /// Закрывает все MCP-соединения. Вызывается при выходе из TUI; каждый
    /// `McpClient` в `Drop` отменяет сервис и завершает дочерний процесс.
    pub fn disconnect_all(&mut self) {
        for entry in &mut self.entries {
            entry.client = None;
            entry.connecting = false;
        }
    }

    /// Подключает все серверы с `auto_connect`. Возвращает список ошибок.
    pub fn connect_auto(&mut self) -> Vec<String> {
        let indices: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.config.auto_connect && !entry.is_connected())
            .map(|(index, _)| index)
            .collect();
        let mut errors = Vec::new();
        for index in indices {
            if let Err(error) = self.connect(index) {
                let label = self.entries[index].config.label.clone();
                errors.push(format!("{label}: {error}"));
            }
        }
        errors
    }

    /// Добавляет сервер в память и сохраняет конфигурацию.
    pub fn add(&mut self, config: ServerConfig) -> Result<usize, String> {
        config.validate()?;
        if self
            .entries
            .iter()
            .any(|entry| entry.config.label.eq_ignore_ascii_case(&config.label))
        {
            return Err(format!("сервер «{}» уже есть", config.label));
        }
        self.entries.push(ServerEntry::new(config));
        Ok(self.entries.len() - 1)
    }

    /// Удаляет сервер вместе с активным соединением.
    pub fn remove(&mut self, index: usize) -> Result<ServerConfig, String> {
        if index >= self.entries.len() {
            return Err("сервер не найден".into());
        }
        if self.entries[index].connecting {
            return Err("дождитесь завершения подключения".into());
        }
        Ok(self.entries.remove(index).config)
    }

    /// Текущая конфигурация в том же виде, в каком её запишет `save()`.
    /// Используется вкладкой `3 MCP` для показа `mcp-servers.json`.
    pub fn config_json(&self) -> String {
        let file = ServerFile {
            version: 1,
            servers: self
                .entries
                .iter()
                .map(|entry| entry.config.clone())
                .collect(),
        };
        serde_json::to_string_pretty(&file)
            .unwrap_or_else(|error| format!("{{\"error\": \"{error}\"}}"))
    }

    /// Записывает конфигурацию на диск. Токены и состояние не сохраняются.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = ServerFile {
            version: 1,
            servers: self
                .entries
                .iter()
                .map(|entry| entry.config.clone())
                .collect(),
        };
        write_configs(path, &file)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ServerFile {
    version: u32,
    servers: Vec<ServerConfig>,
}

/// Серверы по умолчанию, если файла конфигурации ещё нет.
fn default_configs() -> Vec<ServerConfig> {
    vec![
        ServerConfig::github(),
        ServerConfig::news(),
        ServerConfig::results(),
    ]
}

/// `None` — файла нет. `Err` — файл есть, но не читается/не разбирается.
fn read_configs(path: &Path) -> Result<Option<Vec<ServerConfig>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let file: ServerFile =
        serde_json::from_str(&raw).map_err(|error| format!("некорректный JSON: {error}"))?;
    if file.servers.is_empty() {
        return Ok(None);
    }
    Ok(Some(file.servers))
}

fn write_configs(path: &Path, file: &ServerFile) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(file).map_err(|error| error.to_string())?;
    std::fs::write(path, format!("{text}\n")).map_err(|error| error.to_string())
}

/// Переменные `LAB16_MCP_COMMAND`/`LAB16_MCP_ARGS` перекрывают команду
/// встроенного GitHub-сервера, даже если `mcp-servers.json` уже существует.
fn apply_github_env(configs: &mut [ServerConfig]) {
    if !has_env("LAB16_MCP_COMMAND") && !has_env("LAB16_MCP_ARGS") {
        return;
    }
    let github = ServerConfig::github();
    if let Some(entry) = configs.iter_mut().find(|entry| entry.label == "github") {
        entry.command = github.command;
        entry.args = github.args;
    }
}

fn has_env(name: &str) -> bool {
    std::env::var(name)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

/// `{exe}` в команде/аргументах заменяется на текущий бинарник. Так
/// встроенный NewsAPI MCP-сервер (`lab16 news-mcp`) не зависит от пути
/// `target/debug/lab16` и работает и после `cargo run`, и после `cargo build`.
fn expand_exe(value: &str) -> String {
    if !value.contains("{exe}") {
        return value.to_string();
    }
    let exe = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "lab16".into());
    value.replace("{exe}", &exe)
}

/// `LAB17_MCP_CONFIG` → `mcp-servers.json` рядом с `Cargo.toml`, то есть
/// всегда внутри `17/`. Путь не зависит от текущего каталога запуска.
pub fn default_config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("LAB17_MCP_CONFIG")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
    {
        return path;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("mcp-servers.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_github() {
        let config = ServerConfig::github();
        assert_eq!(config.label, "github");
        assert!(!config.command.is_empty());
        assert!(config.auto_connect);

        let results = ServerConfig::results();
        assert_eq!(results.label, "results");
        assert_eq!(results.args, vec!["results-mcp"]);
        assert!(results.auto_connect);

        let news = ServerConfig::news();
        assert_eq!(news.label, "news");
        assert_eq!(news.args, vec!["news-mcp"]);
        assert!(news.auto_connect);
    }

    #[test]
    fn expands_exe_placeholder() {
        let config = ServerConfig {
            label: "news".into(),
            command: "{exe}".into(),
            args: vec!["news-mcp".into()],
            env: BTreeMap::new(),
            auto_connect: false,
        };
        let rendered = config.command_line();
        assert!(!rendered.contains("{exe}"));
        assert!(rendered.ends_with("news-mcp"));
        let mcp = config.to_mcp_config();
        assert!(!mcp.command.contains("{exe}"));
        assert_eq!(mcp.args, vec!["news-mcp"]);
    }

    #[test]
    fn project_config_is_valid() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("mcp-servers.json");
        let configs = read_configs(&path).unwrap().expect("mcp-servers.json");
        assert!(configs.iter().any(|config| config.label == "github"));
        assert!(configs.iter().any(|config| config.label == "news"));
        assert!(configs.iter().any(|config| config.label == "results"));
        assert!(
            configs
                .iter()
                .any(|config| config.args.iter().any(|arg| arg == "results-mcp"))
        );
        assert!(configs.iter().all(|config| !config.command.is_empty()));
    }

    #[test]
    fn config_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/mcp.json");
        let file = ServerFile {
            version: 1,
            servers: vec![
                ServerConfig {
                    label: "memory".into(),
                    command: "npx".into(),
                    args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                    env: BTreeMap::new(),
                    auto_connect: false,
                },
                ServerConfig::github(),
            ],
        };
        write_configs(&path, &file).unwrap();
        let loaded = read_configs(&path).unwrap().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].label, "memory");
        assert!(path.exists());
    }

    #[test]
    fn manager_adds_and_removes_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let (mut manager, warning) = ServerManager::load(Some(path.clone()));
        assert!(warning.is_none());
        assert_eq!(manager.len(), 3);
        assert!(
            manager
                .entries()
                .iter()
                .any(|entry| entry.config.label == "github")
        );
        assert!(
            manager
                .entries()
                .iter()
                .any(|entry| entry.config.label == "news")
        );
        assert!(
            manager
                .entries()
                .iter()
                .any(|entry| entry.config.label == "results")
        );
        let config = ServerConfig {
            label: "memory".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
            env: BTreeMap::new(),
            auto_connect: false,
        };
        let index = manager.add(config).unwrap();
        assert_eq!(index, 3);
        assert_eq!(manager.entries()[3].status(), "выключен");
        assert!(manager.add(ServerConfig::github()).is_err());
        manager.save().unwrap();
        let (reloaded, warning) = ServerManager::load(Some(path));
        assert!(warning.is_none());
        assert_eq!(reloaded.len(), 4);
        let mut manager = reloaded;
        let removed = manager.remove(3).unwrap();
        assert_eq!(removed.label, "memory");
        assert_eq!(manager.len(), 3);
    }

    #[test]
    fn config_json_tracks_entries_and_auto_connect() {
        let mut manager = ServerManager::empty();
        manager
            .add(ServerConfig {
                label: "memory".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-memory".into()],
                env: BTreeMap::new(),
                auto_connect: false,
            })
            .unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&manager.config_json()).expect("валидный JSON");
        assert_eq!(value["version"], 1);
        assert_eq!(value["servers"][0]["label"], "memory");
        assert_eq!(value["servers"][0]["auto_connect"], false);

        manager.entry_mut(0).unwrap().config.auto_connect = true;
        let value: serde_json::Value =
            serde_json::from_str(&manager.config_json()).expect("валидный JSON");
        assert_eq!(value["servers"][0]["auto_connect"], true);

        manager.remove(0).unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&manager.config_json()).expect("валидный JSON");
        assert_eq!(
            value["servers"].as_array().expect("servers — массив").len(),
            0
        );
    }

    #[test]
    fn failed_connect_keeps_entry_with_error() {
        let mut manager = ServerManager::empty();
        let index = manager
            .add(ServerConfig {
                label: "broken".into(),
                command: "/definitely/missing-lab17-server".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
                auto_connect: false,
            })
            .unwrap();
        assert!(manager.connect(index).is_err());
        let entry = manager.entry(index).unwrap();
        assert!(!entry.is_connected());
        assert_eq!(entry.status(), "ошибка");
        assert!(entry.error.is_some());
        assert!(manager.disconnect(index));
        assert_eq!(manager.entry(index).unwrap().status(), "выключен");
    }

    #[test]
    fn empty_manager_has_only_local_tools() {
        let manager = ServerManager::empty();
        let catalog = manager.catalog();
        assert_eq!(catalog.local_count(), 3);
        assert_eq!(catalog.mcp_count(), 0);
    }
}
