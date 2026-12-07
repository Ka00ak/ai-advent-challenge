//! Две стратегии нарезки: фиксированное окно и структурная нарезка.
//!
//! Для каждого чанка сохраняются метаданные и флаги границ. Именно по флагам
//! считается сравнение: разрыв предложения, функции, таблицы, списка и потеря
//! заголовка/сигнатуры.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::corpus::{Corpus, DocFormat, Document};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkingConfig {
    pub fixed_size: usize,
    pub fixed_overlap: usize,
    pub structural_target: usize,
    pub structural_max: usize,
    pub tiny_threshold: usize,
}

impl Default for ChunkingConfig {
    fn default() -> Self {
        Self {
            fixed_size: 1200,
            fixed_overlap: 150,
            structural_target: 1300,
            structural_max: 1800,
            tiny_threshold: 240,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chunk {
    pub chunk_id: String,
    pub strategy: String,
    pub source: String,
    pub title: String,
    pub section: String,
    pub section_path: Vec<String>,
    pub chunk_index: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub context_prefix: String,
    pub embedded_text: String,
    pub kind: String,
    pub language: String,
    pub chars: usize,
    pub words: usize,
    pub estimated_tokens: usize,
    pub has_heading_context: bool,
    pub code_has_signature: bool,
    pub starts_mid_sentence: bool,
    pub ends_mid_sentence: bool,
    pub splits_sentence: bool,
    pub splits_function: bool,
    pub splits_table: bool,
    pub splits_list: bool,
    pub is_contextless: bool,
    pub oversize: bool,
    pub tiny: bool,
    pub embedding: Vec<f32>,
}

impl Chunk {
    pub fn breaks_anything(&self) -> bool {
        self.splits_sentence || self.splits_function || self.splits_table || self.splits_list
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SizeBucket {
    pub label: String,
    pub min: usize,
    pub max: Option<usize>,
    pub count: usize,
    pub percent: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrategyStats {
    pub strategy: String,
    pub chunk_count: usize,
    pub total_chars: usize,
    pub total_embedded_chars: usize,
    pub total_tokens: usize,
    pub avg_chars: f32,
    pub median_chars: usize,
    pub min_chars: usize,
    pub max_chars: usize,
    pub avg_tokens: f32,
    pub sentence_splits: usize,
    pub function_splits: usize,
    pub table_splits: usize,
    pub list_splits: usize,
    pub chunks_breaking_anything: usize,
    pub contextless: usize,
    pub tiny: usize,
    pub oversize: usize,
    pub code_chunks: usize,
    pub code_without_signature: usize,
    pub markdown_chunks: usize,
    pub with_heading_context: usize,
    pub sentence_break_pct: f32,
    pub function_break_pct: f32,
    pub table_break_pct: f32,
    pub list_break_pct: f32,
    pub chunks_breaking_anything_pct: f32,
    pub contextless_pct: f32,
    pub tiny_pct: f32,
    pub oversize_pct: f32,
    pub kinds: BTreeMap<String, usize>,
    pub size_buckets: Vec<SizeBucket>,
}

pub fn build_fixed(corpus: &Corpus, config: &ChunkingConfig) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut counter = 0usize;
    for document in &corpus.documents {
        let boundaries = BoundaryMap::new(document);
        let code_sections = if document.is_code() {
            rust_sections(document)
        } else {
            Vec::new()
        };
        let mut start = 0usize;
        while start < document.text.len() {
            let mut end = floor_char_boundary(
                &document.text,
                (start + config.fixed_size).min(document.text.len()),
            );
            if end <= start {
                break;
            }
            // Не начинаем чанк с пробелов: это уменьшает мусор, но не
            // выравнивает границу по предложению — стратегия остаётся
            // фиксированной.
            while start < end
                && document.text[start..]
                    .chars()
                    .next()
                    .map(|ch| ch.is_whitespace())
                    .unwrap_or(false)
            {
                start += document.text[start..].chars().next().unwrap().len_utf8();
            }
            if start >= end {
                break;
            }
            end = floor_char_boundary(&document.text, end);
            let text = document.text[start..end].to_string();
            if !text.trim().is_empty() {
                let (heading_title, heading_path) = document.heading_at(start);
                let (section, section_path) = if document.is_code() {
                    let name = code_sections
                        .iter()
                        .rev()
                        .find(|section| section.start <= start)
                        .map(|section| section.name.clone())
                        .unwrap_or_else(|| "module".to_string());
                    (name.clone(), vec![document.title.clone(), name])
                } else {
                    let path = if heading_path.is_empty() {
                        vec![document.title.clone()]
                    } else {
                        heading_path
                    };
                    let section = if heading_title.is_empty() {
                        document.title.clone()
                    } else {
                        heading_title
                    };
                    (section, path)
                };
                counter += 1;
                chunks.push(finalize(
                    document,
                    &boundaries,
                    Draft {
                        start,
                        end,
                        text,
                        context_prefix: String::new(),
                        section,
                        section_path,
                    },
                    "fixed",
                    counter,
                    config,
                ));
            }
            if end >= document.text.len() {
                break;
            }
            let next =
                floor_char_boundary(&document.text, end.saturating_sub(config.fixed_overlap));
            start = if next <= start { end } else { next };
        }
    }
    chunks
}

pub fn build_structural(corpus: &Corpus, config: &ChunkingConfig) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut counter = 0usize;
    for document in &corpus.documents {
        let boundaries = BoundaryMap::new(document);
        let drafts = match document.format {
            DocFormat::Markdown => markdown_drafts(document, config),
            DocFormat::Rust => rust_drafts(document, config),
            DocFormat::Text | DocFormat::Pdf => text_drafts(document, config),
        };
        for draft in drafts {
            if draft.text.trim().is_empty() {
                continue;
            }
            counter += 1;
            chunks.push(finalize(
                document,
                &boundaries,
                draft,
                "structural",
                counter,
                config,
            ));
        }
    }
    chunks
}

struct Draft {
    start: usize,
    end: usize,
    text: String,
    context_prefix: String,
    section: String,
    section_path: Vec<String>,
}

fn finalize(
    document: &Document,
    boundaries: &BoundaryMap,
    draft: Draft,
    strategy: &str,
    index: usize,
    config: &ChunkingConfig,
) -> Chunk {
    let chars = draft.text.chars().count();
    let words = draft.text.split_whitespace().count();
    let estimated_tokens = ((chars as f32) / 3.6).ceil() as usize;
    let embedded_text = if draft.context_prefix.is_empty() {
        draft.text.clone()
    } else {
        format!("{}\n\n{}", draft.context_prefix, draft.text)
    };
    let is_code = document.is_code();
    let code_has_signature = if is_code {
        has_code_signature(&draft.text)
            || has_code_signature(&draft.context_prefix)
            || (!draft.context_prefix.is_empty() && has_code_signature(&draft.section))
    } else {
        false
    };
    let has_heading_context = if is_code {
        code_has_signature || !draft.context_prefix.is_empty()
    } else {
        !draft.context_prefix.is_empty() || contains_heading(&draft.text)
    };
    let starts_mid_sentence = if is_code {
        false
    } else {
        starts_mid_sentence(document, &draft.text, draft.start)
    };
    let ends_mid_sentence = if is_code {
        false
    } else {
        ends_mid_sentence(document, &draft.text, draft.end)
    };
    let splits_function = if is_code {
        boundaries.inside_function(draft.start) || boundaries.inside_function(draft.end)
    } else {
        false
    };
    let splits_table = if matches!(document.format, DocFormat::Markdown) {
        boundaries.inside_table(draft.start) || boundaries.inside_table(draft.end)
    } else {
        false
    };
    let splits_list = if matches!(document.format, DocFormat::Markdown) {
        boundaries.inside_list(draft.start) || boundaries.inside_list(draft.end)
    } else {
        false
    };
    let is_contextless = if is_code {
        !code_has_signature
    } else {
        !has_heading_context
    };
    let max = if strategy == "fixed" {
        config.fixed_size
    } else {
        config.structural_max
    };
    let kind = classify_kind(document, &draft.text);
    Chunk {
        chunk_id: format!("{strategy}-{index:04}"),
        strategy: strategy.to_string(),
        source: document.source.clone(),
        title: document.title.clone(),
        section: if draft.section.trim().is_empty() {
            document.title.clone()
        } else {
            draft.section
        },
        section_path: draft.section_path,
        chunk_index: index,
        start: draft.start,
        end: draft.end,
        text: draft.text,
        context_prefix: draft.context_prefix,
        embedded_text,
        kind,
        language: if is_code {
            "rust".to_string()
        } else if matches!(document.format, DocFormat::Pdf) {
            "pdf".to_string()
        } else {
            "text".to_string()
        },
        chars,
        words,
        estimated_tokens,
        has_heading_context,
        code_has_signature,
        starts_mid_sentence,
        ends_mid_sentence,
        splits_sentence: starts_mid_sentence || ends_mid_sentence,
        splits_function,
        splits_table,
        splits_list,
        is_contextless,
        oversize: chars > max,
        tiny: chars < config.tiny_threshold,
        embedding: Vec::new(),
    }
}

fn markdown_drafts(document: &Document, config: &ChunkingConfig) -> Vec<Draft> {
    let text = &document.text;
    let headings = &document.headings;
    let mut drafts = Vec::new();

    if headings.is_empty() {
        return text_drafts(document, config);
    }

    // Текст до первого заголовка (например, вступление или badge-строки).
    if headings[0].pos > 0 {
        let segment = text[..headings[0].pos].trim();
        if !segment.is_empty() {
            push_packed(
                &mut drafts,
                text,
                0,
                headings[0].pos,
                document.title.clone(),
                vec![document.title.clone()],
                config,
            );
        }
    }

    for (index, heading) in headings.iter().enumerate() {
        let line_end = text[heading.pos..]
            .find('\n')
            .map(|relative| heading.pos + relative + 1)
            .unwrap_or(text.len());
        let body_end = headings
            .get(index + 1)
            .map(|next| next.pos)
            .unwrap_or(text.len());
        if line_end >= body_end {
            continue;
        }
        let path = if heading.path.is_empty() {
            vec![heading.title.clone()]
        } else {
            heading.path.clone()
        };
        push_packed(
            &mut drafts,
            text,
            line_end,
            body_end,
            heading.title.clone(),
            path,
            config,
        );
    }
    drafts
}

fn push_packed(
    drafts: &mut Vec<Draft>,
    text: &str,
    start: usize,
    end: usize,
    section: String,
    path: Vec<String>,
    config: &ChunkingConfig,
) {
    let start = ceil_char_boundary(text, start);
    let end = floor_char_boundary(text, end);
    if start >= end || text[start..end].trim().is_empty() {
        return;
    }
    let context = if path.is_empty() {
        section.clone()
    } else {
        path.join(" → ")
    };
    let blocks = paragraph_ranges(text, start, end);
    let ranges = pack_blocks(
        text,
        &blocks,
        config.structural_target,
        config.structural_max,
    );
    for (range_start, range_end) in ranges {
        let (range_start, range_end) = trim_range(text, range_start, range_end);
        if range_start >= range_end || text[range_start..range_end].trim().is_empty() {
            continue;
        }
        drafts.push(Draft {
            start: range_start,
            end: range_end,
            text: text[range_start..range_end].to_string(),
            context_prefix: context.clone(),
            section: section.clone(),
            section_path: path.clone(),
        });
    }
}

fn text_drafts(document: &Document, config: &ChunkingConfig) -> Vec<Draft> {
    let text = &document.text;
    let blocks = paragraph_ranges(text, 0, text.len());
    let ranges = pack_blocks(
        text,
        &blocks,
        config.structural_target,
        config.structural_max,
    );
    let mut drafts = Vec::new();
    for (start, end) in ranges {
        let (start, end) = trim_range(text, start, end);
        if start >= end || text[start..end].trim().is_empty() {
            continue;
        }
        drafts.push(Draft {
            start,
            end,
            text: text[start..end].to_string(),
            context_prefix: document.title.clone(),
            section: document.title.clone(),
            section_path: vec![document.title.clone()],
        });
    }
    drafts
}

#[derive(Clone, Debug)]
struct CodeSection {
    start: usize,
    end: usize,
    name: String,
}

fn rust_drafts(document: &Document, config: &ChunkingConfig) -> Vec<Draft> {
    let text = &document.text;
    let sections = rust_sections(document);
    if sections.is_empty() {
        return text_drafts(document, config);
    }
    let mut drafts = Vec::new();
    for section in sections {
        let (start, end) = trim_range(text, section.start, section.end);
        if start >= end || text[start..end].trim().is_empty() {
            continue;
        }
        let context = format!("{} → {}", document.title, section.name);
        let path = vec![document.title.clone(), section.name.clone()];
        if end - start <= config.structural_max {
            drafts.push(Draft {
                start,
                end,
                text: text[start..end].to_string(),
                context_prefix: context,
                section: section.name,
                section_path: path,
            });
        } else {
            let ranges = split_large(text, start, end, config.structural_max, true);
            for (part_start, part_end) in ranges {
                let (part_start, part_end) = trim_range(text, part_start, part_end);
                if part_start >= part_end {
                    continue;
                }
                drafts.push(Draft {
                    start: part_start,
                    end: part_end,
                    text: text[part_start..part_end].to_string(),
                    context_prefix: context.clone(),
                    section: section.name.clone(),
                    section_path: path.clone(),
                });
            }
        }
    }
    drafts
}

fn rust_sections(document: &Document) -> Vec<CodeSection> {
    let text = &document.text;
    let depth = brace_depths(text);
    let lines = line_ranges(text);
    let mut starts: Vec<usize> = Vec::new();
    for (index, (start, end)) in lines.iter().enumerate() {
        if depth.get(*start).copied().unwrap_or(0) != 0 {
            continue;
        }
        let line = &text[*start..*end];
        if !is_rust_item_line(line) {
            continue;
        }
        let mut first_line = index;
        while first_line > 0 {
            let (prev_start, prev_end) = lines[first_line - 1];
            let prev = text[prev_start..prev_end].trim_start();
            if prev.starts_with("//") || prev.starts_with("#[") || prev.starts_with("#![") {
                first_line -= 1;
            } else if prev.is_empty() && first_line >= 2 {
                let (before_start, before_end) = lines[first_line - 2];
                let before = text[before_start..before_end].trim_start();
                if before.starts_with("//") || before.starts_with("#[") || before.starts_with("#![")
                {
                    first_line -= 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        let start_pos = lines[first_line].0;
        if starts.last().copied() == Some(start_pos) {
            continue;
        }
        starts.push(start_pos);
    }
    starts.sort_unstable();
    starts.dedup();

    let mut sections = Vec::new();
    if let Some(first) = starts.first().copied()
        && !text[..first].trim().is_empty()
    {
        sections.push(CodeSection {
            start: 0,
            end: first,
            name: "module header".to_string(),
        });
    }
    for (index, start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(text.len());
        let line_end = text[*start..]
            .find('\n')
            .map(|relative| *start + relative)
            .unwrap_or(end);
        let name = item_name(&text[*start..line_end]);
        sections.push(CodeSection {
            start: *start,
            end,
            name,
        });
    }
    sections
}

fn item_name(line: &str) -> String {
    let clean = line
        .trim()
        .trim_start_matches("pub(crate) ")
        .trim_start_matches("pub ")
        .trim_start_matches("pub(super) ")
        .trim_start_matches("pub(self) ")
        .trim_start_matches("pub(in crate) ");
    let cut = clean.find(['{', ';']).unwrap_or(clean.len());
    let name = clean[..cut].trim();
    if name.is_empty() {
        "item".to_string()
    } else {
        name.chars().take(100).collect()
    }
}

fn is_rust_item_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("#[")
        || trimmed.starts_with("#![")
        || trimmed.starts_with('*')
    {
        return false;
    }
    let mut words = trimmed.split_whitespace();
    for word in words.by_ref().take(6) {
        if word == "pub"
            || word.starts_with("pub(")
            || word == "unsafe"
            || word == "async"
            || word == "default"
            || word == "auto"
            || word == "extern"
            || word.starts_with("extern")
        {
            continue;
        }
        return word.starts_with("fn")
            || word.starts_with("struct")
            || word.starts_with("enum")
            || word.starts_with("trait")
            || word.starts_with("impl")
            || word.starts_with("mod")
            || word.starts_with("type")
            || word.starts_with("const")
            || word.starts_with("static")
            || word.starts_with("macro_rules!");
    }
    false
}

fn has_code_signature(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('*')
            || trimmed.starts_with("#[")
        {
            return false;
        }
        [
            "fn ", "struct ", "enum ", "trait ", "impl", "mod ", "const ", "static ", "type ",
        ]
        .iter()
        .any(|keyword| {
            trimmed.starts_with(keyword)
                || trimmed
                    .strip_prefix("pub ")
                    .map(|rest| rest.starts_with(keyword))
                    .unwrap_or(false)
                || trimmed
                    .strip_prefix("pub(crate) ")
                    .map(|rest| rest.starts_with(keyword))
                    .unwrap_or(false)
                || trimmed
                    .strip_prefix("async ")
                    .map(|rest| rest.starts_with(keyword))
                    .unwrap_or(false)
        })
    })
}

fn paragraph_ranges(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    let mut block_start = start;
    let mut offset = start;
    let mut has_content = false;
    let mut in_fence = false;
    for line in text[start..end].split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            if !has_content {
                block_start = line_start;
                has_content = true;
            }
            continue;
        }
        if trimmed.is_empty() && !in_fence {
            if has_content {
                blocks.push((block_start, line_start));
                has_content = false;
            }
            block_start = offset;
        } else if !has_content {
            block_start = line_start;
            has_content = true;
        }
    }
    if has_content {
        blocks.push((block_start, end));
    }
    if blocks.is_empty() {
        blocks.push((start, end));
    }
    blocks
}

fn pack_blocks(
    text: &str,
    blocks: &[(usize, usize)],
    target: usize,
    max: usize,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut current: Option<(usize, usize)> = None;
    for (start, end) in blocks {
        if *start >= *end {
            continue;
        }
        let length = end - start;
        if length > max {
            if let Some(block) = current.take() {
                out.push(block);
            }
            out.extend(split_large(text, *start, *end, max, false));
            continue;
        }
        match current {
            None => current = Some((*start, *end)),
            Some((current_start, current_end)) => {
                if (current_end - current_start) + 1 + length <= target {
                    current = Some((current_start, *end));
                } else {
                    out.push((current_start, current_end));
                    current = Some((*start, *end));
                }
            }
        }
    }
    if let Some(block) = current {
        out.push(block);
    }
    out
}

fn split_large(
    text: &str,
    start: usize,
    end: usize,
    max: usize,
    prefer_lines: bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let hard_end = floor_char_boundary(text, (cursor + max).min(end));
        if hard_end >= end {
            out.push((cursor, end));
            break;
        }
        let mut cut = hard_end;
        if prefer_lines {
            if let Some(relative) = text[cursor..hard_end].rfind('\n')
                && cursor + relative > cursor + max / 2
            {
                cut = cursor + relative + 1;
            }
        } else {
            let window = &text[cursor..hard_end];
            let mut last_terminator = None;
            let mut last_space = None;
            for (relative, ch) in window.char_indices() {
                if ch.is_whitespace() {
                    last_space = Some(relative);
                    if relative > 0 {
                        let before = window[..relative].chars().next_back().unwrap_or(' ');
                        if matches!(before, '.' | '!' | '?' | ';' | ':') {
                            last_terminator = Some(relative + ch.len_utf8());
                        }
                    }
                }
            }
            if let Some(relative) = last_terminator
                && cursor + relative > cursor + max / 2
            {
                cut = cursor + relative;
            } else if let Some(relative) = last_space
                && cursor + relative > cursor + max / 2
            {
                cut = cursor + relative;
            }
        }
        cut = floor_char_boundary(text, cut);
        if cut <= cursor {
            cut = hard_end;
        }
        out.push((cursor, cut));
        cursor = cut;
    }
    out
}

fn classify_kind(document: &Document, text: &str) -> String {
    if document.is_code() {
        return "code".to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return "prose".to_string();
    }
    let mut table = 0usize;
    let mut list = 0usize;
    let mut code = 0usize;
    let mut in_fence = false;
    for line in &lines {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            code += 1;
        } else if in_fence {
            code += 1;
        } else if trimmed.starts_with('|') {
            table += 1;
        } else if is_list_line(trimmed) {
            list += 1;
        }
    }
    let total = lines.len().max(1);
    if table * 4 >= total {
        "table".to_string()
    } else if code * 4 >= total {
        "code".to_string()
    } else if list * 3 >= total {
        "list".to_string()
    } else {
        "prose".to_string()
    }
}

