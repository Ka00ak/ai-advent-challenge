//! Retrieval для Дня 23: векторный поиск, BM25, reranking/фильтрация и RRF-объединение.
//!
//! Варианты:
//! - `vector` — только косинусная близость;
//! - `filter` — вектор top-N, эвристический reranker и порог отсечения;
//! - `hybrid` — вектор + BM25, объединение и reranking;
//! - `rewrite` — hybrid по переформулированному запросу (сам rewrite делает LLM).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::chunking::Chunk;
use crate::embedding::{cosine, matched_terms, tokenize};
use crate::index::IndexStore;

pub const VARIANTS: [&str; 4] = ["vector", "filter", "hybrid", "rewrite"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetrievalConfig {
    pub top_k_before: usize,
    pub top_k_after: usize,
    pub threshold: f32,
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            top_k_before: 20,
            top_k_after: 5,
            threshold: 0.42,
        }
    }
}

impl RetrievalConfig {
    pub fn normalized(mut self) -> Self {
        self.top_k_before = self.top_k_before.clamp(1, 100);
        self.top_k_after = self.top_k_after.clamp(1, 30);
        self.threshold = self.threshold.clamp(0.0, 1.0);
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkRef {
    pub chunk_id: String,
    pub strategy: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub chunk_index: usize,
    pub kind: String,
    pub chars: usize,
    pub words: usize,
    pub text: String,
    pub preview: String,
}

impl From<&Chunk> for ChunkRef {
    fn from(chunk: &Chunk) -> Self {
        Self {
            chunk_id: chunk.chunk_id.clone(),
            strategy: chunk.strategy.clone(),
            source: chunk.source.clone(),
            title: chunk.title.clone(),
            section: chunk.section.clone(),
            chunk_index: chunk.chunk_index,
            kind: chunk.kind.clone(),
            chars: chunk.chars,
            words: chunk.words,
            text: chunk.text.clone(),
            preview: chunk.text.chars().take(420).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetrievedItem {
    pub rank: usize,
    pub chunk: ChunkRef,
    pub vector_score: f32,
    pub vector_rank: Option<usize>,
    pub lexical_score: f32,
    pub lexical_rank: Option<usize>,
    pub coverage: f32,
    pub final_score: f32,
    pub matched_terms: Vec<String>,
    pub from_vector: bool,
    pub from_lexical: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetrievalResult {
    pub variant: String,
    pub strategy: String,
    pub query: String,
    pub effective_query: String,
    pub rewritten: bool,
    pub config: RetrievalConfig,
    pub candidates_before: usize,
    pub filtered_out: usize,
    pub results: Vec<RetrievedItem>,
}

#[derive(Clone, Debug)]
struct Candidate<'a> {
    chunk: &'a Chunk,
    vector_score: f32,
    vector_rank: Option<usize>,
    lexical_score: f32,
    lexical_rank: Option<usize>,
    coverage: f32,
}

pub fn retrieve(
    store: &IndexStore,
    strategy: &str,
    query: &str,
    variant: &str,
    config: &RetrievalConfig,
) -> Result<RetrievalResult, String> {
    retrieve_with_query(store, strategy, query, query, false, variant, config)
}

pub fn retrieve_with_query(
    store: &IndexStore,
    strategy: &str,
    original_query: &str,
    effective_query: &str,
    rewritten: bool,
    variant: &str,
    config: &RetrievalConfig,
) -> Result<RetrievalResult, String> {
    let variant = if VARIANTS.contains(&variant) {
        variant
    } else {
        return Err(format!("неизвестный вариант retrieval: {variant}"));
    };
    let config = config.clone().normalized();
    let index = store.strategy(strategy)?;
    let query = effective_query.trim();
    if query.is_empty() {
        return Err("пустой поисковый запрос".to_string());
    }
    let query_tokens = tokenize(query);
    let query_set: HashSet<String> = query_tokens.iter().cloned().collect();

    let vector_hits = store.search(strategy, query, config.top_k_before)?;
    let lexical_hits = bm25(index.chunks.as_slice(), &query_tokens, config.top_k_before);

    let mut by_id: HashMap<String, Candidate<'_>> = HashMap::new();
    if variant == "vector" || variant == "filter" {
        for hit in &vector_hits {
            by_id.insert(
                hit.chunk.chunk_id.clone(),
                Candidate {
                    chunk: &hit.chunk,
                    vector_score: hit.score,
                    vector_rank: Some(hit.rank),
                    lexical_score: 0.0,
                    lexical_rank: None,
                    coverage: 0.0,
                },
            );
        }
    } else {
        for hit in &vector_hits {
            by_id.insert(
                hit.chunk.chunk_id.clone(),
                Candidate {
                    chunk: &hit.chunk,
                    vector_score: hit.score,
                    vector_rank: Some(hit.rank),
                    lexical_score: 0.0,
                    lexical_rank: None,
                    coverage: 0.0,
                },
            );
        }
        for (rank, (chunk_index, score)) in lexical_hits.iter().enumerate() {
            let chunk = &index.chunks[*chunk_index];
            by_id
                .entry(chunk.chunk_id.clone())
                .and_modify(|candidate| {
                    candidate.lexical_score = *score;
                    candidate.lexical_rank = Some(rank + 1);
                })
                .or_insert(Candidate {
                    chunk,
                    vector_score: 0.0,
                    vector_rank: None,
                    lexical_score: *score,
                    lexical_rank: Some(rank + 1),
                    coverage: 0.0,
                });
        }
    }

    for candidate in by_id.values_mut() {
        let tokens = tokenize(&candidate.chunk.text);
        let hits = tokens
            .iter()
            .filter(|token| query_set.contains(*token))
            .count();
        candidate.coverage = if query_set.is_empty() {
            0.0
        } else {
            (hits as f32 / query_set.len() as f32).min(1.0)
        };
    }

    let max_vector = by_id
        .values()
        .map(|candidate| candidate.vector_score)
        .fold(0.0f32, f32::max);
    let max_lexical = by_id
        .values()
        .map(|candidate| candidate.lexical_score)
        .fold(0.0f32, f32::max);
    let candidates_before = by_id.len();

    let mut scored: Vec<(f32, RetrievedItem)> = by_id
        .into_values()
        .map(|candidate| {
            let vector_rel = if max_vector > 0.0 {
                candidate.vector_score / max_vector
            } else {
                0.0
            };
            let lexical_rel = if max_lexical > 0.0 {
                candidate.lexical_score / max_lexical
            } else {
                0.0
            };
            let final_score = match variant {
                "vector" => candidate.vector_score,
                "filter" => 0.70 * vector_rel + 0.30 * candidate.coverage,
                _ => 0.45 * vector_rel + 0.40 * lexical_rel + 0.15 * candidate.coverage,
            };
            let item = RetrievedItem {
                rank: 0,
                chunk: ChunkRef::from(candidate.chunk),
                vector_score: round4(candidate.vector_score),
                vector_rank: candidate.vector_rank,
                lexical_score: round4(candidate.lexical_score),
                lexical_rank: candidate.lexical_rank,
                coverage: round4(candidate.coverage),
                final_score: round4(final_score),
                matched_terms: matched_terms(query, &candidate.chunk.text),
                from_vector: candidate.vector_rank.is_some(),
                from_lexical: candidate.lexical_rank.is_some(),
            };
            (final_score, item)
        })
        .collect();

    scored.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut filtered_out = 0usize;
    let mut results = Vec::new();
    for (score, mut item) in scored {
        if variant != "vector" && score < config.threshold {
            filtered_out += 1;
            continue;
        }
        if results.len() >= config.top_k_after {
            filtered_out += 1;
            continue;
        }
        item.rank = results.len() + 1;
        results.push(item);
    }

    Ok(RetrievalResult {
        variant: variant.to_string(),
        strategy: strategy.to_string(),
        query: original_query.to_string(),
        effective_query: query.to_string(),
        rewritten,
        config,
        candidates_before,
        filtered_out,
        results,
    })
}

/// BM25 (k1 = 1.2, b = 0.75) поверх токенизации эмбеддинга.
pub fn bm25(chunks: &[Chunk], query_tokens: &[String], limit: usize) -> Vec<(usize, f32)> {
    if query_tokens.is_empty() || chunks.is_empty() {
        return Vec::new();
    }
    let mut doc_tokens: Vec<Vec<String>> = Vec::with_capacity(chunks.len());
    let mut doc_freq: HashMap<String, usize> = HashMap::new();
    let mut total_len = 0usize;
    for chunk in chunks {
        let tokens = tokenize(&chunk.text);
        total_len += tokens.len();
        let unique: HashSet<String> = tokens.iter().cloned().collect();
        for token in unique {
            *doc_freq.entry(token).or_default() += 1;
        }
        doc_tokens.push(tokens);
    }
    let avg_len = total_len as f32 / chunks.len() as f32;
    let n = chunks.len() as f32;
    let mut scored: Vec<(usize, f32)> = Vec::with_capacity(chunks.len());
    for (index, tokens) in doc_tokens.iter().enumerate() {
        let mut tf: HashMap<&str, usize> = HashMap::new();
        for token in tokens {
            *tf.entry(token.as_str()).or_default() += 1;
        }
        let dl = tokens.len() as f32;
        let mut score = 0.0f32;
        for query in query_tokens {
            let Some(count) = tf.get(query.as_str()).copied() else {
                continue;
            };
            let df = doc_freq.get(query.as_str()).copied().unwrap_or(0) as f32;
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            let count = count as f32;
            let denom = count + 1.2 * (1.0 - 0.75 + 0.75 * dl / avg_len.max(1.0));
            score += idf * (count * 2.2) / denom.max(0.0001);
        }
        if score > 0.0 {
            scored.push((index, score));
        }
    }
    scored.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(limit);
    scored
}

/// Простой офлайн-fallback для rewrite, если нет ключа DeepSeek.
pub fn heuristic_rewrite(question: &str) -> String {
    let tokens: Vec<String> = tokenize(question)
        .into_iter()
        .filter(|token| token.chars().count() > 2)
        .collect();
    if tokens.is_empty() {
        question.trim().to_string()
    } else {
        tokens.join(" ")
    }
}

fn round4(value: f32) -> f32 {
    (value * 10_000.0).round() / 10_000.0
}

/// Для тестов: косинус между запросом и чанком тем же эмбеддингом.
pub fn vector_similarity(store: &IndexStore, strategy: &str, query: &str, chunk: &Chunk) -> f32 {
    if let Ok(index) = store.strategy(strategy) {
        let vector = index.model.embed(query);
        cosine(&vector, &chunk.embedding)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristic_rewrite_keeps_identifiers() {
        let rewritten = heuristic_rewrite("Как работает beta__fixture_echo в Дне 20?");
        assert!(rewritten.contains("beta__fixture_echo"));
        assert!(!rewritten.contains('?'));
    }

    #[test]
    fn config_is_clamped() {
        let config = RetrievalConfig {
            top_k_before: 0,
            top_k_after: 999,
            threshold: 5.0,
        }
        .normalized();
        assert_eq!(config.top_k_before, 1);
        assert_eq!(config.top_k_after, 30);
        assert_eq!(config.threshold, 1.0);
    }

    #[test]
    fn bm25_finds_exact_identifier() {
        let text = "# A\n\nalpha beta gamma\n\nbeta__fixture_echo и fixture_echo";
        let chunk = Chunk {
            chunk_id: "c1".to_string(),
            strategy: "structural".to_string(),
            source: "documents/a.md".to_string(),
            title: "A".to_string(),
            section: "A".to_string(),
            section_path: vec!["A".to_string()],
            chunk_index: 0,
            start: 0,
            end: text.len(),
            text: text.to_string(),
            context_prefix: "A".to_string(),
            embedded_text: text.to_string(),
            kind: "prose".to_string(),
            language: "text".to_string(),
            chars: text.chars().count(),
            words: 5,
            estimated_tokens: 3,
            has_heading_context: true,
            code_has_signature: false,
            starts_mid_sentence: false,
            ends_mid_sentence: false,
            splits_sentence: false,
            splits_function: false,
            splits_table: false,
            splits_list: false,
            is_contextless: false,
            oversize: false,
            tiny: false,
            embedding: vec![0.0; 384],
        };
        let hits = bm25(&[chunk], &tokenize("beta__fixture_echo"), 5);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].1 > 0.0);
    }
}
