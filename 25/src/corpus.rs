//! Загрузка корпуса: Markdown, Rust-код, plain text и PDF → plain text.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocFormat {
    Markdown,
    Rust,
    Text,
    Pdf,
}

impl DocFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            DocFormat::Markdown => "markdown",
            DocFormat::Rust => "rust",
            DocFormat::Text => "text",
            DocFormat::Pdf => "pdf",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DocFormat::Markdown => "Markdown",
            DocFormat::Rust => "Rust",
            DocFormat::Text => "TXT",
            DocFormat::Pdf => "PDF",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "md" | "markdown" => Some(DocFormat::Markdown),
            "rs" => Some(DocFormat::Rust),
            "txt" => Some(DocFormat::Text),
            "pdf" => Some(DocFormat::Pdf),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Heading {
    /// Байтовое смещение начала строки заголовка.
    pub pos: usize,
    pub level: usize,
    pub title: String,
    pub path: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub source: String,
    pub title: String,
    pub format: DocFormat,
    pub text: String,
    pub chars: usize,
    pub words: usize,
    pub pages: f32,
    pub headings: Vec<Heading>,
    pub warnings: Vec<String>,
}

impl Document {
    pub fn is_code(&self) -> bool {
        matches!(self.format, DocFormat::Rust)
    }

    /// Ближайший заголовок перед позицией. Для кода заголовки не парсятся,
    /// поэтому возвращается пустой путь.
    pub fn heading_at(&self, pos: usize) -> (String, Vec<String>) {
        let mut current: Option<&Heading> = None;
        for heading in &self.headings {
            if heading.pos <= pos {
                current = Some(heading);
            } else {
                break;
            }
        }
        match current {
            Some(heading) => (heading.title.clone(), heading.path.clone()),
            None => (String::new(), Vec::new()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Corpus {
    pub source_dir: String,
    pub loaded_at: String,
    pub fingerprint: String,
    pub documents: Vec<Document>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorpusStats {
    pub documents: usize,
    pub pages: f32,
    pub chars: usize,
    pub words: usize,
    pub headings: usize,
    pub formats: BTreeMap<String, usize>,
    pub per_document: Vec<DocumentStats>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentStats {
    pub id: String,
    pub source: String,
    pub title: String,
    pub format: String,
    pub format_label: String,
    pub pages: f32,
    pub chars: usize,
    pub words: usize,
    pub headings: usize,
    pub is_code: bool,
}

impl Corpus {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        collect_files(dir, &mut files)?;
        files.sort();
        if files.is_empty() {
            return Err(format!("в каталоге {} нет документов", dir.display()));
        }

        let mut documents = Vec::new();
        let mut warnings = Vec::new();
        for path in files {
            match load_document(dir, &path) {
                Ok(document) => documents.push(document),
                Err(error) => warnings.push(format!("{}: {error}", path.display())),
            }
        }
        if documents.is_empty() {
            return Err("не удалось загрузить ни один документ".to_string());
        }

        let fingerprint = fingerprint(dir, &documents);
        Ok(Self {
            source_dir: dir.display().to_string(),
            loaded_at: chrono::Local::now().to_rfc3339(),
            fingerprint,
            documents,
            warnings,
        })
    }

    pub fn stats(&self) -> CorpusStats {
        let mut formats: BTreeMap<String, usize> = BTreeMap::new();
        let mut per_document = Vec::new();
        let mut chars = 0usize;
        let mut words = 0usize;
        let mut pages = 0f32;
        let mut headings = 0usize;
        for document in &self.documents {
            chars += document.chars;
            words += document.words;
            pages += document.pages;
            headings += document.headings.len();
            *formats
                .entry(document.format.as_str().to_string())
                .or_default() += 1;
            per_document.push(DocumentStats {
                id: document.id.clone(),
                source: document.source.clone(),
                title: document.title.clone(),
                format: document.format.as_str().to_string(),
                format_label: document.format.label().to_string(),
                pages: round2(document.pages),
                chars: document.chars,
                words: document.words,
                headings: document.headings.len(),
                is_code: document.is_code(),
            });
        }
        CorpusStats {
            documents: self.documents.len(),
            pages: round2(pages),
            chars,
            words,
            headings,
            formats,
            per_document,
        }
    }

    pub fn find_by_id(&self, id: &str) -> Option<&Document> {
        self.documents.iter().find(|document| document.id == id)
    }

    pub fn total_chars(&self) -> usize {
        self.documents.iter().map(|document| document.chars).sum()
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out)?;
        } else if DocFormat::from_path(&path).is_some() {
            out.push(path);
        }
    }
    Ok(())
}

fn load_document(base: &Path, path: &Path) -> Result<Document, String> {
    let format =
        DocFormat::from_path(path).ok_or_else(|| "неподдерживаемый формат файла".to_string())?;
    let raw = fs::read(path).map_err(|error| error.to_string())?;
    let mut warnings = Vec::new();
    let (mut text, pdf_pages) = match format {
        DocFormat::Pdf => {
            let extracted = extract_pdf(path)?;
            let pages = extracted.matches('\u{000c}').count().max(1) as f32;
            (extracted, Some(pages))
        }
        _ => (
            String::from_utf8(raw).map_err(|error| format!("файл не является UTF-8: {error}"))?,
            None,
        ),
    };
    text = normalize_text(&text);
    if text.trim().is_empty() {
        return Err("после извлечения текст пуст".to_string());
    }

    let id = unique_id(base, path);
    let headings = if matches!(format, DocFormat::Markdown) {
        parse_markdown_headings(&text)
    } else {
        Vec::new()
    };
    let title = document_title(&text, path, format);
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    let pages = pdf_pages.unwrap_or_else(|| (chars as f32 / 1800.0).max(0.1));

    if matches!(format, DocFormat::Pdf) {
        warnings.push("PDF извлечён через pdftotext; проверить переносы и колонки".to_string());
    }

    Ok(Document {
        id,
        source: relative_source(base, path),
        title,
        format,
        text,
        chars,
        words,
        pages: round2(pages),
        headings,
        warnings,
    })
}

fn extract_pdf(path: &Path) -> Result<String, String> {
    let candidates: [&[&str]; 2] = [&["-layout", "-enc", "UTF-8"], &["-enc", "UTF-8"]];
    let mut last_error = String::new();
    for flags in candidates {
        let output = Command::new("pdftotext")
            .args(flags)
            .arg(path)
            .arg("-")
            .output();
        match output {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout).to_string();
                if !text.trim().is_empty() {
                    return Ok(text);
                }
                last_error = "pdftotext вернул пустой текст".to_string();
            }
            Ok(output) => {
                last_error = String::from_utf8_lossy(&output.stderr).to_string();
            }
            Err(error) => {
                last_error =
                    format!("не удалось запустить pdftotext ({error}); установите poppler-utils");
            }
        }
    }
    Err(last_error)
}

fn normalize_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // Сохраняем \u{000c} как маркер страницы PDF, но убираем слишком длинные
    // последовательности пустых строк, чтобы чанкер не тратил на них лимит.
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(ch);
            }
        } else {
            if ch == '\u{000c}' {
                out.push('\n');
                out.push('\n');
                newlines = 2;
            } else {
                newlines = 0;
                out.push(ch);
            }
        }
    }
    out
}