fn contains_heading(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
        (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ')
    })
}

fn starts_mid_sentence(document: &Document, chunk_text: &str, pos: usize) -> bool {
    if pos == 0 || chunk_text.trim().is_empty() {
        return false;
    }
    let text = &document.text;
    let start = pos + (text[pos..].len() - text[pos..].trim_start().len());
    if start == 0 {
        return false;
    }
    let before = &text[..start];
    let previous = before.chars().next_back().unwrap_or('\n');
    if matches!(previous, '.' | '!' | '?' | ';' | ':') {
        return false;
    }
    if previous == '\n' {
        let line_start = before[..before.len() - 1]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let previous_line = before[line_start..before.len() - 1].trim();
        if previous_line.is_empty()
            || is_structural_line(previous_line)
            || previous_line
                .chars()
                .next_back()
                .map(|ch| matches!(ch, '.' | '!' | '?' | ';' | ':'))
                .unwrap_or(false)
        {
            return false;
        }
        return true;
    }
    // Начало сразу после маркера списка — это начало пункта, а не середина
    // предложения.
    let line_start = before.rfind('\n').map(|index| index + 1).unwrap_or(0);
    let prefix = before[line_start..].trim();
    !is_list_marker(prefix)
}

fn ends_mid_sentence(document: &Document, chunk_text: &str, pos: usize) -> bool {
    if pos >= document.text.len() || chunk_text.trim().is_empty() {
        return false;
    }
    let text = &document.text;
    let last = chunk_text
        .chars()
        .rev()
        .find(|ch| !ch.is_whitespace())
        .unwrap_or('\n');
    if matches!(last, '.' | '!' | '?' | ';' | ':' | '}' | ']') {
        return false;
    }
    let rest = &text[pos..];
    let trimmed = rest.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    let leading = &rest[..rest.len() - trimmed.len()];
    if leading.contains("\n\n") {
        return false;
    }
    if leading.contains('\n') {
        let next_line = trimmed.lines().next().unwrap_or("").trim();
        if next_line.is_empty() || is_structural_line(next_line) {
            return false;
        }
    }
    true
}

