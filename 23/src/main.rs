use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lab23_rag::bench::{self, Day23Benchmark};
use lab23_rag::checks::run_all;
use lab23_rag::chunking::ChunkingConfig;
use lab23_rag::corpus::Corpus;
use lab23_rag::index::{APP_VERSION, IndexStore};
use lab23_rag::llm::LlmConfig;
use lab23_rag::retrieval::RetrievalConfig;
use lab23_rag::server::{AppConfig, AppState};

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
            eprintln!("Подсказка: запускайте из папки 23 или укажите --data /путь/к/документам");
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

    let llm = LlmConfig::from_env();
    print_summary(&store, &cli, &llm);

    match cli.command.as_str() {
        "serve" => {
            if llm.configured() {
                println!("  ▸ DeepSeek: ключ найден, модель {}", llm.model);
            } else {
                println!("  ▸ DeepSeek: ключ не задан — retrieval работает, rewrite → heuristic");
            }
            let started_at_text = chrono::Local::now().to_rfc3339();
            let state = Arc::new(AppState {
                store: std::sync::Mutex::new(store),
                config: AppConfig {
                    host: cli.host,
                    port: cli.port,
                    corpus_dir: cli.corpus_dir,
                    index_dir: cli.index_dir,
                    results_dir: cli.results_dir,
                },
                llm,
                started_at: Instant::now(),
                started_at_text,
            });
            if let Err(error) = lab23_rag::server::run(state) {
                eprintln!("Сервер остановлен: {error}");
                std::process::exit(1);
            }
        }
        "test" => {
            let run = run_all(&store, &cli.results_dir, llm.configured());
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
                println!("  [{mark:4}] {:<46} {}", result.title, result.detail);
            }
            if run.failed > 0 {
                std::process::exit(1);
            }
        }
        "report" => print_report(&cli.results_dir),
        "benchmark" => run_benchmark(&store, &llm, &cli),
        _ => println!("Индекс готов. Запустите `cargo run` для веб-интерфейса."),
    }
}

fn run_benchmark(store: &IndexStore, llm: &LlmConfig, cli: &Cli) {
    if !llm.configured() {
        eprintln!("Для бенчмарка нужен DEEPSEEK_API_KEY: выполняется query rewrite.");
        std::process::exit(1);
    }
    let config = RetrievalConfig {
        top_k_before: cli.top_k_before,
        top_k_after: cli.top_k_after,
        threshold: cli.threshold,
    }
    .normalized();
    println!(
        "\n  Бенчмарк: 10 вопросов × 4 варианта × 2 индекса (top {} → {}, threshold {:.2})…",
        config.top_k_before, config.top_k_after, config.threshold
    );
    let started = Instant::now();
    match Day23Benchmark::run(store, llm, config) {
        Ok(result) => {
            if let Err(error) = bench::save(&result, &cli.results_dir) {
                eprintln!("  результат не сохранён: {error}");
                std::process::exit(1);
            }
            print_bench(&result, &cli.results_dir);
            println!("  время: {} мс", started.elapsed().as_millis());
        }
        Err(error) => {
            eprintln!("  ошибка: {error}");
            std::process::exit(1);
        }
    }
}

fn print_bench(result: &Day23Benchmark, results_dir: &Path) {
    println!(
        "\n  {:<10} {:<18} {:>5} {:>8} {:>8} {:>8}",
        "индекс", "вариант", "hits", "мусор", "контекст", "мс"
    );
    for metrics in &result.variants {
        println!(
            "  {:<10} {:<18} {:>5} {:>8.2} {:>8.2} {:>8}",
            metrics.strategy,
            metrics.variant,
            format!("{}/10", metrics.retrieval_hits),
            metrics.avg_garbage,
            metrics.avg_context,
            metrics.avg_latency_ms
        );
    }
    if let Some(best) = result.best_variant() {
        println!(
            "\n  Лучший вариант: {} на {} — {}/10, мусор {:.2}",
            best.variant, best.strategy, best.retrieval_hits, best.avg_garbage
        );
    }
    println!("  Файл: {}", bench::result_path(results_dir).display());
}

