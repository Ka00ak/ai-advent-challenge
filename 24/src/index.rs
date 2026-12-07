//! Сборка, сохранение, загрузка и поиск по двум вариантам индекса.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::chunking::{
    Chunk, ChunkingConfig, StrategyStats, build_fixed, build_structural, compute_stats,
};
use crate::corpus::Corpus;
use crate::embedding::{DIMENSION, EmbeddingInfo, TfIdfModel, cosine, matched_terms};
use crate::report::{Report, build_report};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrategyIndex {
    pub strategy: String,
    pub label: String,
    pub description: String,
    pub created_at: String,
    pub config: ChunkingConfig,
    pub embedding: EmbeddingInfo,
    pub stats: StrategyStats,
    pub chunks: Vec<Chunk>,
    #[serde(skip)]
    pub model: TfIdfModel,
}

impl StrategyIndex {
    pub fn refit(&mut self) {
        self.model = TfIdfModel::fit(self.chunks.iter().map(|chunk| chunk.embedded_text.as_str()));
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexFileInfo {
    pub name: String,
    pub path: String,
    pub strategy: String,
    pub chunks: usize,
    pub bytes: u64,
    pub saved_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BuildTimings {
    pub corpus_load_ms: u128,
    pub fixed_build_ms: u128,
    pub fixed_embed_ms: u128,
    pub structural_build_ms: u128,
    pub structural_embed_ms: u128,
    pub save_ms: u128,
    pub total_ms: u128,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManifestCounts {
    pub documents: usize,
    pub pages: f32,
    pub chars: usize,
    pub chunks_fixed: usize,
    pub chunks_structural: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub app: String,
    pub version: String,
    pub generated_at: String,
    pub corpus_dir: String,
    pub corpus_fingerprint: String,
    pub embedding: EmbeddingInfo,
    pub config: ChunkingConfig,
    pub counts: ManifestCounts,
    pub files: Vec<IndexFileInfo>,
    pub build_ms: u128,
}

pub struct IndexStore {
    pub corpus: Corpus,
    pub fixed: StrategyIndex,
    pub structural: StrategyIndex,
    pub report: Report,
    pub manifest: Manifest,
    pub timings: BuildTimings,
    pub index_files: Vec<IndexFileInfo>,
    pub index_dir: PathBuf,
    pub restored: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchHit {
    pub rank: usize,
    pub score: f32,
    pub matched_terms: Vec<String>,
    pub chunk: Chunk,
}

impl IndexStore {
    pub fn build(
        corpus: Corpus,
        config: ChunkingConfig,
        index_dir: &Path,
        corpus_load_ms: u128,
    ) -> Result<Self, String> {
        let total_start = Instant::now();
        fs::create_dir_all(index_dir)
            .map_err(|error| format!("не удалось создать {}: {error}", index_dir.display()))?;

        let (mut fixed, fixed_build_ms, fixed_embed_ms) =
            build_strategy("fixed", &corpus, &config)?;
        let (mut structural, structural_build_ms, structural_embed_ms) =
            build_strategy("structural", &corpus, &config)?;
        fixed.refit();
        structural.refit();

        let save_start = Instant::now();
        let saved_at = Local::now().to_rfc3339();
        let fixed_path = index_dir.join("fixed.json");
        let structural_path = index_dir.join("structural.json");
        write_json(&fixed_path, &fixed)?;
        write_json(&structural_path, &structural)?;
        let save_ms = save_start.elapsed().as_millis();

        let fixed_bytes = file_size(&fixed_path);
        let structural_bytes = file_size(&structural_path);
        let files = vec![
            IndexFileInfo {
                name: "fixed.json".to_string(),
                path: fixed_path.display().to_string(),
                strategy: "fixed".to_string(),
                chunks: fixed.chunks.len(),
                bytes: fixed_bytes,
                saved_at: saved_at.clone(),
            },
            IndexFileInfo {
                name: "structural.json".to_string(),
                path: structural_path.display().to_string(),
                strategy: "structural".to_string(),
                chunks: structural.chunks.len(),
                bytes: structural_bytes,
                saved_at: saved_at.clone(),
            },
        ];

        let timings = BuildTimings {
            corpus_load_ms,
            fixed_build_ms,
            fixed_embed_ms,
            structural_build_ms,
            structural_embed_ms,
            save_ms,
            total_ms: corpus_load_ms
                + fixed_build_ms
                + fixed_embed_ms
                + structural_build_ms
                + structural_embed_ms
                + save_ms,
        };

        let report = build_report(&corpus, &fixed, &structural, &config, &timings, &files);
        write_json(&index_dir.join("report.json"), &report)?;

        let manifest = Manifest {
            app: "Day 24 — Citations & Anti-Hallucination".to_string(),
            version: APP_VERSION.to_string(),
            generated_at: Local::now().to_rfc3339(),
            corpus_dir: corpus.source_dir.clone(),
            corpus_fingerprint: corpus.fingerprint.clone(),
            embedding: EmbeddingInfo::default(),
            config: config.clone(),
            counts: ManifestCounts {
                documents: corpus.documents.len(),
                pages: corpus.stats().pages,
                chars: corpus.total_chars(),
                chunks_fixed: fixed.chunks.len(),
                chunks_structural: structural.chunks.len(),
            },
            files: files.clone(),
            build_ms: total_start.elapsed().as_millis(),
        };
        write_json(&index_dir.join("manifest.json"), &manifest)?;

        Ok(Self {
            corpus,
            fixed,
            structural,
            report,
            manifest,
            timings,
            index_files: files,
            index_dir: index_dir.to_path_buf(),
            restored: false,
        })
    }

    pub fn load_or_build(
        corpus: Corpus,
        config: ChunkingConfig,
        index_dir: &Path,
        force: bool,
        corpus_load_ms: u128,
    ) -> Result<Self, String> {
        if !force && let Ok(store) = Self::load(corpus.clone(), config.clone(), index_dir) {
            return Ok(store);
        }
        Self::build(corpus, config, index_dir, corpus_load_ms)
    }

    pub fn load(corpus: Corpus, config: ChunkingConfig, index_dir: &Path) -> Result<Self, String> {
        let manifest_path = index_dir.join("manifest.json");
        let manifest: Manifest = read_json(&manifest_path)?;
        if manifest.corpus_fingerprint != corpus.fingerprint {
            return Err("отпечаток корпуса изменился".to_string());
        }
        if manifest.config != config {
            return Err("параметры нарезки изменились".to_string());
        }
        let mut fixed: StrategyIndex = read_json(&index_dir.join("fixed.json"))?;
        let mut structural: StrategyIndex = read_json(&index_dir.join("structural.json"))?;
        if fixed.chunks.is_empty() || structural.chunks.is_empty() {
            return Err("один из индексов пуст".to_string());
        }
        if fixed.chunks.len() != manifest.counts.chunks_fixed
            || structural.chunks.len() != manifest.counts.chunks_structural
        {
            return Err("количество чанков не совпадает с манифестом".to_string());
        }
        fixed.refit();
        structural.refit();
        let report: Report = read_json(&index_dir.join("report.json"))?;
        let index_files = manifest.files.clone();
        let timings = report.timings.clone();
        Ok(Self {
            corpus,
            fixed,
            structural,
            report,
            manifest,
            timings,
            index_files,
            index_dir: index_dir.to_path_buf(),
            restored: true,
        })
    }

    pub fn strategy(&self, name: &str) -> Result<&StrategyIndex, String> {
        match name {
            "fixed" => Ok(&self.fixed),
            "structural" => Ok(&self.structural),
            other => Err(format!("неизвестная стратегия: {other}")),
        }
    }

    pub fn strategy_mut(&mut self, name: &str) -> Result<&mut StrategyIndex, String> {
        match name {
            "fixed" => Ok(&mut self.fixed),
            "structural" => Ok(&mut self.structural),
            other => Err(format!("неизвестная стратегия: {other}")),
        }
    }

    pub fn find_chunk(&self, strategy: &str, chunk_id: &str) -> Option<&Chunk> {
        self.strategy(strategy)
            .ok()
            .and_then(|index| index.chunks.iter().find(|chunk| chunk.chunk_id == chunk_id))
    }

    pub fn search(
        &self,
        strategy: &str,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let index = self.strategy(strategy)?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let embedded = index.model.embed(query);
        let mut scored: Vec<(f32, &Chunk)> = index
            .chunks
            .iter()
            .map(|chunk| (cosine(&embedded, &chunk.embedding), chunk))
            .collect();
        scored.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top_k = top_k.clamp(1, 30).min(scored.len());
        Ok(scored
            .into_iter()
            .take(top_k)
            .enumerate()
            .map(|(index, (score, chunk))| SearchHit {
                rank: index + 1,
                score: (score * 10_000.0).round() / 10_000.0,
                matched_terms: matched_terms(query, &chunk.embedded_text),
                chunk: chunk.clone(),
            })
            .collect())
    }

    pub fn embedding_dimension(&self) -> usize {
        DIMENSION
    }
}

fn build_strategy(
    strategy: &str,
    corpus: &Corpus,
    config: &ChunkingConfig,
) -> Result<(StrategyIndex, u128, u128), String> {
    let build_start = Instant::now();
    let (label, description) = match strategy {
        "fixed" => (
            "Фиксированное окно",
            format!(
                "Окно {} символов, перекрытие {} символов. Границы не учитывают разметку.",
                config.fixed_size, config.fixed_overlap
            ),
        ),
        "structural" => (
            "Структурная нарезка",
            format!(
                "Заголовки Markdown, top-level элементы Rust, абзацы PDF/TXT. Цель {} символов, максимум {}.",
                config.structural_target, config.structural_max
            ),
        ),
        other => return Err(format!("неизвестная стратегия: {other}")),
    };
    let chunks = if strategy == "fixed" {
        build_fixed(corpus, config)
    } else {
        build_structural(corpus, config)
    };
    let build_ms = build_start.elapsed().as_millis();
    if chunks.is_empty() {
        return Err(format!("стратегия {strategy} не создала ни одного чанка"));
    }

    let embed_start = Instant::now();
    let model = TfIdfModel::fit(chunks.iter().map(|chunk| chunk.embedded_text.as_str()));
    let chunks: Vec<Chunk> = chunks
        .into_iter()
        .map(|mut chunk| {
            chunk.embedding = model.embed(&chunk.embedded_text);
            chunk
        })
        .collect();
    let embed_ms = embed_start.elapsed().as_millis();
    let stats = compute_stats(strategy, &chunks, config);

    Ok((
        StrategyIndex {
            strategy: strategy.to_string(),
            label: label.to_string(),
            description,
            created_at: Local::now().to_rfc3339(),
            config: config.clone(),
            embedding: EmbeddingInfo::default(),
            stats,
            chunks,
            model,
        },
        build_ms,
        embed_ms,
    ))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("сериализация {}: {error}", path.display()))?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, text.as_bytes())
        .map_err(|error| format!("запись {}: {error}", temp.display()))?;
    fs::rename(&temp, path)
        .map_err(|error| format!("переименование {}: {error}", path.display()))?;
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text =
        fs::read_to_string(path).map_err(|error| format!("чтение {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("разбор {}: {error}", path.display()))
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::DocFormat;
    use crate::corpus::{Corpus, Document};
    use std::path::PathBuf;

    fn sample_corpus() -> Corpus {
        let text = "# Документ\n\n## Раздел\n\nПервый абзац про маршрутизацию MCP. Второй абзац про поиск.\n\n\
                    ```rust\nfn main() { println!(\"hello\"); }\n```\n\n- пункт один\n- пункт два\n";
        let document = Document {
            id: "sample".to_string(),
            source: "documents/sample.md".to_string(),
            title: "Документ".to_string(),
            format: DocFormat::Markdown,
            text: text.to_string(),
            chars: text.chars().count(),
            words: text.split_whitespace().count(),
            pages: 1.0,
            headings: crate::corpus::parse_markdown_headings(text),
            warnings: Vec::new(),
        };
        Corpus {
            source_dir: "documents".to_string(),
            loaded_at: "now".to_string(),
            fingerprint: "sample".to_string(),
            documents: vec![document],
            warnings: Vec::new(),
        }
    }

    #[test]
    fn build_save_load_and_search() {
        let dir = std::env::temp_dir().join(format!(
            "lab24-rag-test-{}-{}",
            std::process::id(),
            chrono::Local::now()
                .timestamp_nanos_opt()
                .unwrap_or_default()
        ));
        let config = ChunkingConfig::default();
        let store = IndexStore::build(sample_corpus(), config.clone(), &dir, 0).unwrap();
        assert!(!store.fixed.chunks.is_empty());
        assert!(!store.structural.chunks.is_empty());
        assert!(dir.join("fixed.json").exists());
        assert!(dir.join("structural.json").exists());
        let hits = store.search("structural", "маршрутизация MCP", 3).unwrap();
        assert!(!hits.is_empty());
        drop(store);

        let loaded = IndexStore::load(sample_corpus(), config, &dir).unwrap();
        assert_eq!(
            loaded.fixed.chunks.len(),
            loaded.manifest.counts.chunks_fixed
        );
        assert_eq!(
            loaded.structural.model.chunks(),
            loaded.structural.chunks.len()
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = PathBuf::new();
    }
}
