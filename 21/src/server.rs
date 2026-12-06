//! Минимальный HTTP-сервер на std::net + JSON API.
//!
//! Специально без фреймворка: лабораторная остаётся компактной, а весь
//! HTTP-слой виден в одном файле. Сервер обслуживает встроенные статические
//! файлы и API для индекса, поиска, RAG и проверок.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::checks::run_all;
use crate::chunking::Chunk;
use crate::corpus::Corpus;
use crate::embedding::{norm, preview};
use crate::index::{APP_VERSION, IndexStore};
use crate::llm::{self, LlmConfig};

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const FAVICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#0b1220"/><path d="M14 21h36M14 32h24M14 43h30" stroke="#63e6be" stroke-width="5" stroke-linecap="round"/><circle cx="49" cy="43" r="5" fill="#8b5cf6"/></svg>"##;

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub host: String,
    pub port: u16,
    pub corpus_dir: PathBuf,
    pub index_dir: PathBuf,
}

impl AppConfig {
    pub fn bind_address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

pub struct AppState {
    pub store: Mutex<IndexStore>,
    pub config: AppConfig,
    pub llm: LlmConfig,
    pub started_at: Instant,
    pub started_at_text: String,
}

pub fn run(state: Arc<AppState>) -> Result<(), String> {
    let address = state.config.bind_address();
    let listener = TcpListener::bind(&address)
        .map_err(|error| format!("не удалось занять {address}: {error}"))?;
    println!("\n  ▸ Веб-интерфейс: {}\n", state.config.url());
    println!("  ▸ Ctrl+C — остановить сервер\n");
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    if let Err(error) = handle_connection(stream, &state) {
                        eprintln!("[http] {error}");
                    }
                });
            }
            Err(error) => eprintln!("[http] accept: {error}"),
        }
    }
    Ok(())
}

struct Response {
    status: u16,
    content_type: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl Response {
    fn new(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: content_type.to_string(),
            body,
            headers: Vec::new(),
        }
    }

    fn html(body: &'static str) -> Self {
        Self::new(200, "text/html; charset=utf-8", body.as_bytes().to_vec())
    }

    fn text(content_type: &str, body: &'static str) -> Self {
        Self::new(200, content_type, body.as_bytes().to_vec())
    }

    fn json(value: Value) -> Self {
        Self::new(
            200,
            "application/json; charset=utf-8",
            serde_json::to_vec_pretty(&value).unwrap_or_else(|_| b"{\"error\":\"json\"}".to_vec()),
        )
    }

    fn json_status(status: u16, value: Value) -> Self {
        let mut response = Self::json(value);
        response.status = status;
        response
    }

