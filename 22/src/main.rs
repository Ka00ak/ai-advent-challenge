use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lab22_rag::bench::{self, BenchResult};
use lab22_rag::checks::run_all;
use lab22_rag::chunking::ChunkingConfig;
use lab22_rag::corpus::Corpus;
use lab22_rag::index::{APP_VERSION, IndexStore};
use lab22_rag::llm::LlmConfig;
use lab22_rag::server::{AppConfig, AppState};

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
            eprintln!("Подсказка: запускайте из папки 22 или укажите --data /путь/к/документам");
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
                println!("  ▸ DeepSeek: ключ не задан — поиск работает, live-ответы недоступны");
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
            if let Err(error) = lab22_rag::server::run(state) {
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
                println!("  [{mark:4}] {:<42} {}", result.title, result.detail);
            }
            if run.failed > 0 {
                std::process::exit(1);
            }
        }
        "report" => print_report(&cli.results_dir),
        "benchmark" => run_benchmark(&store, &llm, &cli),
        _ => {
            println!("Индекс готов. Запустите `cargo run` для веб-интерфейса.");
        }
    }
}

fn run_benchmark(store: &IndexStore, llm: &LlmConfig, cli: &Cli) {
    if !llm.configured() {
        eprintln!("Для бенчмарка нужен DEEPSEEK_API_KEY: сравниваются ответы модели.");
        std::process::exit(1);
    }
    let strategies: Vec<&str> = if cli.strategy == "both" {
        vec!["structural", "fixed"]
    } else {
        vec![cli.strategy.as_str()]
    };
    for strategy in strategies {
        println!("\n  Прогон {strategy}: 10 вопросов × 2 режима…");
        let started = Instant::now();
        match BenchResult::run(store, strategy, cli.top_k, llm) {
            Ok(result) => {
                if let Err(error) = bench::save_result(&result, &cli.results_dir) {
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
}

fn print_bench(result: &BenchResult, results_dir: &Path) {
    let s = &result.summary;
    println!(
        "  RAG: {}/{} верно · no-RAG: {}/{} · поиск: {}/{} · промахи генерации: {}",
        s.rag_correct,
        s.questions,
        s.no_rag_correct,
        s.questions,
        s.retrieval_hits,
        s.questions,
        s.generation_misses
    );
    println!(
        "  промахи поиска: {} · avg rank: {:.2} · avg latency RAG/no: {} / {} мс",
        s.retrieval_misses, s.avg_retrieval_rank, s.avg_rag_latency_ms, s.avg_no_rag_latency_ms
    );
    println!(
        "  файл: {}",
        bench::result_path(results_dir, &result.strategy).display()
    );
}

fn print_summary(store: &IndexStore, cli: &Cli, llm: &LlmConfig) {
    println!();
    println!("  День 22 — первый RAG-запрос  ·  v{APP_VERSION}");
    println!("  ─────────────────────────────────────────────────────");
    println!(
        "  Корпус: {} документов, {:.1} страниц, {} символов",
        store.report.corpus.documents, store.report.corpus.pages, store.report.corpus.chars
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
        "  Контрольный набор: {} вопросов, top-k {}",
        bench::questions().len(),
        bench::DEFAULT_TOP_K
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
    let saved = bench::load_saved(results_dir);
    println!("\n  Сохранённые прогоны\n");
    for (name, result) in [("fixed", saved.fixed), ("structural", saved.structural)] {
        match result {
            Some(result) => {
                let s = &result.summary;
                println!(
                    "  {name:>10}: RAG {}/{} · no-RAG {}/{} · retrieval {}/{} · мусор генерации {} · {}",
                    s.rag_correct,
                    s.questions,
                    s.no_rag_correct,
                    s.questions,
                    s.retrieval_hits,
                    s.questions,
                    s.generation_misses,
                    result.created_at
                );
            }
            None => println!("  {name:>10}: нет прогона"),
        }
    }
    println!("\n  Запустить заново: cargo run -- benchmark\n");
}

struct Cli {
    command: String,
    host: String,
    port: u16,
    corpus_dir: PathBuf,
    index_dir: PathBuf,
    results_dir: PathBuf,
    strategy: String,
    top_k: usize,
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
        let mut strategy = "both".to_string();
        let mut top_k = bench::DEFAULT_TOP_K;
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
                "--strategy" => {
                    strategy = args
                        .get(index + 1)
                        .cloned()
                        .ok_or_else(|| "--strategy требует fixed|structural|both".to_string())?;
                    if !matches!(strategy.as_str(), "fixed" | "structural" | "both") {
                        return Err("--strategy: fixed|structural|both".to_string());
                    }
                    index += 2;
                }
                "--top-k" => {
                    top_k = args
                        .get(index + 1)
                        .ok_or_else(|| "--top-k требует число".to_string())?
                        .parse()
                        .map_err(|_| "--top-k должен быть числом".to_string())?;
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
            strategy,
            top_k: top_k.clamp(1, 20),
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
        "День 22 — первый RAG-запрос (v{APP_VERSION})\n\n\
         Использование:\n  \
         cargo run                       запустить веб-интерфейс (serve)\n  \
         cargo run -- benchmark          прогнать 10 вопросов в RAG/no-RAG и сохранить результаты\n  \
         cargo run -- benchmark --strategy structural --top-k 5\n  \
         cargo run -- reindex            пересобрать оба индекса\n  \
         cargo run -- test               прогнать проверки в терминале\n  \
         cargo run -- report             показать сохранённые прогоны\n\n\
         Опции:\n  \
         --host <host>                   адрес сервера (по умолчанию 127.0.0.1)\n  \
         --port, -p <port>               порт (по умолчанию 8080)\n  \
         --data <dir>                    каталог документов (по умолчанию documents)\n  \
         --index <dir>                   каталог индексов (по умолчанию index)\n  \
         --results <dir>                 каталог результатов (по умолчанию results)\n  \
         --strategy fixed|structural|both\n  \
         --top-k <n>                     сколько чанков передавать в RAG (по умолчанию 5)\n  \
         --force                         пересобрать индекс\n\n\
         Переменные окружения:\n  \
         DEEPSEEK_API_KEY                ключ DeepSeek\n  \
         DEEPSEEK_MODEL                  модель (по умолчанию deepseek-chat)\n  \
         DEEPSEEK_BASE_URL               endpoint (по умолчанию https://api.deepseek.com)"
    )
}
