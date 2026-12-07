//! Локальные детерминированные эмбеддинги: hashed TF-IDF, 384 измерения.
//!
//! DeepSeek Chat API не предоставляет embeddings-endpoint, поэтому для
//! воспроизводимой лабораторной используется локальная модель. Она не требует
//! сети и одинаково работает на любой машине.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub const DIMENSION: usize = 384;
pub const MODEL_NAME: &str = "hashed-tfidf-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmbeddingInfo {
    pub model: String,
    pub dimension: usize,
    pub tokenizer: String,
    pub features: String,
    pub note: String,
}

impl Default for EmbeddingInfo {
    fn default() -> Self {
        Self {
            model: MODEL_NAME.to_string(),
            dimension: DIMENSION,
            tokenizer: "unicode words, lowercase, stopwords, 6-char prefixes".to_string(),
            features: "unigrams + bigrams + prefixes, signed FNV-1a hashing".to_string(),
            note: "Локальная модель: без сети, полностью воспроизводима. DeepSeek используется для RAG-ответа."
                .to_string(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TfIdfModel {
    idf: HashMap<String, f32>,
    chunks: usize,
}

impl TfIdfModel {
    pub fn fit<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut chunks = 0usize;
        for text in texts {
            chunks += 1;
            let mut seen: HashSet<String> = HashSet::new();
            for feature in features(&tokenize(text)) {
                if seen.insert(feature.clone()) {
                    *df.entry(feature).or_default() += 1;
                }
            }
        }
        let n = chunks as f32;
        let idf = df
            .into_iter()
            .map(|(feature, count)| {
                let value = ((n + 1.0) / (count as f32 + 1.0)).ln() + 1.0;
                (feature, value)
            })
            .collect();
        Self { idf, chunks }
    }

    pub fn chunks(&self) -> usize {
        self.chunks
    }

    /// Кодирует текст в L2-нормализованный вектор размерности 384.
    pub fn embed(&self, text: &str) -> Vec<f32> {
        let tokens = tokenize(text);
        let mut counts: HashMap<String, f32> = HashMap::new();
        for feature in features(&tokens) {
            *counts.entry(feature).or_default() += 1.0;
        }
        let mut vector = vec![0.0f32; DIMENSION];
        for (feature, count) in counts {
            let tf = 1.0 + count.ln();
            let idf = self.idf.get(&feature).copied().unwrap_or(1.0);
            let (index, sign) = hash_feature(&feature);
            vector[index] += sign * tf * idf;
        }
        normalize(&mut vector);
        vector
    }
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            push_token(&mut tokens, &current);
            current.clear();
        }
    }
    if !current.is_empty() {
        push_token(&mut tokens, &current);
    }
    tokens
}

fn push_token(tokens: &mut Vec<String>, token: &str) {
    if token.chars().count() < 2 || token.chars().all(|ch| ch.is_ascii_digit()) {
        return;
    }
    if STOPWORDS.contains(&token) {
        return;
    }
    tokens.push(token.to_string());
}

fn features(tokens: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(tokens.len() * 3);
    for window in tokens.windows(2) {
        out.push(format!("b:{}\u{1f}{}", window[0], window[1]));
    }
    for token in tokens {
        out.push(format!("u:{token}"));
        let prefix = token_prefix(token);
        if prefix != *token {
            out.push(format!("p:{prefix}"));
        }
        // Символьные триграммы помогают опечаткам и словоформам в коде.
        if token.chars().count() >= 6 {
            let chars: Vec<char> = token.chars().collect();
            for start in 0..=(chars.len() - 3).min(3) {
                let trigram: String = chars[start..start + 3].iter().collect();
                out.push(format!("c:{trigram}"));
            }
        }
    }
    out
}

fn token_prefix(token: &str) -> String {
    let len = token.chars().count();
    if len <= 6 {
        return token.to_string();
    }
    token.chars().take(6).collect()
}

fn hash_feature(feature: &str) -> (usize, f32) {
    let mut hash = 1469598103934665603u64;
    for byte in feature.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    let index = (hash % DIMENSION as u64) as usize;
    let sign = if (hash >> 63) & 1 == 0 { 1.0 } else { -1.0 };
    (index, sign)
}

pub fn normalize(vector: &mut [f32]) {
    let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 1e-8 {
        for value in vector.iter_mut() {
            *value /= norm;
        }
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter()
        .zip(b.iter())
        .map(|(left, right)| left * right)
        .sum::<f32>()
        .clamp(-1.0, 1.0)
}

pub fn norm(vector: &[f32]) -> f32 {
    vector.iter().map(|value| value * value).sum::<f32>().sqrt()
}

/// Совпавшие с запросом термы — для объяснения поиска в интерфейсе.
pub fn matched_terms(query: &str, text: &str) -> Vec<String> {
    let query_tokens = tokenize(query);
    let text_tokens: HashSet<String> = tokenize(text).into_iter().collect();
    let mut matched = Vec::new();
    for token in query_tokens {
        let prefix = token_prefix(&token);
        let hit = text_tokens.iter().any(|candidate| {
            candidate == &token
                || (prefix.len() >= 4 && token_prefix(candidate) == prefix)
                || candidate.starts_with(&prefix)
        });
        if hit && !matched.contains(&token) {
            matched.push(token);
        }
        if matched.len() >= 8 {
            break;
        }
    }
    matched
}

pub fn preview(vector: &[f32], width: usize) -> Vec<f32> {
    if vector.is_empty() || width == 0 {
        return Vec::new();
    }
    if vector.len() <= width {
        return vector.iter().map(|value| round4(*value)).collect();
    }
    (0..width)
        .map(|index| {
            let at = index * (vector.len() - 1) / (width - 1).max(1);
            round4(vector[at])
        })
        .collect()
}

fn round4(value: f32) -> f32 {
    (value * 10_000.0).round() / 10_000.0
}

const STOPWORDS: &[&str] = &[
    "а",
    "без",
    "более",
    "бы",
    "был",
    "была",
    "были",
    "было",
    "быть",
    "в",
    "вам",
    "вас",
    "весь",
    "во",
    "вот",
    "все",
    "всего",
    "вы",
    "где",
    "да",
    "даже",
    "для",
    "до",
    "его",
    "ее",
    "если",
    "есть",
    "еще",
    "же",
    "за",
    "здесь",
    "и",
    "из",
    "или",
    "им",
    "их",
    "к",
    "как",
    "ко",
    "когда",
    "кто",
    "ли",
    "либо",
    "мне",
    "может",
    "мы",
    "на",
    "над",
    "надо",
    "наш",
    "не",
    "него",
    "нее",
    "нет",
    "ни",
    "них",
    "но",
    "ну",
    "о",
    "об",
    "однако",
    "он",
    "она",
    "они",
    "оно",
    "от",
    "по",
    "под",
    "при",
    "с",
    "со",
    "так",
    "также",
    "такой",
    "там",
    "те",
    "тем",
    "то",
    "того",
    "тоже",
    "той",
    "только",
    "том",
    "ты",
    "у",
    "уже",
    "хотя",
    "чего",
    "чей",
    "чем",
    "что",
    "чтобы",
    "чье",
    "эта",
    "эти",
    "это",
    "этого",
    "этой",
    "этом",
    "этот",
    "я",
    "the",
    "and",
    "are",
    "as",
    "at",
    "be",
    "by",
    "for",
    "from",
    "has",
    "have",
    "in",
    "is",
    "it",
    "its",
    "of",
    "on",
    "or",
    "that",
    "the",
    "this",
    "to",
    "was",
    "were",
    "will",
    "with",
    "you",
    "your",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeddings_are_normalized_and_deterministic() {
        let texts = [
            "маршрутизация инструментов MCP сервера",
            "планировщик фоновых задач и таймеры",
            "chunking documents and embeddings",
        ];
        let model = TfIdfModel::fit(texts);
        let first = model.embed(texts[0]);
        let second = model.embed(texts[0]);
        assert_eq!(first, second);
        assert_eq!(first.len(), DIMENSION);
        assert!((norm(&first) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn similar_text_scores_higher_than_unrelated() {
        let texts = [
            "маршрутизация MCP инструментов между серверами",
            "планировщик фоновых задач запускает таймеры",
        ];
        let model = TfIdfModel::fit(texts);
        let query = model.embed("маршрутизация MCP инструментов");
        let relevant = model.embed(texts[0]);
        let unrelated = model.embed(texts[1]);
        assert!(cosine(&query, &relevant) > cosine(&query, &unrelated));
    }

    #[test]
    fn stopwords_are_removed() {
        let tokens = tokenize("Это и есть тест the and");
        assert!(!tokens.contains(&"и".to_string()));
        assert!(!tokens.contains(&"the".to_string()));
        assert!(tokens.contains(&"тест".to_string()));
    }
}