fn is_structural_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ')
        || trimmed.starts_with("```")
        || trimmed.starts_with('|')
        || is_list_line(trimmed)
}

fn is_list_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("- ") {
        return !rest.trim().is_empty();
    }
    if let Some(rest) = trimmed.strip_prefix("* ") {
        return !rest.trim().is_empty();
    }
    if let Some(rest) = trimmed.strip_prefix("+ ") {
        return !rest.trim().is_empty();
    }
    let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(rest) = rest.strip_prefix(". ") {
            return !rest.trim().is_empty();
        }
    }
    false
}

fn is_list_marker(prefix: &str) -> bool {
    let trimmed = prefix.trim();
    trimmed == "-"
        || trimmed == "*"
        || trimmed == "+"
        || trimmed.ends_with('.')
            && trimmed[..trimmed.len().saturating_sub(1)]
                .chars()
                .all(|ch| ch.is_ascii_digit())
}

fn line_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for line in text.split_inclusive('\n') {
        lines.push((start, start + line.len()));
        start += line.len();
    }
    if start < text.len() {
        lines.push((start, text.len()));
    }
    lines
}

fn brace_depths(text: &str) -> Vec<i32> {
    let bytes = text.as_bytes();
    let mut depth = vec![0i32; bytes.len() + 1];
    let mut level = 0i32;
    let mut line_comment = false;
    let mut block_comment = 0usize;
    let mut string = false;
    let mut escape = false;
    let mut raw = false;
    let mut raw_hashes = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        depth[index] = level;
        let byte = bytes[index];
        if line_comment {
            if byte == b'\n' {
                line_comment = false;
            }
            index += 1;
            continue;
        }
        if block_comment > 0 {
            if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
                block_comment += 1;
                index += 2;
                continue;
            }
            if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                block_comment -= 1;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        if raw {
            if byte == b'"' {
                let mut hashes = 0usize;
                while bytes.get(index + 1 + hashes) == Some(&b'#') {
                    hashes += 1;
                }
                if hashes == raw_hashes {
                    raw = false;
                    index += 1 + hashes;
                    continue;
                }
            }
            index += 1;
            continue;
        }
        if string {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            line_comment = true;
            index += 2;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            block_comment = 1;
            index += 2;
            continue;
        }
        if byte == b'r' {
            let mut hashes = 0usize;
            while bytes.get(index + 1 + hashes) == Some(&b'#') {
                hashes += 1;
            }
            if bytes.get(index + 1 + hashes) == Some(&b'"') {
                raw = true;
                raw_hashes = hashes;
                index += 2 + hashes;
                continue;
            }
        }
        if byte == b'"' {
            string = true;
            index += 1;
            continue;
        }
        if byte == b'{' {
            level += 1;
        } else if byte == b'}' {
            level = (level - 1).max(0);
        }
        index += 1;
    }
    depth[bytes.len()] = level;
    depth
}

