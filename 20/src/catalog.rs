//! Единый каталог инструментов: локальные из Дня 6 + инструменты всех MCP.
//! Именно этот каталог отдаёт схемы модели и маршрутизирует её выбор в нужное
//! соединение.
//!
//! У каждого инструмента есть режим (`ToolMode`). Режим `Disabled` убирает
//! схему из запроса к модели, а `Empty`/`Error` искусственно ломают цепочку:
//! это нужно, чтобы проверить, как ассистент и пайплайн останавливаются на
//! пустом результате или ошибке инструмента.
//!
//! Когда два сервера объявляют одинаковое имя, первый (а также локальный
//! инструмент) сохраняет короткое имя, а остальные получают квалификатор
//! `<метка>__<имя>`. Каталог хранит таблицу маршрутов, поэтому вызов уходит
//! ровно в то соединение, которое объявило этот инструмент.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::llm::{ToolSchema, ToolSource};
use crate::mcp::McpClient;
use crate::tools::LocalToolRegistry;

/// Режим инструмента, который задаётся вручную на вкладке «5 Пайплайн».
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolMode {
    /// Обычный вызов.
    #[default]
    Enabled,
    /// Инструмент скрыт от модели, а прямой вызов возвращает ошибку.
    Disabled,
    /// Успешный вызов с заведомо пустым результатом.
    Empty,
    /// Вызов сразу возвращает ошибку.
    Error,
}

impl ToolMode {
    pub const ALL: [ToolMode; 4] = [
        ToolMode::Enabled,
        ToolMode::Disabled,
        ToolMode::Empty,
        ToolMode::Error,
    ];

    pub fn next(self) -> Self {
        match self {
            ToolMode::Enabled => ToolMode::Disabled,
            ToolMode::Disabled => ToolMode::Empty,
            ToolMode::Empty => ToolMode::Error,
            ToolMode::Error => ToolMode::Enabled,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolMode::Enabled => "вкл",
            ToolMode::Disabled => "выкл",
            ToolMode::Empty => "пусто",
            ToolMode::Error => "ошибка",
        }
    }

    pub fn is_normal(self) -> bool {
        self == ToolMode::Enabled
    }
}

/// Маршрут вызова: в какое соединение и под каким именем отправлять.
#[derive(Debug, Clone, PartialEq, Eq)]
struct McpRoute {
    client_index: usize,
    label: String,
    original: String,
}

#[derive(Clone)]
pub struct ToolCatalog {
    local: LocalToolRegistry,
    mcp: Vec<Arc<McpClient>>,
    /// Все схемы до фильтрации режимами. Имена уже разрулены.
    base_schemas: Vec<ToolSchema>,
    routes: HashMap<String, McpRoute>,
    modes: HashMap<String, ToolMode>,
}

impl ToolCatalog {
    pub fn local_only() -> Self {
        let local = LocalToolRegistry::day6();
        let base_schemas = local.schemas();
        Self {
            local,
            mcp: Vec::new(),
            base_schemas,
            routes: HashMap::new(),
            modes: HashMap::new(),
        }
    }

    pub fn with_mcp(local: LocalToolRegistry, mcp: Arc<McpClient>) -> Self {
        Self::with_clients(local, vec![mcp])
    }

    /// Несколько MCP-серверов в одном каталоге.
    ///
    /// Инструменты всех серверов собираются в один список. При совпадении
    /// имён локальный инструмент и более ранний сервер сохраняют короткое имя,
    /// а каждый следующий получает `<метка>__<имя>`. Для каждого имени
    /// запоминается соединение-владелец, поэтому вызов не зависит от порядка
    /// перебора клиентов во время исполнения.
    pub fn with_clients(local: LocalToolRegistry, clients: Vec<Arc<McpClient>>) -> Self {
        let mut base_schemas = local.schemas();
        let mut used: HashSet<String> = base_schemas.iter().map(|tool| tool.name.clone()).collect();
        let mut routes = HashMap::new();

        for (index, client) in clients.iter().enumerate() {
            let label = client.label().to_string();
            for mut schema in client.schemas() {
                let original = schema.name.clone();
                let exposed = if used.insert(original.clone()) {
                    original.clone()
                } else {
                    let mut candidate = format!("{label}__{original}");
                    let mut suffix = 2;
                    while !used.insert(candidate.clone()) {
                        candidate = format!("{label}{suffix}__{original}");
                        suffix += 1;
                    }
                    candidate
                };
                schema.name = exposed.clone();
                schema.server = Some(label.clone());
                schema.description = format!("[MCP {label}] {}", schema.description);
                routes.insert(
                    exposed,
                    McpRoute {
                        client_index: index,
                        label: label.clone(),
                        original,
                    },
                );
                base_schemas.push(schema);
            }
        }

        Self {
            local,
            mcp: clients,
            base_schemas,
            routes,
            modes: HashMap::new(),
        }
    }

