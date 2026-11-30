//! Локальный MCP-сервер файлов результатов планировщика.
//!
//! Запускается по stdio командой `lab16 results-mcp`. Работает только внутри
//! каталога `scheduler-results/` (или `LAB18_SCHEDULER_DIR`) и даёт три
//! инструмента:
//!
//! - `results_save` — сохранить Markdown/текст в файл;
//! - `results_read` — прочитать файл по имени;
//! - `results_list` — перечислить сохранённые файлы.
//!
//! Приложение не пишет и не читает результаты напрямую: и планировщик, и
//! TUI ходят в этот каталог через MCP.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local, Utc};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, JsonObject,
    ListToolsResult, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};

use crate::catalog::ToolCatalog;
use crate::scheduler;

pub const SAVE_TOOL: &str = "results_save";
pub const READ_TOOL: &str = "results_read";
pub const LIST_TOOL: &str = "results_list";
const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_LIST_LIMIT: usize = 500;
const MAX_NAME_LEN: usize = 200;

/// MCP-сервер, ограниченный одним каталогом результатов.
pub struct ResultsMcpServer {
    root: PathBuf,
    /// Сериализует запись, чтобы параллельные задачи не выбрали одно имя файла.
    write_lock: std::sync::Mutex<()>,
}

impl ResultsMcpServer {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            write_lock: std::sync::Mutex::new(()),
        }
    }

    pub fn from_env() -> Self {
        Self::new(scheduler::results_dir())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn tool_specs() -> Vec<Tool> {
        vec![
            Tool::new(
                "results_save",
                "Сохранить данные в файл внутри scheduler-results. \
                 Если файл с таким именем уже есть и overwrite=false, \
                 к имени добавляется числовой суффикс. Возвращает имя, \
                 путь и размер сохранённого файла.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Имя файла без каталогов, например 2026-11-30_12-00-00.md"
                        },
                        "content": {
                            "type": "string",
                            "description": "Содержимое файла (Markdown или обычный текст)"
                        },
                        "overwrite": {
                            "type": "boolean",
                            "default": false,
                            "description": "Перезаписать существующий файл вместо создания копии"
                        }
                    },
                    "required": ["name", "content"]
                })),
            )
            .with_title("Сохранить результат"),
            Tool::new(
                "results_read",
                "Прочитать текстовый файл из scheduler-results по имени. \
                 Возвращает имя, путь, размер и содержимое.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Имя файла внутри scheduler-results"
                        }
                    },
                    "required": ["name"]
                })),
            )
            .with_title("Прочитать результат"),
            Tool::new(
                "results_list",
                "Перечислить сохранённые файлы в scheduler-results, \
                 начиная с самых новых.",
                input_schema(json!({
                    "type": "object",
                    "properties": {
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": MAX_LIST_LIMIT,
                            "default": DEFAULT_LIST_LIMIT,
                            "description": "Сколько файлов вернуть"
                        }
                    }
                })),
            )
            .with_title("Список результатов"),
        ]
    }

    async fn run_tool(&self, name: &str, args: &JsonObject) -> CallToolResult {
        match name {
            SAVE_TOOL => match self.save(args) {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            READ_TOOL => match self.read(args) {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            LIST_TOOL => match self.list(args) {
                Ok(value) => CallToolResult::structured(value),
                Err(error) => tool_error(error),
            },
            other => tool_error(format!("неизвестный инструмент «{other}»")),
        }
    }

    fn save(&self, args: &JsonObject) -> Result<Value, String> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let requested = normalize_name(required_string(args, "name")?)?;
        let content = required_text(args, "content")?;
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        std::fs::create_dir_all(&self.root).map_err(|error| {
            format!(
                "не удалось создать каталог результатов {}: {error}",
                self.root.display()
            )
        })?;

        let (name, overwritten) = if overwrite {
            let path = self.root.join(&requested);
            (requested, path.exists())
        } else {
            (self.next_free_name(&requested), false)
        };
        let path = self.root.join(&name);
        std::fs::write(&path, content.as_bytes())
            .map_err(|error| format!("не удалось записать {}: {error}", path.display()))?;

        Ok(json!({
            "name": name,
            "path": path.display().to_string(),
            "bytes": content.len(),
            "overwritten": overwritten,
        }))
    }

    fn read(&self, args: &JsonObject) -> Result<Value, String> {
        let name = normalize_name(required_string(args, "name")?)?;
        let path = self.root.join(&name);
        let content = std::fs::read_to_string(&path)
            .map_err(|error| format!("не удалось прочитать {}: {error}", path.display()))?;
        Ok(json!({
            "name": name,
            "path": path.display().to_string(),
            "bytes": content.len(),
            "content": content,
        }))
    }

    fn list(&self, args: &JsonObject) -> Result<Value, String> {
        let limit = optional_usize(args, "limit")?.unwrap_or(DEFAULT_LIST_LIMIT);
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(format!("limit должен быть в диапазоне 1..{MAX_LIST_LIMIT}"));
        }
        let mut files: Vec<(String, u64, String)> = Vec::new();
        if self.root.exists() {
            let entries = std::fs::read_dir(&self.root).map_err(|error| {
                format!(
                    "не удалось прочитать каталог {}: {error}",
                    self.root.display()
                )
            })?;
            for entry in entries {
                let entry = entry.map_err(|error| error.to_string())?;
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let metadata = entry.metadata().map_err(|error| error.to_string())?;
                let modified = metadata
                    .modified()
                    .ok()
                    .map(|time| {
                        let utc: DateTime<Utc> = time.into();
                        utc.with_timezone(&Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                files.push((name, metadata.len(), modified));
            }
        }
        files.sort_by(|left, right| right.2.cmp(&left.2));
        let total = files.len();
        let items: Vec<Value> = files
            .into_iter()
            .take(limit)
            .map(|(name, bytes, modified)| {
                json!({"name": name, "bytes": bytes, "modified": modified})
            })
            .collect();
        Ok(json!({
            "directory": self.root.display().to_string(),
            "total": total,
            "returned": items.len(),
            "files": items,
        }))
    }

    fn next_free_name(&self, requested: &str) -> String {
        let path = Path::new(requested);
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("md");
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(requested);
        let mut candidate = requested.to_string();
        let mut suffix = 2u32;
        while self.root.join(&candidate).exists() {
            candidate = format!("{stem}-{suffix}.{extension}");
            suffix += 1;
        }
        candidate
    }
}

impl ServerHandler for ResultsMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "results-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Локальный MCP-сервер файлов планировщика. Работает только \
                 внутри scheduler-results. Инструменты: results_save, \
                 results_read, results_list.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(Self::tool_specs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = request.arguments.unwrap_or_default();
        Ok(self.run_tool(&request.name, &args).await.into())
    }
}