struct BoundaryMap {
    table_blocks: Vec<(usize, usize)>,
    list_items: Vec<(usize, usize)>,
    function_ranges: Vec<(usize, usize)>,
}

impl BoundaryMap {
    fn new(document: &Document) -> Self {
        let table_blocks = if matches!(document.format, DocFormat::Markdown) {
            table_blocks(&document.text)
        } else {
            Vec::new()
        };
        let list_items = if matches!(document.format, DocFormat::Markdown) {
            list_items(&document.text)
        } else {
            Vec::new()
        };
        let function_ranges = if document.is_code() {
            function_ranges(&document.text)
        } else {
            Vec::new()
        };
        Self {
            table_blocks,
            list_items,
            function_ranges,
        }
    }

    fn inside_table(&self, pos: usize) -> bool {
        self.table_blocks
            .iter()
            .any(|(start, end)| pos > *start && pos < *end)
    }

    fn inside_list(&self, pos: usize) -> bool {
        self.list_items
            .iter()
            .any(|(start, end)| pos > *start && pos < *end)
    }

    fn inside_function(&self, pos: usize) -> bool {
        self.function_ranges
            .iter()
            .any(|(start, end)| pos > *start && pos < *end)
    }
}

fn table_blocks(text: &str) -> Vec<(usize, usize)> {
    let lines = line_ranges(text);
    let mut blocks = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let (start, _) = lines[index];
        let line = &text[lines[index].0..lines[index].1];
        if line.trim_start().starts_with('|') {
            let block_start = start;
            let mut block_end = trim_end_position(text, lines[index].1);
            index += 1;
            while index < lines.len() {
                let (next_start, next_end) = lines[index];
                if text[next_start..next_end].trim_start().starts_with('|') {
                    block_end = trim_end_position(text, next_end);
                    index += 1;
                } else {
                    break;
                }
            }
            blocks.push((block_start, block_end));
        } else {
            index += 1;
        }
    }
    blocks
}