fn print_summary(store: &IndexStore, cli: &Cli, llm: &LlmConfig) {
    println!();
    println!("  День 23 — реранкинг и гибридный поиск  ·  v{APP_VERSION}");
    println!("  ─────────────────────────────────────────────────────");
    println!(
        "  Корпус: {} документов, {:.1} страниц",
        store.report.corpus.documents, store.report.corpus.pages
    );
    println!(
        "  Индекс: {} (fixed {} / structural {} чанков)",
        if store.restored {
            "загружен с диска"
        } else {
            "собран"
        },
        store.fixed.chunks.len(),
        store.structural.chunks.len()
    );
    println!(
        "  Варианты: vector / filter / hybrid / rewrite · вопросов {}",
        bench::questions().len()
    );
    println!(
        "  DeepSeek: {} ({})",
        if llm.configured() {
            "ключ найден"
        } else {
            "без ключа"
        },
        llm.model
    );
    if cli.command == "serve" {
        println!(
            "  Откройте http://{}:{}  ·  результаты: {}",
            if cli.host == "0.0.0.0" {
                "127.0.0.1"
            } else {
                &cli.host
            },
            cli.port,
            cli.results_dir.display()
        );
    }
    println!("  ─────────────────────────────────────────────────────");
}

fn print_report(results_dir: &Path) {
    match bench::load(results_dir) {
        Ok(result) => {
            println!("\n  Сохранённый бенчмарк: {}\n", result.created_at);
            print_bench(&result, results_dir);
        }
        Err(error) => println!("\n  Нет сохранённого бенчмарка: {error}\n"),
    }
}

struct Cli {
    command: String,
    host: String,
    port: u16,
    corpus_dir: PathBuf,
    index_dir: PathBuf,
    results_dir: PathBuf,
    top_k_before: usize,
    top_k_after: usize,
    threshold: f32,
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
        let mut results_dir = None;
        let mut top_k_before = bench::DEFAULT_TOP_K_BEFORE;
        let mut top_k_after = bench::DEFAULT_TOP_K_AFTER;
        let mut threshold = bench::DEFAULT_THRESHOLD;
        let mut force = false;
        let mut help = false;

        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut index = 0usize;
        while index < args.len() {
            let arg = &args[index];
            match arg.as_str() {
                "serve" | "reindex" | "test" | "report" | "benchmark" => {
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
                "--results" => {
                    results_dir = Some(PathBuf::from(
                        args.get(index + 1)
                            .ok_or_else(|| "--results требует путь".to_string())?,
                    ));
                    index += 2;
                }
                "--top-k-before" => {
                    top_k_before = args
                        .get(index + 1)
                        .ok_or_else(|| "--top-k-before требует число".to_string())?
                        .parse()
                        .map_err(|_| "--top-k-before должен быть числом".to_string())?;
                    index += 2;
                }
                "--top-k-after" | "--top-k" => {
                    top_k_after = args
                        .get(index + 1)
                        .ok_or_else(|| "--top-k-after требует число".to_string())?
                        .parse()
                        .map_err(|_| "--top-k-after должен быть числом".to_string())?;
                    index += 2;
                }
                "--threshold" => {
                    threshold = args
                        .get(index + 1)
                        .ok_or_else(|| "--threshold требует число".to_string())?
                        .parse()
                        .map_err(|_| "--threshold должен быть числом 0..1".to_string())?;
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
                other => return Err(format!("неизвестный аргумент: {other}")),
            }
        }

        let corpus_dir = corpus_dir.unwrap_or_else(|| choose_dir("documents", &manifest));
        let index_dir = index_dir.unwrap_or_else(|| choose_dir("index", &manifest));
        let results_dir = results_dir.unwrap_or_else(|| choose_dir("results", &manifest));
        Ok(Self {
            command,
            host,
            port,
            corpus_dir,
            index_dir,
            results_dir,
            top_k_before,
            top_k_after,
            threshold,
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
        "День 23 — реранкинг, фильтрация, BM25 и query rewrite (v{APP_VERSION})\n\n\
         Использование:\n  \
         cargo run                       запустить веб-интерфейс\n  \
         cargo run -- benchmark          сравнить 4 варианта на 2 индексах\n  \
         cargo run -- benchmark --top-k-before 20 --top-k-after 5 --threshold 0.42\n  \
         cargo run -- reindex            пересобрать индексы\n  \
         cargo run -- test               проверки в терминале\n  \
         cargo run -- report             сохранённый бенчмарк\n\n\
         Опции:\n  \
         --host <host>                   адрес сервера (127.0.0.1)\n  \
         --port, -p <port>               порт (8080)\n  \
         --data <dir>                    каталог документов (documents)\n  \
         --index <dir>                   каталог индексов (index)\n  \
         --results <dir>                 каталог результатов (results)\n  \
         --top-k-before <n>              кандидатов до фильтрации (20)\n  \
         --top-k-after <n>               чанков в контексте (5)\n  \
         --threshold <0..1>              порог отсечения (0.42)\n  \
         --force                         пересобрать индекс\n\n\
         Переменные окружения:\n  \
         DEEPSEEK_API_KEY                ключ DeepSeek\n  \
         DEEPSEEK_MODEL                  модель (deepseek-chat)"
    )
}