/// Запускает stdio MCP-сервер до закрытия соединения клиентом.
pub fn serve() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("lab18-results-mcp")
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let server = ResultsMcpServer::from_env();
        let service = server
            .serve(rmcp::transport::stdio_pipes())
            .await
            .map_err(|error| error.to_string())?;
        service.waiting().await.map_err(|error| error.to_string())?;
        Ok(())
    })
}

/// Данные сохранённого файла, полученные через MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFile {
    pub name: String,
    pub bytes: usize,
}

/// Данные прочитанного файла, полученные через MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFile {
    pub name: String,
    pub content: String,
    pub bytes: usize,
}

/// Подключён ли MCP-сервер результатов (по наличию инструментов в каталоге).
pub fn is_ready(catalog: &ToolCatalog) -> bool {
    catalog.contains(SAVE_TOOL) && catalog.contains(READ_TOOL)
}

pub fn save_via_mcp(catalog: &ToolCatalog, name: &str, content: &str) -> Result<SavedFile, String> {
    let value = call(
        catalog,
        SAVE_TOOL,
        &json!({"name": name, "content": content}),
    )?;
    Ok(SavedFile {
        name: value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "results_save не вернул имя файла".to_string())?
            .to_string(),
        bytes: value.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize,
    })
}

pub fn read_via_mcp(catalog: &ToolCatalog, name: &str) -> Result<ReadFile, String> {
    let value = call(catalog, READ_TOOL, &json!({"name": name}))?;
    Ok(ReadFile {
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_string(),
        content: value
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| "results_read не вернул содержимое файла".to_string())?
            .to_string(),
        bytes: value.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize,
    })
}

fn call(catalog: &ToolCatalog, tool: &str, args: &Value) -> Result<Value, String> {
    if !catalog.contains(tool) {
        return Err(format!(
            "MCP-сервер results не подключён: инструмент «{tool}» недоступен. \
             Включите сервер results на вкладке 3 MCP."
        ));
    }
    let value = catalog.execute(tool, args);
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
            .unwrap_or("неизвестная ошибка MCP");
        return Err(message.to_string());
    }
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(error.to_string());
    }
    Ok(value)
}

fn input_schema(value: Value) -> Arc<JsonObject> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => Arc::new(JsonObject::new()),
    }
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": message.into() }))
}

fn required_string(args: &JsonObject, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("параметр «{key}» обязателен"))
}

fn required_text(args: &JsonObject, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("параметр «{key}» обязателен"))
}