fn function_ranges(text: &str) -> Vec<(usize, usize)> {
    let depth = brace_depths(text);
    let lines = line_ranges(text);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for (start, end) in lines {
        let line = &text[start..end];
        if !is_fn_line(line) {
            continue;
        }
        let base_depth = depth.get(start).copied().unwrap_or(0);
        // Ищем открывающую скобку тела именно на глубине объявления.
        let mut open = None;
        let mut index = start;
        while index < end {
            if bytes[index] == b'{' && depth.get(index).copied().unwrap_or(0) == base_depth {
                open = Some(index);
                break;
            }
            index += 1;
        }
        let Some(open) = open else {
            // trait-метод без тела (`fn foo();`) — не считаем телом функции.
            continue;
        };
        let mut close = None;
        let mut index = open + 1;
        while index < text.len() {
            if bytes[index] == b'}' && depth.get(index).copied().unwrap_or(0) == base_depth + 1 {
                close = Some(index);
                break;
            }
            index += 1;
        }
        let function_end = close.map(|close| close + 1).unwrap_or(end);
        if function_end > start {
            out.push((start, function_end));
        }
    }
    out
}

fn is_fn_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("#[") {
        return false;
    }
    for word in trimmed.split_whitespace().take(6) {
        if word == "pub"
            || word.starts_with("pub(")
            || word == "unsafe"
            || word == "async"
            || word == "const"
            || word == "extern"
            || word.starts_with("extern")
        {
            continue;
        }
        return word.starts_with("fn");
    }
    false
}

