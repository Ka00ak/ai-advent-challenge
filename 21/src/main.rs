use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lab21_index::checks::run_all;
use lab21_index::chunking::ChunkingConfig;
use lab21_index::corpus::Corpus;
use lab21_index::index::{APP_VERSION, IndexStore};
use lab21_index::llm::LlmConfig;
use lab21_index::server::{AppConfig, AppState};

fn main() {
    let cli = match Cli::parse() {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("{message}\n\n{}", help());
            std::process::exit(2);
        }
    };
    if cli.help {
        println!("{}", help());
        return;
    }

    let corpus_started = Instant::now();
    let corpus = match Corpus::load(&cli.corpus_dir) {
        Ok(corpus) => corpus,
        Err(error) => {
            eprintln!(
                "Не удалось загрузить корпус {}: {error}",
                cli.corpus_dir.display()
            );
            eprintln!("Подсказка: запускайте из папки 21 или укажите --data /путь/к/документам");
            std::process::exit(1);
        }
    };
    let corpus_load_ms = corpus_started.elapsed().as_millis();
    let store = match IndexStore::load_or_build(
        corpus,
        ChunkingConfig::default(),
        &cli.index_dir,
        cli.force || cli.command == "reindex",
        corpus_load_ms,
    ) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("Не удалось построить индекс: {error}");
            std::process::exit(1);
        }
    };

    print_summary(&store, &cli);

    match cli.command.as_str() {
        "serve" => {
            let llm = LlmConfig::from_env();
            if llm.configured() {
                println!(
                    "  ▸ DeepSeek: ключ найден, модель {}{}",
                    llm.model,
                    if llm.model == "deepseek-chat" {
                        ""
                    } else {
                        " (переопределено DEEPSEEK_MODEL)"
                    }
                );
            } else {
                println!(
                    "  ▸ DeepSeek: ключ не задан — RAG-ответ вернёт подсказку, поиск работает"
                );
            }
            let started_at_text = chrono::Local::now().to_rfc3339();
            let state = Arc::new(AppState {
                store: std::sync::Mutex::new(store),
                config: AppConfig {
                    host: cli.host,
                    port: cli.port,
                    corpus_dir: cli.corpus_dir,
                    index_dir: cli.index_dir,
                },
                llm,
                started_at: Instant::now(),
                started_at_text,
            });
            if let Err(error) = lab21_index::server::run(state) {
                eprintln!("Сервер остановлен: {error}");
                std::process::exit(1);
            }
        }
        "test" => {
            let run = run_all(&store);
            println!(
                "\n  Проверки: {} passed, {} failed, {} warn ({} ms)\n",
                run.passed, run.failed, run.warned, run.duration_ms
            );
            for result in &run.results {
                let mark = match result.status.as_str() {
                    "pass" => "PASS",
                    "warn" => "WARN",
                    _ => "FAIL",
                };
                println!("  [{mark:4}] {:<34} {}", result.title, result.detail);
            }
            if run.failed > 0 {
                std::process::exit(1);
            }
        }
        "report" => {
            print_report(&store);
        }
        _ => {
            println!("Индекс готов. Запустите `cargo run` для веб-интерфейса.");
        }
    }
}

fn print_summary(store: &IndexStore, cli: &Cli) {
    println!();
    println!("  День 21 — индексация документов  ·  v{APP_VERSION}");
    println!("  ─────────────────────────────────────────────────────");
    println!(
        "  Корпус: {} документов, {:.1} страниц, {} символов",
        store.report.corpus.documents, store.report.corpus.pages, store.report.corpus.chars
    );
    println!(
        "  Индекс: {} (сборка {} мс, {})",
        if store.restored {
            "загружен с диска"
        } else {
            "собран"
        },
        store.report.timings.total_ms,
        store.index_dir.display()
    );
    println!(
        "  fixed:      {:>4} чанков, {:>7} КБ",
        store.fixed.chunks.len(),
        store
            .index_files
            .iter()
            .find(|file| file.strategy == "fixed")
            .map(|file| file.bytes / 1024)
            .unwrap_or(0)
    );
    println!(
        "  structural: {:>4} чанков, {:>7} КБ",
        store.structural.chunks.len(),
        store
            .index_files
            .iter()
            .find(|file| file.strategy == "structural")
            .map(|file| file.bytes / 1024)
            .unwrap_or(0)
    );
    println!(
        "  Сравнение: разрывы предложений {} → {}, без контекста {} → {}",
        store.fixed.stats.sentence_splits,
        store.structural.stats.sentence_splits,
        store.fixed.stats.contextless,
        store.structural.stats.contextless
    );
    println!(
        "  Победитель по метрикам: {} ({} : {})",
        store.report.summary.winner_label,
        store.report.summary.structural_wins,
        store.report.summary.fixed_wins
    );
    println!("  ─────────────────────────────────────────────────────");
    if cli.command == "serve" {
        println!(
            "  Откройте http://{}:{}  ·  тесты: /api/tests",
            if cli.host == "0.0.0.0" {
                "127.0.0.1"
            } else {
                &cli.host
            },
            cli.port
        );
    }
}