    pub fn from_local(local: LocalToolRegistry) -> Self {
        let base_schemas = local.schemas();
        Self {
            local,
            mcp: Vec::new(),
            base_schemas,
            routes: HashMap::new(),
            modes: HashMap::new(),
        }
    }

    /// Схемы для модели: отключённые инструменты не попадают в запрос.
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.base_schemas
            .iter()
            .filter(|schema| self.mode(&schema.name) != ToolMode::Disabled)
            .cloned()
            .collect()
    }

    /// Все схемы, включая отключённые. Нужны диагностике MCP.
    pub fn all_schemas(&self) -> Vec<ToolSchema> {
        self.base_schemas.clone()
    }

    /// Первый подключённый MCP-сервер. Оставлен для CLI-диагностики
    /// и обратной совместимости; TUI работает со всеми клиентами.
    pub fn mcp(&self) -> Option<&Arc<McpClient>> {
        self.mcp.first()
    }

    pub fn mcp_clients(&self) -> &[Arc<McpClient>] {
        &self.mcp
    }

    pub fn mcp_servers(&self) -> Vec<&str> {
        self.mcp.iter().map(|client| client.label()).collect()
    }

    pub fn local_count(&self) -> usize {
        self.base_schemas
            .iter()
            .filter(|tool| tool.source == ToolSource::Local)
            .count()
    }

    pub fn mcp_count(&self) -> usize {
        self.base_schemas
            .iter()
            .filter(|tool| tool.source == ToolSource::Mcp)
            .count()
    }

    pub fn source(&self, name: &str) -> Option<ToolSource> {
        self.base_schemas
            .iter()
            .find(|tool| tool.name == name)
            .map(|tool| tool.source)
    }

    /// Метка MCP-сервера, который обслуживает имя (с учётом квалификатора).
    pub fn server_of(&self, name: &str) -> Option<&str> {
        if let Some(route) = self.routes.get(name) {
            return Some(&route.label);
        }
        self.base_schemas
            .iter()
            .find(|tool| tool.name == name)
            .and_then(|tool| tool.server.as_deref())
    }

    /// Имя инструмента внутри MCP-сервера (без квалификатора).
    pub fn original_name<'a>(&'a self, name: &'a str) -> &'a str {
        self.routes
            .get(name)
            .map(|route| route.original.as_str())
            .unwrap_or(name)
    }

    /// Имя, под которым инструмент реально доступен модели. Если короткое имя
    /// занято другим сервером, возвращается квалифицированное имя
    /// `<сервер>__<имя>` из первого соединения, объявившего инструмент.
    pub fn exposed_name(&self, preferred: &str) -> Option<String> {
        if self.contains(preferred) {
            return Some(preferred.to_string());
        }
        self.routes
            .iter()
            .filter(|(_, route)| route.original == preferred)
            .min_by_key(|(_, route)| route.client_index)
            .map(|(name, _)| name.clone())
    }

    /// Инструмент объявлен сервером, независимо от пользовательского режима.
    pub fn contains(&self, name: &str) -> bool {
        self.base_schemas.iter().any(|tool| tool.name == name)
    }

    pub fn mode(&self, name: &str) -> ToolMode {
        self.modes.get(name).copied().unwrap_or_default()
    }

    /// Меняет режим инструмента. Схема попадёт (или не попадёт) в следующий
    /// запрос к модели автоматически.
    pub fn set_mode(&mut self, name: impl Into<String>, mode: ToolMode) {
        let name = name.into();
        if mode.is_normal() {
            self.modes.remove(&name);
        } else {
            self.modes.insert(name, mode);
        }
    }

    pub fn disabled_count(&self) -> usize {
        self.base_schemas
            .iter()
            .filter(|tool| self.mode(&tool.name) == ToolMode::Disabled)
            .count()
    }

    /// Исполняет инструмент. Ошибки не прерывают tool-loop: они возвращаются
    /// модели как результат инструмента, чтобы она могла исправиться.
    /// Искусственные режимы проверяются до настоящего вызова MCP.
    pub fn execute(&self, name: &str, arguments: &Value) -> Value {
        match self.mode(name) {
            ToolMode::Enabled => self.execute_real(name, arguments),
            ToolMode::Disabled => json!({
                "is_error": true,
                "error": format!(
                    "инструмент «{name}» отключён пользователем на вкладке 5 Пайплайн"
                ),
            }),
            ToolMode::Empty => empty_result(name),
            ToolMode::Error => json!({
                "is_error": true,
                "error": format!(
                    "искусственная ошибка инструмента «{name}» (режим проверки цепочки)"
                ),
            }),
        }
    }

    fn execute_real(&self, name: &str, arguments: &Value) -> Value {
        if self.local.contains(name) {
            return match self.local.execute(name, arguments) {
                Ok(value) => value,
                Err(error) => json!({"error": error}),
            };
        }
        if let Some(route) = self.routes.get(name) {
            let Some(client) = self.mcp.get(route.client_index) else {
                return json!({
                    "is_error": true,
                    "error": format!(
                        "MCP-сервер «{}» больше не подключён; инструмент «{name}» недоступен",
                        route.label
                    ),
                });
            };
            return match client.call_tool(&route.original, arguments) {
                Ok(value) => value,
                Err(error) => json!({
                    "is_error": true,
                    "error": format!(
                        "MCP-сервер «{}» не ответил на вызов «{}»: {error}",
                        route.label, route.original
                    ),
                }),
            };
        }
        json!({
            "is_error": true,
            "error": format!(
                "неизвестный инструмент «{name}»: такого инструмента нет ни среди локальных, \
                 ни среди подключённых MCP-серверов"
            ),
        })
    }
}