fn optional_usize(args: &JsonObject, key: &str) -> Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| format!("параметр «{key}» должен быть целым числом")),
    }
}

/// Имя файла не должно выходить за пределы каталога результатов.
fn normalize_name(raw: String) -> Result<String, String> {
    if raw.is_empty() {
        return Err("имя файла не может быть пустым".into());
    }
    if raw.chars().count() > MAX_NAME_LEN {
        return Err(format!("имя файла длиннее {MAX_NAME_LEN} символов"));
    }
    if raw.chars().any(|ch| ch.is_control()) {
        return Err("имя файла содержит управляющий символ".into());
    }
    if raw == "."
        || raw == ".."
        || raw.contains("..")
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.starts_with('.')
    {
        return Err(format!(
            "недопустимое имя файла «{raw}»: используйте только имя внутри scheduler-results"
        ));
    }
    if Path::new(&raw).extension().is_none() {
        Ok(format!("{raw}.md"))
    } else {
        Ok(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> JsonObject {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn exposes_file_tools() {
        let names: Vec<String> = ResultsMcpServer::tool_specs()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(names, vec![SAVE_TOOL, READ_TOOL, LIST_TOOL]);
    }

    #[test]
    fn rejects_path_traversal_and_hidden_names() {
        for name in ["../secret.md", "/etc/passwd", r"a\b.md", ".hidden", "a:b"] {
            assert!(
                normalize_name(name.to_string()).is_err(),
                "должно быть отклонено: {name}"
            );
        }
        assert_eq!(normalize_name("report".into()).unwrap(), "report.md");
        assert_eq!(normalize_name("report.md".into()).unwrap(), "report.md");
    }

    #[test]
    fn save_read_and_list_roundtrip() {
        let directory = tempfile::tempdir().unwrap();
        let server = ResultsMcpServer::new(directory.path());
        let saved = server
            .save(&args(json!({
                "name": "2026-11-30_12-00-00.md",
                "content": "# Результат\n\nТекст"
            })))
            .unwrap();
        assert_eq!(saved["name"], "2026-11-30_12-00-00.md");
        assert!(saved["bytes"].as_u64().unwrap() > 0);

        let read = server
            .read(&args(json!({"name": "2026-11-30_12-00-00.md"})))
            .unwrap();
        assert_eq!(read["content"], "# Результат\n\nТекст");

        let duplicate = server
            .save(&args(json!({
                "name": "2026-11-30_12-00-00.md",
                "content": "второй"
            })))
            .unwrap();
        assert_eq!(duplicate["name"], "2026-11-30_12-00-00-2.md");

        let listed = server.list(&args(json!({}))).unwrap();
        assert_eq!(listed["total"], 2);
        assert_eq!(listed["files"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn overwrite_replaces_file() {
        let directory = tempfile::tempdir().unwrap();
        let server = ResultsMcpServer::new(directory.path());
        server
            .save(&args(json!({"name": "a.md", "content": "старое"})))
            .unwrap();
        let saved = server
            .save(&args(json!({
                "name": "a.md",
                "content": "новое",
                "overwrite": true
            })))
            .unwrap();
        assert_eq!(saved["name"], "a.md");
        assert_eq!(saved["overwritten"], true);
        let read = server.read(&args(json!({"name": "a.md"}))).unwrap();
        assert_eq!(read["content"], "новое");
    }

    #[test]
    fn read_missing_file_returns_error() {
        let directory = tempfile::tempdir().unwrap();
        let server = ResultsMcpServer::new(directory.path());
        assert!(server.read(&args(json!({"name": "nope.md"}))).is_err());
    }

    #[test]
    fn concurrent_saves_get_unique_names() {
        use std::collections::HashSet;
        use std::sync::Arc;

        let directory = tempfile::tempdir().unwrap();
        let server = Arc::new(ResultsMcpServer::new(directory.path()));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let server = server.clone();
                std::thread::spawn(move || {
                    server
                        .save(&args(json!({"name": "same.md", "content": "x"})))
                        .unwrap()["name"]
                        .as_str()
                        .unwrap()
                        .to_string()
                })
            })
            .collect();
        let names: HashSet<String> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(names.len(), 8);
        let files = std::fs::read_dir(directory.path()).unwrap().count();
        assert_eq!(files, 8);
    }

    #[tokio::test]
    async fn unknown_tool_returns_error() {
        let directory = tempfile::tempdir().unwrap();
        let server = ResultsMcpServer::new(directory.path());
        let result = server.run_tool("nope", &JsonObject::new()).await;
        assert_eq!(result.is_error, Some(true));
    }
}