    fn error(status: u16, message: impl Into<String>) -> Self {
        Self::json_status(status, json!({"error": message.into()}))
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

fn handle_connection(stream: TcpStream, state: &Arc<AppState>) -> std::io::Result<()> {
    let started = Instant::now();
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_response(stream, Response::error(400, "некорректный HTTP-запрос"));
    }
    let method = parts[0].to_uppercase();
    let target = parts[1];
    let (raw_path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = percent_decode(raw_path);

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    if content_length > 2 * 1024 * 1024 {
        return write_response(stream, Response::error(413, "слишком большое тело запроса"));
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    let response = route(&method, &path, query, &body, state);
    let status = response.status;
    write_response(stream, response)?;
    println!(
        "[http] {:6} {:24} -> {} ({} ms)",
        method,
        path,
        status,
        started.elapsed().as_millis()
    );
    Ok(())
}

fn write_response(mut stream: TcpStream, response: Response) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\n",
        response.status,
        reason,
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if response.status != 204 {
        stream.write_all(&response.body)?;
    }
    stream.flush()
}

fn route(method: &str, path: &str, query: &str, body: &[u8], state: &Arc<AppState>) -> Response {
    if method == "OPTIONS" {
        return Response::new(204, "text/plain", Vec::new());
    }
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => Response::html(INDEX_HTML),
        ("GET", "/app.js") => Response::text("application/javascript; charset=utf-8", APP_JS),
        ("GET", "/styles.css") => Response::text("text/css; charset=utf-8", STYLES_CSS),
        ("GET", "/favicon.svg") => Response::text("image/svg+xml", FAVICON),
        ("GET", "/api/health") => Response::json(json!({"ok": true})),
        ("GET", "/api/status") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            Response::json(status_value(&store, state))
        }
        ("GET", "/api/report") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            Response::json(json!({
                "status": status_value(&store, state),
                "report": store.report,
            }))
        }
        ("GET", "/api/corpus") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            let documents: Vec<Value> = store
                .corpus
                .documents
                .iter()
                .map(|document| {
                    json!({
                        "id": document.id,
                        "source": document.source,
                        "title": document.title,
                        "format": document.format.as_str(),
                        "format_label": document.format.label(),
                        "pages": document.pages,
                        "chars": document.chars,
                        "words": document.words,
                        "headings": document.headings.len(),
                        "is_code": document.is_code(),
                        "warnings": document.warnings,
                        "preview": document.text.chars().take(600).collect::<String>(),
                    })
                })
                .collect();
            Response::json(json!({
                "stats": store.report.corpus,
                "documents": documents,
                "warnings": store.corpus.warnings,
            }))
        }
        ("GET", "/api/chunks") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            chunks_value(&store, query)
        }
        ("GET", "/api/chunk") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            let strategy =
                query_param(query, "strategy").unwrap_or_else(|| "structural".to_string());
            let id = query_param(query, "id").unwrap_or_default();
            match store.find_chunk(&strategy, &id) {
                Some(chunk) => Response::json(json!({
                    "chunk": chunk_view(chunk),
                    "neighbors": neighbors(&store, &strategy, chunk.chunk_index, 1),
                })),
                None => Response::error(404, format!("чанк {id} не найден")),
            }
        }
        ("GET", "/api/tests") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            Response::json(json!({"checks": run_all(&store)}))
        }
        ("GET", "/api/export/report") => {
            let store = match state.store.lock() {
                Ok(store) => store,
                Err(_) => return Response::error(500, "состояние индекса заблокировано"),
            };
            let value = json!({
                "status": status_value(&store, state),
                "report": store.report,
            });
            Response::json(value).with_header(
                "Content-Disposition",
                "attachment; filename=\"lab21-report.json\"",
            )
        }
        ("POST", "/api/reindex") => reindex(state),
        ("POST", "/api/search") => search(state, body),
        ("POST", "/api/ask") => ask(state, body),
        _ => {
            if path.starts_with("/api/") {
                Response::error(404, format!("неизвестный API endpoint: {path}"))
            } else {
                Response::error(404, "страница не найдена")
            }
        }
    }
}

fn status_value(store: &IndexStore, state: &AppState) -> Value {
    json!({
        "ok": true,
        "app": "Day 21 — Document Indexing",
        "version": APP_VERSION,
        "server_time": chrono::Local::now().to_rfc3339(),
        "started_at": state.started_at_text,
        "uptime_secs": state.started_at.elapsed().as_secs(),
        "restored": store.restored,
        "corpus": {
            "dir": store.corpus.source_dir,
            "documents": store.report.corpus.documents,
            "pages": store.report.corpus.pages,
            "chars": store.report.corpus.chars,
            "words": store.report.corpus.words,
            "headings": store.report.corpus.headings,
            "formats": store.report.corpus.formats,
            "warnings": store.corpus.warnings,
        },
        "chunks": {
            "fixed": store.fixed.chunks.len(),
            "structural": store.structural.chunks.len(),
            "total": store.fixed.chunks.len() + store.structural.chunks.len(),
        },
        "embedding": store.report.embedding,
        "config": store.manifest.config,
        "index_dir": store.index_dir.display().to_string(),
        "index_files": store.index_files,
        "build_ms": store.timings.total_ms,
        "deepseek": {
            "configured": state.llm.configured(),
            "model": state.llm.model,
            "base_url": state.llm.base_url,
        },
    })
}