fn document_title(text: &str, path: &Path, format: DocFormat) -> String {
    let fallback = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("document")
        .to_string();
    match format {
        DocFormat::Markdown => text
            .lines()
            .find_map(|line| {
                let trimmed = line.trim_start();
                trimmed
                    .strip_prefix("# ")
                    .map(|title| title.trim().to_string())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or(fallback),
        DocFormat::Rust => text
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("//!")
                    .map(|title| title.trim().to_string())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or(fallback),
        DocFormat::Pdf | DocFormat::Text => text
            .lines()
            .map(|line| line.trim())
            .find(|line| !line.is_empty() && line.chars().count() >= 3)
            .map(|line| line.chars().take(120).collect::<String>())
            .unwrap_or(fallback),
    }
}

pub fn parse_markdown_headings(text: &str) -> Vec<Heading> {
    let mut headings: Vec<Heading> = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut in_fence = false;
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence {
            let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
            if (1..=6).contains(&hashes) {
                let rest = trimmed[hashes..].trim_start();
                if rest.starts_with('#') {
                    // ###foo — не заголовок CommonMark, но такие строки редки.
                }
                let title = rest.trim_end_matches('#').trim().to_string();
                if !title.is_empty() {
                    while stack
                        .last()
                        .map(|(level, _)| *level >= hashes)
                        .unwrap_or(false)
                    {
                        stack.pop();
                    }
                    stack.push((hashes, title.clone()));
                    headings.push(Heading {
                        pos: offset,
                        level: hashes,
                        title,
                        path: stack.iter().map(|(_, value)| value.clone()).collect(),
                    });
                }
            }
        }
        offset += line.len();
    }
    headings
}

fn unique_id(base: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(base).unwrap_or(path);
    let mut id = String::new();
    for component in relative.components() {
        let value = component.as_os_str().to_string_lossy();
        let stem = value
            .rsplit_once('.')
            .map(|(left, _)| left)
            .unwrap_or(&value);
        if !id.is_empty() {
            id.push('-');
        }
        id.push_str(&slugify(stem));
    }
    if id.is_empty() {
        "document".to_string()
    } else {
        id
    }
}

fn slugify(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_alphabetic() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn relative_source(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .map(|relative| format!("{}/{}", base.display(), relative.display()))
        .unwrap_or_else(|_| path.display().to_string())
}

fn fingerprint(dir: &Path, documents: &[Document]) -> String {
    let mut hash = 1469598103934665603u64;
    let mut feed = |value: &str| {
        for byte in value.as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(1099511628211);
        }
    };
    feed(&dir.display().to_string());
    for document in documents {
        feed(&document.source);
        feed(&document.chars.to_string());
        feed(&document.title);
    }
    format!("{hash:016x}")
}

pub fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_headings_outside_code_fences() {
        let text = "# One\n\n## Two\n\n```\n# not a heading\n```\n\n### Three\n";
        let headings = parse_markdown_headings(text);
        assert_eq!(headings.len(), 3);
        assert_eq!(headings[1].path, vec!["One", "Two"]);
        assert_eq!(headings[2].level, 3);
    }

    #[test]
    fn formats_are_detected() {
        assert_eq!(
            DocFormat::from_path(Path::new("a/b.md")),
            Some(DocFormat::Markdown)
        );
        assert_eq!(
            DocFormat::from_path(Path::new("main.rs")),
            Some(DocFormat::Rust)
        );
        assert_eq!(DocFormat::from_path(Path::new("x.bin")), None);
    }
}