fn print_report(store: &IndexStore) {
    let report = &store.report;
    println!("\n  Сравнение стратегий\n");
    println!(
        "  {:<28} {:>14} {:>14} {:>12}",
        "Метрика", "fixed", "structural", "лучше"
    );
    println!("  {}", "─".repeat(72));
    for row in &report.comparison {
        println!(
            "  {:<28} {:>14} {:>14} {:>12}",
            row.label,
            format_value(row.fixed, &row.unit),
            format_value(row.structural, &row.unit),
            match row.better.as_str() {
                "fixed" => "fixed",
                "structural" => "structural",
                _ => "—",
            }
        );
    }
    println!("\n  Выводы:");
    for finding in &report.summary.findings {
        println!("   • {finding}");
    }
    println!("\n  Отчёт: {}/report.json", store.index_dir.display());
}

fn format_value(value: f64, unit: &str) -> String {
    if unit == "байт" {
        format!("{:.0} КБ", value / 1024.0)
    } else if value.fract() == 0.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.2} {unit}")
    }
}

struct Cli {
    command: String,
    host: String,
    port: u16,
    corpus_dir: PathBuf,
    index_dir: PathBuf,
    force: bool,
    help: bool,
}

impl Cli {
    fn parse() -> Result<Self, String> {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut command = "serve".to_string();
        let mut host = "127.0.0.1".to_string();
        let mut port = 8080u16;
        let mut corpus_dir = None;
        let mut index_dir = None;
        let mut force = false;
        let mut help = false;

        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut index = 0usize;
        while index < args.len() {
            let arg = &args[index];
            match arg.as_str() {
                "serve" | "reindex" | "test" | "report" => {
                    command = arg.clone();
                    index += 1;
                }
                "--host" => {
                    host = args
                        .get(index + 1)
                        .cloned()
                        .ok_or_else(|| "--host требует значение".to_string())?;
                    index += 2;
                }
                "--port" | "-p" => {
                    port = args
                        .get(index + 1)
                        .ok_or_else(|| "--port требует значение".to_string())?
                        .parse()
                        .map_err(|_| "--port должен быть числом 1..65535".to_string())?;
                    index += 2;
                }
                "--data" | "--corpus" => {
                    corpus_dir = Some(PathBuf::from(
                        args.get(index + 1)
                            .ok_or_else(|| "--data требует путь".to_string())?,
                    ));
                    index += 2;
                }
                "--index" => {
                    index_dir = Some(PathBuf::from(
                        args.get(index + 1)
                            .ok_or_else(|| "--index требует путь".to_string())?,
                    ));
                    index += 2;
                }
                "--force" => {
                    force = true;
                    index += 1;
                }
                "--help" | "-h" => {
                    help = true;
                    index += 1;
                }
                other => {
                    return Err(format!("неизвестный аргумент: {other}"));
                }
            }
        }

        let corpus_dir = corpus_dir.unwrap_or_else(|| choose_dir("documents", &manifest));
        let index_dir = index_dir.unwrap_or_else(|| choose_dir("index", &manifest));
        Ok(Self {
            command,
            host,
            port,
            corpus_dir,
            index_dir,
            force,
            help,
        })
    }
}

fn choose_dir(name: &str, manifest: &Path) -> PathBuf {
    let relative = PathBuf::from(name);
    if relative.exists() {
        relative
    } else {
        manifest.join(name)
    }
}

fn help() -> String {
    format!(
        "День 21 — индексация документов (v{APP_VERSION})\n\n\
         Использование:\n  \
         cargo run                    запустить веб-интерфейс (serve)\n  \
         cargo run -- reindex         пересобрать оба индекса\n  \
         cargo run -- test            прогнать проверки в терминале\n  \
         cargo run -- report          показать сравнение стратегий\n\n\
         Опции:\n  \
         --host <host>                адрес сервера (по умолчанию 127.0.0.1)\n  \
         --port, -p <port>            порт (по умолчанию 8080)\n  \
         --data <dir>                 каталог документов (по умолчанию documents)\n  \
         --index <dir>                каталог индексов (по умолчанию index)\n  \
         --force                      пересобрать, даже если индекс уже есть\n\n\
         Переменные окружения:\n  \
         DEEPSEEK_API_KEY             ключ DeepSeek для RAG-ответов\n  \
         DEEPSEEK_MODEL               модель (по умолчанию deepseek-chat)\n  \
         DEEPSEEK_BASE_URL            endpoint (по умолчанию https://api.deepseek.com)"
    )
}