fn list_items(text: &str) -> Vec<(usize, usize)> {
    let lines = line_ranges(text);
    let mut items = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let (start, end) = lines[index];
        let line = &text[start..end];
        let indent = line.len() - line.trim_start().len();
        if !is_list_line(line) {
            index += 1;
            continue;
        }
        let item_start = start;
        let mut item_end = trim_end_position(text, end);
        index += 1;
        while index < lines.len() {
            let (next_start, next_end) = lines[index];
            let next = &text[next_start..next_end];
            if next.trim().is_empty() {
                break;
            }
            let next_indent = next.len() - next.trim_start().len();
            if next_indent <= indent && is_list_line(next) {
                break;
            }
            if next_indent < indent {
                break;
            }
            item_end = trim_end_position(text, next_end);
            index += 1;
        }
        items.push((item_start, item_end));
    }
    items
}

fn trim_end_position(text: &str, end: usize) -> usize {
    let mut end = floor_char_boundary(text, end);
    while end > 0 {
        let ch = text[..end].chars().next_back().unwrap();
        if ch.is_whitespace() {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn trim_range(text: &str, start: usize, end: usize) -> (usize, usize) {
    let mut start = ceil_char_boundary(text, start);
    let mut end = floor_char_boundary(text, end);
    while start < end {
        let ch = text[start..].chars().next().unwrap();
        if ch.is_whitespace() {
            start += ch.len_utf8();
        } else {
            break;
        }
    }
    while end > start {
        let ch = text[..end].chars().next_back().unwrap();
        if ch.is_whitespace() {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    (start, end)
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

pub fn compute_stats(strategy: &str, chunks: &[Chunk], config: &ChunkingConfig) -> StrategyStats {
    let mut sizes: Vec<usize> = chunks.iter().map(|chunk| chunk.chars).collect();
    sizes.sort_unstable();
    let count = chunks.len().max(1);
    let total_chars: usize = chunks.iter().map(|chunk| chunk.chars).sum();
    let total_embedded_chars: usize = chunks
        .iter()
        .map(|chunk| chunk.embedded_text.chars().count())
        .sum();
    let total_tokens: usize = chunks.iter().map(|chunk| chunk.estimated_tokens).sum();
    let sentence_splits = chunks.iter().filter(|chunk| chunk.splits_sentence).count();
    let function_splits = chunks.iter().filter(|chunk| chunk.splits_function).count();
    let table_splits = chunks.iter().filter(|chunk| chunk.splits_table).count();
    let list_splits = chunks.iter().filter(|chunk| chunk.splits_list).count();
    let chunks_breaking_anything = chunks
        .iter()
        .filter(|chunk| chunk.breaks_anything())
        .count();
    let contextless = chunks.iter().filter(|chunk| chunk.is_contextless).count();
    let tiny = chunks.iter().filter(|chunk| chunk.tiny).count();
    let oversize = chunks.iter().filter(|chunk| chunk.oversize).count();
    let code_chunks = chunks
        .iter()
        .filter(|chunk| chunk.language == "rust")
        .count();
    let code_without_signature = chunks
        .iter()
        .filter(|chunk| chunk.language == "rust" && !chunk.code_has_signature)
        .count();
    let markdown_chunks = chunks
        .iter()
        .filter(|chunk| chunk.language == "text" && chunk.source.ends_with(".md"))
        .count();
    let with_heading_context = chunks
        .iter()
        .filter(|chunk| chunk.has_heading_context)
        .count();
    let median_chars = if sizes.is_empty() {
        0
    } else {
        sizes[sizes.len() / 2]
    };
    let min_chars = sizes.first().copied().unwrap_or(0);
    let max_chars = sizes.last().copied().unwrap_or(0);

    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for chunk in chunks {
        *kinds.entry(chunk.kind.clone()).or_default() += 1;
    }

    let buckets = [
        ("< 240", 0usize, Some(240usize)),
        ("240–600", 240, Some(600)),
        ("600–1200", 600, Some(1200)),
        ("1200–1800", 1200, Some(1800)),
        ("1800+", 1800, None),
    ];
    let mut size_buckets = Vec::new();
    for (label, min, max) in buckets {
        let bucket_count = sizes
            .iter()
            .filter(|size| **size >= min && max.map(|max| **size < max).unwrap_or(true))
            .count();
        size_buckets.push(SizeBucket {
            label: label.to_string(),
            min,
            max,
            count: bucket_count,
            percent: percent(bucket_count, chunks.len()),
        });
    }

    let _ = config;
    StrategyStats {
        strategy: strategy.to_string(),
        chunk_count: chunks.len(),
        total_chars,
        total_embedded_chars,
        total_tokens,
        avg_chars: round2(total_chars as f32 / count as f32),
        median_chars,
        min_chars,
        max_chars,
        avg_tokens: round2(total_tokens as f32 / count as f32),
        sentence_splits,
        function_splits,
        table_splits,
        list_splits,
        chunks_breaking_anything,
        contextless,
        tiny,
        oversize,
        code_chunks,
        code_without_signature,
        markdown_chunks,
        with_heading_context,
        sentence_break_pct: percent(sentence_splits, chunks.len()),
        function_break_pct: percent(function_splits, code_chunks),
        table_break_pct: percent(table_splits, markdown_chunks),
        list_break_pct: percent(list_splits, markdown_chunks),
        chunks_breaking_anything_pct: percent(chunks_breaking_anything, chunks.len()),
        contextless_pct: percent(contextless, chunks.len()),
        tiny_pct: percent(tiny, chunks.len()),
        oversize_pct: percent(oversize, chunks.len()),
        kinds,
        size_buckets,
    }
}

fn percent(value: usize, total: usize) -> f32 {
    if total == 0 {
        0.0
    } else {
        round2(value as f32 * 100.0 / total as f32)
    }
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::{Corpus, DocFormat, Document};

    fn doc(text: &str, format: DocFormat) -> Document {
        Document {
            id: "test".to_string(),
            source: "documents/test".to_string(),
            title: "Test".to_string(),
            format,
            text: text.to_string(),
            chars: text.chars().count(),
            words: text.split_whitespace().count(),
            pages: 1.0,
            headings: if matches!(format, DocFormat::Markdown) {
                crate::corpus::parse_markdown_headings(text)
            } else {
                Vec::new()
            },
            warnings: Vec::new(),
        }
    }

    fn corpus(documents: Vec<Document>) -> Corpus {
        Corpus {
            source_dir: "documents".to_string(),
            loaded_at: "now".to_string(),
            fingerprint: "test".to_string(),
            documents,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn fixed_chunks_have_expected_size_and_overlap() {
        let text = "word ".repeat(600);
        let corpus = corpus(vec![doc(&text, DocFormat::Text)]);
        let chunks = build_fixed(&corpus, &ChunkingConfig::default());
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.chars <= 1200));
        assert!(chunks[0].end > chunks[1].start);
    }

    #[test]
    fn structural_markdown_keeps_heading_context() {
        let text = "# Alpha\n\nFirst paragraph. Second sentence.\n\n## Beta\n\nMore text here.\n";
        let corpus = corpus(vec![doc(text, DocFormat::Markdown)]);
        let chunks = build_structural(&corpus, &ChunkingConfig::default());
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|chunk| !chunk.context_prefix.is_empty()));
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk.context_prefix.contains("Beta"))
        );
        assert_eq!(
            chunks.iter().filter(|chunk| chunk.is_contextless).count(),
            0
        );
    }

    #[test]
    fn structural_code_keeps_signature() {
        let text = "//! Test\n\npub fn alpha() {\n    let x = 1;\n}\n\npub struct Beta {\n    value: i32,\n}\n";
        let corpus = corpus(vec![doc(text, DocFormat::Rust)]);
        let chunks = build_structural(&corpus, &ChunkingConfig::default());
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| chunk.code_has_signature));
        assert!(chunks.iter().all(|chunk| !chunk.splits_function));
    }

    #[test]
    fn boundary_flags_are_computed() {
        let filler = "word ".repeat(200);
        let rows: String = (1..=24)
            .map(|row| format!("| строка {row} | значение {row} | длинный текст |\n"))
            .collect();
        let text = format!(
            "# H\n\n{filler}\n\n- item one with a fairly long explanation\n- item two\n\n| a | b | c |\n|---|---|---|\n{rows}"
        );
        let corpus = corpus(vec![doc(&text, DocFormat::Markdown)]);
        let chunks = build_fixed(&corpus, &ChunkingConfig::default());
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk.splits_list || chunk.splits_table),
            "границы чанков должны попасть внутрь списка или таблицы"
        );
    }
}
