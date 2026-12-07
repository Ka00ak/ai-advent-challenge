//! Сравнительный отчёт по двум стратегиям нарезки.

use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::chunking::{Chunk, ChunkingConfig, StrategyStats};
use crate::corpus::{Corpus, CorpusStats};
use crate::embedding::EmbeddingInfo;
use crate::index::{APP_VERSION, BuildTimings, IndexFileInfo, StrategyIndex};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrategySummary {
    pub strategy: String,
    pub label: String,
    pub description: String,
    pub index_file: String,
    pub index_bytes: u64,
    pub stats: StrategyStats,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComparisonRow {
    pub key: String,
    pub label: String,
    pub fixed: f64,
    pub structural: f64,
    pub unit: String,
    /// lower | higher | neutral
    pub direction: String,
    pub better: String,
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExampleChunk {
    pub chunk_id: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub kind: String,
    pub chars: usize,
    pub start: usize,
    pub end: usize,
    pub context_prefix: String,
    pub text: String,
    pub flags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Examples {
    pub fixed_problems: Vec<ExampleChunk>,
    pub structural_good: Vec<ExampleChunk>,
    pub structural_problems: Vec<ExampleChunk>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PipelineStage {
    pub key: String,
    pub name: String,
    pub detail: String,
    pub ms: u128,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportSummary {
    pub winner: String,
    pub winner_label: String,
    pub fixed_wins: usize,
    pub structural_wins: usize,
    pub neutral: usize,
    pub findings: Vec<String>,
    pub total_chunks: usize,
    pub documents: usize,
    pub pages: f32,
    pub formats: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub app: String,
    pub version: String,
    pub title: String,
    pub subtitle: String,
    pub generated_at: String,
    pub embedding: EmbeddingInfo,
    pub config: ChunkingConfig,
    pub corpus: CorpusStats,
    pub strategies: Vec<StrategySummary>,
    pub comparison: Vec<ComparisonRow>,
    pub examples: Examples,
    pub pipeline: Vec<PipelineStage>,
    pub timings: BuildTimings,
    pub files: Vec<IndexFileInfo>,
    pub summary: ReportSummary,
}

pub fn build_report(
    corpus: &Corpus,
    fixed: &StrategyIndex,
    structural: &StrategyIndex,
    config: &ChunkingConfig,
    timings: &BuildTimings,
    files: &[IndexFileInfo],
) -> Report {
    let corpus_stats = corpus.stats();
    let fixed_file = files.iter().find(|file| file.strategy == "fixed").cloned();
    let structural_file = files
        .iter()
        .find(|file| file.strategy == "structural")
        .cloned();

    let fixed_stats = &fixed.stats;
    let structural_stats = &structural.stats;
    let fixed_bytes = fixed_file.as_ref().map(|file| file.bytes).unwrap_or(0);
    let structural_bytes = structural_file.as_ref().map(|file| file.bytes).unwrap_or(0);
    let fixed_build_ms = (timings.fixed_build_ms + timings.fixed_embed_ms) as f64;
    let structural_build_ms = (timings.structural_build_ms + timings.structural_embed_ms) as f64;

    let comparison = vec![
        row(
            "chunk_count",
            "Количество чанков",
            fixed_stats.chunk_count as f64,
            structural_stats.chunk_count as f64,
            "шт",
            "neutral",
            "Меньше чанков — компактнее индекс, но важна полнота покрытия.",
        ),
        row(
            "avg_chars",
            "Средний размер",
            fixed_stats.avg_chars as f64,
            structural_stats.avg_chars as f64,
            "симв.",
            "neutral",
            "Структурные чанки менее однородны.",
        ),
        row(
            "max_chars",
            "Максимальный размер",
            fixed_stats.max_chars as f64,
            structural_stats.max_chars as f64,
            "симв.",
            "neutral",
            "Слишком крупные чанки хуже помещаются в контекст.",
        ),
        row(
            "total_tokens",
            "Оценка токенов",
            fixed_stats.total_tokens as f64,
            structural_stats.total_tokens as f64,
            "tok",
            "lower",
            "Оценка по эвристике ~3.6 символа на токен.",
        ),
        row(
            "sentence_splits",
            "Разрывы предложений",
            fixed_stats.sentence_splits as f64,
            structural_stats.sentence_splits as f64,
            "чанков",
            "lower",
            "Чанк начинается или заканчивается внутри предложения.",
        ),
        row(
            "function_splits",
            "Разрывы функций",
            fixed_stats.function_splits as f64,
            structural_stats.function_splits as f64,
            "чанков",
            "lower",
            "Граница чанка попала внутрь top-level элемента Rust.",
        ),
        row(
            "table_splits",
            "Разрывы таблиц",
            fixed_stats.table_splits as f64,
            structural_stats.table_splits as f64,
            "чанков",
            "lower",
            "Граница чанка попала внутрь Markdown-таблицы.",
        ),
        row(
            "list_splits",
            "Разрывы списков",
            fixed_stats.list_splits as f64,
            structural_stats.list_splits as f64,
            "чанков",
            "lower",
            "Граница чанка попала внутрь пункта списка.",
        ),
        row(
            "breaks_anything",
            "Разрывают что-либо",
            fixed_stats.chunks_breaking_anything as f64,
            structural_stats.chunks_breaking_anything as f64,
            "чанков",
            "lower",
            "Объединение разрывов предложения, функции, таблицы и списка.",
        ),
        row(
            "contextless",
            "Без контекста",
            fixed_stats.contextless as f64,
            structural_stats.contextless as f64,
            "чанков",
            "lower",
            "Нет заголовка раздела или сигнатуры кода в самом чанке.",
        ),
        row(
            "with_heading_context",
            "С контекстом",
            fixed_stats.with_heading_context as f64,
            structural_stats.with_heading_context as f64,
            "чанков",
            "higher",
            "Заголовок/сигнатура присутствуют или добавлены в префикс.",
        ),
        row(
            "tiny",
            "Очень мелкие",
            fixed_stats.tiny as f64,
            structural_stats.tiny as f64,
            "чанков",
            "lower",
            "Меньше порога мелкого чанка; могут быть шумом.",
        ),
        row(
            "oversize",
            "Сверх лимита",
            fixed_stats.oversize as f64,
            structural_stats.oversize as f64,
            "чанков",
            "lower",
            "Больше выбранного максимума стратегии.",
        ),
        row(
            "index_bytes",
            "Размер индекса",
            fixed_bytes as f64,
            structural_bytes as f64,
            "байт",
            "lower",
            "JSON с текстом, метаданными и векторами.",
        ),
        row(
            "build_ms",
            "Сборка",
            fixed_build_ms,
            structural_build_ms,
            "мс",
            "lower",
            "Нарезка + эмбеддинги (без записи файлов).",
        ),
    ];

    let mut fixed_wins = 0usize;
    let mut structural_wins = 0usize;
    let mut neutral = 0usize;
    for item in &comparison {
        match item.better.as_str() {
            "fixed" => fixed_wins += 1,
            "structural" => structural_wins += 1,
            _ => neutral += 1,
        }
    }
    let winner = if structural_wins > fixed_wins {
        "structural"
    } else if fixed_wins > structural_wins {
        "fixed"
    } else {
        "tie"
    };
    let winner_label = match winner {
        "structural" => "Структурная нарезка",
        "fixed" => "Фиксированное окно",
        _ => "Ничья",
    }
    .to_string();

    let findings = build_findings(
        &corpus_stats,
        fixed_stats,
        structural_stats,
        fixed_bytes,
        structural_bytes,
    );
    let examples = Examples {
        fixed_problems: pick_problem_examples(&fixed.chunks, 3),
        structural_good: pick_good_examples(&structural.chunks),
        structural_problems: pick_problem_examples(&structural.chunks, 2),
    };

    let pipeline = vec![
        PipelineStage {
            key: "load".to_string(),
            name: "1. Загрузка корпуса".to_string(),
            detail: format!(
                "{} документов → plain text (Markdown, Rust, TXT, PDF)",
                corpus_stats.documents
            ),
            ms: timings.corpus_load_ms,
            ok: true,
        },
        PipelineStage {
            key: "fixed-chunk".to_string(),
            name: "2. Фиксированная нарезка".to_string(),
            detail: format!(
                "{} чанков по {} символов с перекрытием {}",
                fixed_stats.chunk_count, config.fixed_size, config.fixed_overlap
            ),
            ms: timings.fixed_build_ms,
            ok: true,
        },
        PipelineStage {
            key: "fixed-embed".to_string(),
            name: "3. Эмбеддинги fixed".to_string(),
            detail: format!(
                "hashed TF-IDF, {} измерений, {} векторов",
                EmbeddingInfo::default().dimension,
                fixed_stats.chunk_count
            ),
            ms: timings.fixed_embed_ms,
            ok: true,
        },
        PipelineStage {
            key: "structural-chunk".to_string(),
            name: "4. Структурная нарезка".to_string(),
            detail: format!(
                "{} чанков по заголовкам, разделам и элементам кода",
                structural_stats.chunk_count
            ),
            ms: timings.structural_build_ms,
            ok: true,
        },
        PipelineStage {
            key: "structural-embed".to_string(),
            name: "5. Эмбеддинги structural".to_string(),
            detail: format!(
                "контекстный префикс входит в эмбеддинг; {} векторов",
                structural_stats.chunk_count
            ),
            ms: timings.structural_embed_ms,
            ok: true,
        },
        PipelineStage {
            key: "save".to_string(),
            name: "6. Сохранение индексов".to_string(),
            detail: "index/fixed.json и index/structural.json + метаданные".to_string(),
            ms: timings.save_ms,
            ok: true,
        },
        PipelineStage {
            key: "compare".to_string(),
            name: "7. Сравнение".to_string(),
            detail: format!(
                "{} метрик, {} примеров проблемных чанков",
                comparison.len(),
                examples.fixed_problems.len()
            ),
            ms: 0,
            ok: true,
        },
    ];

    let strategies = vec![
        StrategySummary {
            strategy: "fixed".to_string(),
            label: fixed.label.clone(),
            description: fixed.description.clone(),
            index_file: fixed_file
                .map(|file| file.path)
                .unwrap_or_else(|| "index/fixed.json".to_string()),
            index_bytes: fixed_bytes,
            stats: fixed_stats.clone(),
        },
        StrategySummary {
            strategy: "structural".to_string(),
            label: structural.label.clone(),
            description: structural.description.clone(),
            index_file: structural_file
                .map(|file| file.path)
                .unwrap_or_else(|| "index/structural.json".to_string()),
            index_bytes: structural_bytes,
            stats: structural_stats.clone(),
        },
    ];

    Report {
        app: "Day 24 — Citations & Anti-Hallucination".to_string(),
        version: APP_VERSION.to_string(),
        title: "Индексация документов".to_string(),
        subtitle: "Две стратегии нарезки, локальные эмбеддинги, JSON-индексы и RAG".to_string(),
        generated_at: Local::now().to_rfc3339(),
        embedding: EmbeddingInfo::default(),
        config: config.clone(),
        corpus: corpus_stats.clone(),
        strategies,
        comparison,
        examples,
        pipeline,
        timings: timings.clone(),
        files: files.to_vec(),
        summary: ReportSummary {
            winner: winner.to_string(),
            winner_label,
            fixed_wins,
            structural_wins,
            neutral,
            findings,
            total_chunks: fixed_stats.chunk_count + structural_stats.chunk_count,
            documents: corpus_stats.documents,
            pages: corpus_stats.pages,
            formats: corpus_stats.formats.len(),
        },
    }
}

fn row(
    key: &str,
    label: &str,
    fixed: f64,
    structural: f64,
    unit: &str,
    direction: &str,
    note: &str,
) -> ComparisonRow {
    let better = match direction {
        "lower" if fixed < structural => "fixed",
        "lower" if structural < fixed => "structural",
        "higher" if fixed > structural => "fixed",
        "higher" if structural > fixed => "structural",
        _ => "none",
    };
    ComparisonRow {
        key: key.to_string(),
        label: label.to_string(),
        fixed: round4(fixed),
        structural: round4(structural),
        unit: unit.to_string(),
        direction: direction.to_string(),
        better: better.to_string(),
        note: note.to_string(),
    }
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn build_findings(
    corpus: &CorpusStats,
    fixed: &StrategyStats,
    structural: &StrategyStats,
    fixed_bytes: u64,
    structural_bytes: u64,
) -> Vec<String> {
    let mut findings = Vec::new();
    findings.push(format!(
        "Корпус: {} документов, {:.1} страниц, {} символов, {} {}.",
        corpus.documents,
        corpus.pages,
        corpus.chars,
        corpus.formats.len(),
        plural_ru(corpus.formats.len(), "формат", "формата", "форматов")
    ));
    findings.push(format!(
        "Чанков: {} при фиксированной нарезке и {} при структурной.",
        fixed.chunk_count, structural.chunk_count
    ));
    if fixed.sentence_splits > 0 {
        let reduction = (fixed.sentence_splits as f32 - structural.sentence_splits as f32)
            / fixed.sentence_splits as f32
            * 100.0;
        findings.push(format!(
            "Разрывы предложений: {} → {} ({:.0}% меньше).",
            fixed.sentence_splits,
            structural.sentence_splits,
            reduction.max(-999.0)
        ));
    }
    findings.push(format!(
        "Без контекста: {} → {} {}; с заголовком/сигнатурой: {} → {}.",
        fixed.contextless,
        structural.contextless,
        plural_ru(structural.contextless, "чанк", "чанка", "чанков"),
        fixed.with_heading_context,
        structural.with_heading_context
    ));
    findings.push(format!(
        "Разрывы функций: {} → {}, таблиц: {} → {}, списков: {} → {}.",
        fixed.function_splits,
        structural.function_splits,
        fixed.table_splits,
        structural.table_splits,
        fixed.list_splits,
        structural.list_splits
    ));
    let size_delta = if fixed_bytes > 0 {
        (structural_bytes as f64 - fixed_bytes as f64) / fixed_bytes as f64 * 100.0
    } else {
        0.0
    };
    findings.push(format!(
        "Цена структурной нарезки: {} {} {}, индекс на {:.1}% больше fixed.",
        structural.tiny,
        plural_ru(structural.tiny, "мелкий", "мелких", "мелких"),
        plural_ru(structural.tiny, "чанк", "чанка", "чанков"),
        size_delta
    ));
    findings
}

fn plural_ru<'a>(value: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    match (value % 10, value % 100) {
        (1, 11) => one,
        (1, _) => one,
        (2..=4, 12..=14) => many,
        (2..=4, _) => few,
        _ => many,
    }
}

fn pick_problem_examples(chunks: &[Chunk], limit: usize) -> Vec<ExampleChunk> {
    let mut candidates: Vec<&Chunk> = chunks
        .iter()
        .filter(|chunk| chunk.breaks_anything() || chunk.is_contextless)
        .collect();
    candidates.sort_by_key(|chunk| std::cmp::Reverse(problem_score(chunk)));
    candidates.into_iter().take(limit).map(example).collect()
}

fn problem_score(chunk: &Chunk) -> usize {
    let mut score = 0usize;
    score += chunk.splits_sentence as usize;
    score += chunk.splits_function as usize;
    score += chunk.splits_table as usize;
    score += chunk.splits_list as usize;
    score += chunk.is_contextless as usize;
    score
}

fn pick_good_examples(chunks: &[Chunk]) -> Vec<ExampleChunk> {
    let mut out = Vec::new();
    for kind in ["prose", "code", "table", "list"] {
        if let Some(chunk) = chunks.iter().find(|chunk| {
            chunk.kind == kind && !chunk.breaks_anything() && !chunk.is_contextless && !chunk.tiny
        }) {
            out.push(example(chunk));
        }
    }
    out.truncate(3);
    if out.is_empty() {
        out.extend(chunks.iter().take(3).map(example));
    }
    out
}

fn example(chunk: &Chunk) -> ExampleChunk {
    let mut flags = Vec::new();
    if chunk.splits_sentence {
        flags.push("разрыв предложения".to_string());
    }
    if chunk.splits_function {
        flags.push("разрыв функции".to_string());
    }
    if chunk.splits_table {
        flags.push("разрыв таблицы".to_string());
    }
    if chunk.splits_list {
        flags.push("разрыв списка".to_string());
    }
    if chunk.is_contextless {
        flags.push("без контекста".to_string());
    } else {
        flags.push("контекст сохранён".to_string());
    }
    if chunk.oversize {
        flags.push("сверх лимита".to_string());
    }
    if chunk.tiny {
        flags.push("мелкий чанк".to_string());
    }
    ExampleChunk {
        chunk_id: chunk.chunk_id.clone(),
        source: chunk.source.clone(),
        title: chunk.title.clone(),
        section: chunk.section.clone(),
        kind: chunk.kind.clone(),
        chars: chunk.chars,
        start: chunk.start,
        end: chunk.end,
        context_prefix: chunk.context_prefix.clone(),
        text: chunk.text.chars().take(1000).collect(),
        flags,
    }
}