fn chunks_value(store: &IndexStore, query: &str) -> Response {
    let strategy = query_param(query, "strategy").unwrap_or_else(|| "structural".to_string());
    let index = match store.strategy(&strategy) {
        Ok(index) => index,
        Err(error) => return Response::error(400, error),
    };
    let offset = query_param(query, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let limit = query_param(query, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    let search = query_param(query, "q")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let kind = query_param(query, "kind").unwrap_or_default();
    let source = query_param(query, "source").unwrap_or_default();
    let problems = query_param(query, "problems")
        .map(|value| value == "1" || value == "true")
        .unwrap_or(false);

    let filtered: Vec<&Chunk> = index
        .chunks
        .iter()
        .filter(|chunk| {
            if !search.is_empty() {
                let haystack = format!(
                    "{} {} {} {} {} {}",
                    chunk.chunk_id,
                    chunk.source,
                    chunk.title,
                    chunk.section,
                    chunk.context_prefix,
                    chunk.text
                )
                .to_lowercase();
                if !haystack.contains(&search) {
                    return false;
                }
            }
            if !kind.is_empty() && chunk.kind != kind {
                return false;
            }
            if !source.is_empty() && chunk.source != source {
                return false;
            }
            if problems && !(chunk.breaks_anything() || chunk.is_contextless) {
                return false;
            }
            true
        })
        .collect();

    let total = filtered.len();
    let items: Vec<Value> = filtered
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(chunk_view)
        .collect();

    Response::json(json!({
        "strategy": strategy,
        "label": index.label,
        "stats": index.stats,
        "total": total,
        "offset": offset,
        "limit": limit,
        "returned": items.len(),
        "items": items,
    }))
}

fn neighbors(store: &IndexStore, strategy: &str, index: usize, radius: usize) -> Vec<Value> {
    match store.strategy(strategy) {
        Ok(index_data) => {
            let start = index.saturating_sub(radius);
            let end = (index + radius + 1).min(index_data.chunks.len());
            index_data.chunks[start..end]
                .iter()
                .map(|chunk| {
                    json!({
                        "chunk_id": chunk.chunk_id,
                        "chars": chunk.chars,
                        "preview": chunk.text.chars().take(180).collect::<String>(),
                    })
                })
                .collect()
        }
        Err(_) => Vec::new(),
    }
}

fn chunk_view(chunk: &Chunk) -> Value {
    let mut flags = Vec::new();
    if chunk.starts_mid_sentence {
        flags.push("начало посреди предложения");
    }
    if chunk.ends_mid_sentence {
        flags.push("конец посреди предложения");
    }
    if chunk.splits_function {
        flags.push("разрыв функции");
    }
    if chunk.splits_table {
        flags.push("разрыв таблицы");
    }
    if chunk.splits_list {
        flags.push("разрыв списка");
    }
    if chunk.is_contextless {
        flags.push("без контекста");
    }
    if chunk.oversize {
        flags.push("сверх лимита");
    }
    if chunk.tiny {
        flags.push("мелкий чанк");
    }
    json!({
        "chunk_id": chunk.chunk_id,
        "strategy": chunk.strategy,
        "source": chunk.source,
        "title": chunk.title,
        "section": chunk.section,
        "section_path": chunk.section_path,
        "chunk_index": chunk.chunk_index,
        "start": chunk.start,
        "end": chunk.end,
        "chars": chunk.chars,
        "words": chunk.words,
        "estimated_tokens": chunk.estimated_tokens,
        "kind": chunk.kind,
        "language": chunk.language,
        "text": chunk.text,
        "context_prefix": chunk.context_prefix,
        "embedded_chars": chunk.embedded_text.chars().count(),
        "has_heading_context": chunk.has_heading_context,
        "code_has_signature": chunk.code_has_signature,
        "is_contextless": chunk.is_contextless,
        "oversize": chunk.oversize,
        "tiny": chunk.tiny,
        "flags": flags,
        "embedding_preview": preview(&chunk.embedding, 28),
        "embedding_norm": (norm(&chunk.embedding) * 10_000.0).round() / 10_000.0,
    })
}

fn reindex(state: &Arc<AppState>) -> Response {
    let config = match state.store.lock() {
        Ok(store) => store.manifest.config.clone(),
        Err(_) => return Response::error(500, "состояние индекса заблокировано"),
    };
    let started = Instant::now();
    let corpus = match Corpus::load(&state.config.corpus_dir) {
        Ok(corpus) => corpus,
        Err(error) => return Response::error(500, format!("корпус: {error}")),
    };
    let load_ms = started.elapsed().as_millis();
    let store = match IndexStore::build(corpus, config, &state.config.index_dir, load_ms) {
        Ok(store) => store,
        Err(error) => return Response::error(500, format!("индекс: {error}")),
    };
    let report = store.report.clone();
    let status = status_value(&store, state);
    let elapsed = started.elapsed().as_millis();
    match state.store.lock() {
        Ok(mut guard) => *guard = store,
        Err(_) => return Response::error(500, "не удалось обновить состояние"),
    }
    println!(
        "[index] пересборка за {elapsed} ms: fixed={}, structural={}",
        report.strategies[0].stats.chunk_count, report.strategies[1].stats.chunk_count
    );
    Response::json(json!({
        "ok": true,
        "elapsed_ms": elapsed,
        "status": status,
        "report": report,
    }))
}

fn search(state: &Arc<AppState>, body: &[u8]) -> Response {
    let value: Value = match parse_body(body) {
        Ok(value) => value,
        Err(error) => return Response::error(400, error),
    };
    let strategy = value
        .get("strategy")
        .and_then(|value| value.as_str())
        .unwrap_or("structural");
    let query = value
        .get("query")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let top_k = value
        .get("top_k")
        .and_then(|value| value.as_u64())
        .unwrap_or(5) as usize;
    if query.is_empty() {
        return Response::error(400, "пустой поисковый запрос");
    }
    let started = Instant::now();
    let store = match state.store.lock() {
        Ok(store) => store,
        Err(_) => return Response::error(500, "состояние индекса заблокировано"),
    };
    let hits = match store.search(strategy, &query, top_k) {
        Ok(hits) => hits,
        Err(error) => return Response::error(400, error),
    };
    let latency = started.elapsed().as_millis();
    let results: Vec<Value> = hits
        .iter()
        .map(|hit| {
            json!({
                "rank": hit.rank,
                "score": hit.score,
                "matched_terms": hit.matched_terms,
                "chunk": chunk_view(&hit.chunk),
            })
        })
        .collect();
    Response::json(json!({
        "strategy": strategy,
        "query": query,
        "top_k": top_k,
        "latency_ms": latency,
        "results": results,
    }))
}

fn ask(state: &Arc<AppState>, body: &[u8]) -> Response {
    let value: Value = match parse_body(body) {
        Ok(value) => value,
        Err(error) => return Response::error(400, error),
    };
    let strategy = value
        .get("strategy")
        .and_then(|value| value.as_str())
        .unwrap_or("structural");
    let question = value
        .get("query")
        .or_else(|| value.get("question"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let top_k = value
        .get("top_k")
        .and_then(|value| value.as_u64())
        .unwrap_or(5) as usize;
    if question.is_empty() {
        return Response::error(400, "пустой вопрос");
    }

    let retrieval_started = Instant::now();
    let (hits, sources) = {
        let store = match state.store.lock() {
            Ok(store) => store,
            Err(_) => return Response::error(500, "состояние индекса заблокировано"),
        };
        let hits = match store.search(strategy, &question, top_k) {
            Ok(hits) => hits,
            Err(error) => return Response::error(400, error),
        };
        let sources: Vec<Value> = hits
            .iter()
            .map(|hit| {
                json!({
                    "rank": hit.rank,
                    "score": hit.score,
                    "matched_terms": hit.matched_terms,
                    "chunk": chunk_view(&hit.chunk),
                })
            })
            .collect();
        (hits, sources)
    };
    let retrieval_ms = retrieval_started.elapsed().as_millis();

    match llm::answer(&question, &hits, &state.llm) {
        Ok(answer) => Response::json(json!({
            "ok": true,
            "strategy": strategy,
            "question": question,
            "retrieval_ms": retrieval_ms,
            "answer": answer.answer,
            "model": answer.model,
            "base_url": answer.base_url,
            "latency_ms": answer.latency_ms,
            "usage": answer.usage,
            "context_chunks": answer.context_chunks,
            "sources": sources,
        })),
        Err(error) => {
            let status = match error {
                llm::LlmError::MissingKey => 503,
                llm::LlmError::NoContext => 404,
                _ => 502,
            };
            Response::json_status(
                status,
                json!({
                    "error": error.to_string(),
                    "hint": if status == 503 {
                        "export DEEPSEEK_API_KEY=... и перезапустите сервер; поиск по индексу работает без ключа"
                    } else {
                        "проверьте запрос и подключение к DeepSeek"
                    },
                    "retrieval_ms": retrieval_ms,
                    "sources": sources,
                }),
            )
        }
    }
}

fn parse_body(body: &[u8]) -> Result<Value, String> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).map_err(|error| format!("некорректный JSON: {error}"))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let high = hex_value(bytes[index + 1]);
                let low = hex_value(bytes[index + 2]);
                if let (Some(high), Some(low)) = (high, low) {
                    out.push(high * 16 + low);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
