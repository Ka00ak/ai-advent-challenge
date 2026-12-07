//! In-memory журнал реальных HTTP-обменов с DeepSeek.
//!
//! Хранит тело запроса и тело ответа без заголовка Authorization, поэтому
//! API-ключ никогда не попадает в интерфейс.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::Local;
use serde::Serialize;
use serde_json::Value;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
pub struct LlmExchange {
    pub id: u64,
    pub at: String,
    pub model: String,
    pub endpoint: String,
    pub status: String,
    pub latency_ms: u128,
    pub request: Value,
    pub response: Option<Value>,
    pub response_text: Option<String>,
    pub error: Option<String>,
}

fn log() -> &'static Mutex<Vec<LlmExchange>> {
    static LOG: OnceLock<Mutex<Vec<LlmExchange>>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn record(mut exchange: LlmExchange) -> LlmExchange {
    exchange.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    exchange.at = if exchange.at.is_empty() {
        Local::now().to_rfc3339()
    } else {
        exchange.at
    };
    if let Ok(mut entries) = log().lock() {
        entries.push(exchange.clone());
        if entries.len() > 200 {
            entries.remove(0);
        }
    }
    exchange
}

/// Новые записи первыми.
pub fn snapshot(limit: usize) -> Vec<LlmExchange> {
    let entries = log()
        .lock()
        .map(|entries| entries.clone())
        .unwrap_or_default();
    entries
        .into_iter()
        .rev()
        .take(limit.clamp(1, 200))
        .collect()
}

pub fn clear() {
    if let Ok(mut entries) = log().lock() {
        entries.clear();
    }
}