/// Имя без квалификатора `server__tool`. Нужно для искусственных режимов
/// пустого результата, которые заданы по исходным именам инструментов.
fn base_tool_name(name: &str) -> &str {
    name.rsplit_once("__").map(|(_, base)| base).unwrap_or(name)
}

/// Пустой успешный результат для режима `ToolMode::Empty`.
fn empty_result(name: &str) -> Value {
    match base_tool_name(name) {
        "news_search" | "news_top_headlines" => json!({
            "status": "ok",
            "test_mode": "empty",
            "total_results": 0,
            "articles": [],
        }),
        "news_summarize" => json!({
            "test_mode": "empty",
            "summary": "",
            "characters": 0,
        }),
        "results_save" => json!({
            "test_mode": "empty",
            "name": "",
            "bytes": 0,
        }),
        "search_repositories" => json!({
            "test_mode": "empty",
            "total_count": 0,
            "items": [],
        }),
        "list_issues" => json!({
            "test_mode": "empty",
            "issues": [],
        }),
        _ => json!({"test_mode": "empty"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_catalog_contains_day6_tools() {
        let catalog = ToolCatalog::local_only();
        let names: Vec<String> = catalog
            .schemas()
            .into_iter()
            .map(|schema| schema.name)
            .collect();
        assert_eq!(
            names,
            vec!["calculate", "convert_currency", "get_current_time"]
        );
        assert_eq!(catalog.local_count(), 3);
        assert_eq!(catalog.mcp_count(), 0);
    }

    #[test]
    fn local_tool_executes_through_catalog() {
        let catalog = ToolCatalog::local_only();
        let result = catalog.execute("calculate", &json!({"expression": "6*7"}));
        assert_eq!(result["result"], 42.0);
        assert_eq!(
            catalog.source("calculate"),
            Some(crate::llm::ToolSource::Local)
        );
    }

    #[test]
    fn unknown_tool_returns_error_json() {
        let catalog = ToolCatalog::local_only();
        let result = catalog.execute("nope", &json!({}));
        assert_eq!(result["is_error"], true);
        assert!(result["error"].as_str().unwrap().contains("неизвестный"));
    }

    #[test]
    fn disabled_tool_is_hidden_and_cannot_be_called() {
        let mut catalog = ToolCatalog::local_only();
        catalog.set_mode("calculate", ToolMode::Disabled);
        assert!(
            !catalog
                .schemas()
                .iter()
                .any(|tool| tool.name == "calculate")
        );
        assert!(catalog.contains("calculate"));
        let result = catalog.execute("calculate", &json!({"expression": "2+2"}));
        assert_eq!(result["is_error"], true);
        assert!(result["error"].as_str().unwrap().contains("отключён"));
    }

    #[test]
    fn empty_and_error_modes_replace_real_call() {
        let mut catalog = ToolCatalog::local_only();
        catalog.set_mode("calculate", ToolMode::Empty);
        assert_eq!(
            catalog.execute("calculate", &json!({}))["test_mode"],
            "empty"
        );
        catalog.set_mode("calculate", ToolMode::Error);
        let result = catalog.execute("calculate", &json!({}));
        assert_eq!(result["is_error"], true);
        assert!(result["error"].as_str().unwrap().contains("искусственная"));
        assert!(
            catalog
                .schemas()
                .iter()
                .any(|tool| tool.name == "calculate")
        );
    }

    #[test]
    fn mode_cycle_returns_to_enabled() {
        let mut mode = ToolMode::Enabled;
        for _ in 0..ToolMode::ALL.len() {
            mode = mode.next();
        }
        assert_eq!(mode, ToolMode::Enabled);
        assert_eq!(ToolMode::Disabled.label(), "выкл");
    }

    #[test]
    fn qualified_name_keeps_original_tool_for_empty_mode() {
        assert_eq!(base_tool_name("news2__news_search"), "news_search");
        assert_eq!(base_tool_name("results_list"), "results_list");
    }

    #[test]
    fn exposed_name_resolves_local_and_unknown_tools() {
        let catalog = ToolCatalog::local_only();
        assert_eq!(
            catalog.exposed_name("calculate"),
            Some("calculate".to_string())
        );
        assert_eq!(catalog.exposed_name("missing"), None);
    }
}
