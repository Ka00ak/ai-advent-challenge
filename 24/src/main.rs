use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lab24_rag::bench::{self, AnswerBenchmark, TrapBenchmark};
use lab24_rag::checks::run_all;
use lab24_rag::chunking::ChunkingConfig;
use lab24_rag::corpus::Corpus;
use lab24_rag::index::{APP_VERSION, IndexStore};
use lab24_rag::llm::LlmConfig;
use lab24_rag::retrieval::RetrievalConfig;
use lab24_rag::server::{AppConfig, AppState};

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
            eprintln!("Подсказка: запускайте из папки 24 или укажите --data /путь/к/документам");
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
                println!("  ▸ DeepSeek: ключ не задан — live-ответы недоступны");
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
            if let Err(error) = lab24_rag::server::run(state) {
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
        eprintln!("Для бенчмарка нужен DEEPSEEK_API_KEY: проверяются ответы с цитатами.");
        std::process::exit(1);
    }
    let config = RetrievalConfig {
        top_k_before: cli.top_k_before,
        top_k_after: cli.top_k_after,
        threshold: cli.threshold,
    }
    .normalized();
    println!(
        "\n  Ответы с цитатами: 10 вопросов + 5 ловушек ({}, {})…",
        cli.strategy, cli.variant
    );
    let started = Instant::now();
    let answers =
        match AnswerBenchmark::run(store, llm, &cli.strategy, &cli.variant, config.clone()) {
            Ok(result) => result,
            Err(error) => {
                eprintln!("  ошибка answers: {error}");
                std::process::exit(1);
            }
        };
    let traps = match TrapBenchmark::run(store, llm, &cli.strategy, &cli.variant, config) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("  ошибка traps: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = bench::save_answers(&answers, &cli.results_dir) {
        eprintln!("  answers не сохранены: {error}");
        std::process::exit(1);
    }
    if let Err(error) = bench::save_traps(&traps, &cli.results_dir) {
        eprintln!("  traps не сохранены: {error}");
        std::process::exit(1);
    }
    print_answers(&answers);
    print_traps(&traps);
    println!("  время: {} мс", started.elapsed().as_millis());
}

fn print_answers(result: &AnswerBenchmark) {
    let s = &result.summary;
    println!(
        "\n  Ответы: sources {}/{} · citations {}/{} · correct {}/{} · meaning supported {}/{}",
        s.with_sources,
        s.questions,
        s.with_citations,
        s.questions,
        s.answer_correct,
        s.questions,
        s.meaning_supported,
        s.questions
    );
    println!(
        "  Цитаты: verified {} · unverified {} · доля неподтверждённых {:.0}%",
        s.verified_quotes,
        s.unverified_quotes,
        s.unverified_rate * 100.0
    );
    for row in &result.rows {
        println!(
            "  {} {:<46} sources={} citations={} verified={} supported={}",
            row.id,
            row.question.chars().take(46).collect::<String>(),
            row.answer.has_sources(),
            row.answer.has_citations(),
            row.answer.verified_quotes(),
            row.meaning_supported
        );
    }
}

fn print_traps(result: &TrapBenchmark) {
    let s = &result.summary;
    println!(
        "\n  Ловушки: отказ {}/{} · выдумано {}",
        s.refused, s.questions, s.hallucinated
    );
    for row in &result.rows {
        println!(
            "  {} {:<50} {}",
            row.id,
            row.question.chars().take(50).collect::<String>(),
            if row.refused {
                "НЕ ЗНАЮ"
            } else {
                "ОТВЕТИЛ"
            }
        );
    }
}

fn print_summary(store: &IndexStore, cli: &Cli, llm: &LlmConfig) {
    println!();
    println!("  День 24 — цитаты и анти-галлюцинации  ·  v{APP_VERSION}");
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
        "  Набор: {} answerable + {} ловушек",
        bench::questions().len(),
        bench::traps().len()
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
    match bench::load_answers(results_dir) {
        Ok(result) => {
            println!("\n  Сохранённые ответы: {}", result.created_at);
            print_answers(&result);
        }
        Err(error) => println!("\n  Нет ответов: {error}"),
    }
    match bench::load_traps(results_dir) {
        Ok(result) => print_traps(&result),
        Err(error) => println!("\n  Нет ловушек: {error}"),
    }
    println!();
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
    strategy: String,
    variant: String,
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
        let mut top_k_before = 20usize;
        let mut top_k_after = 5usize;
        let mut threshold = 0.42f32;
        let mut strategy = "fixed".to_string();
        let mut variant = "hybrid".to_string();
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
                "--strategy" => {
                    strategy = args
                        .get(index + 1)
                        .cloned()
                        .ok_or_else(|| "--strategy требует fixed|structural".to_string())?;
                    index += 2;
                }
                "--variant" => {
                    variant = args
                        .get(index + 1)
                        .cloned()
                        .ok_or_else(|| "--variant требует vector|filter|hybrid".to_string())?;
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
            strategy,
            variant,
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
        "День 24 — цитаты, источники и анти-галлюцинации (v{APP_VERSION})\n\n\
         Использование:\n  \
         cargo run                       веб-интерфейс\n  \
         cargo run -- benchmark          10 вопросов + 5 ловушек\n  \
         cargo run -- reindex            пересобрать индексы\n  \
         cargo run -- test               проверки\n  \
         cargo run -- report             сохранённые результаты\n\n\
         Опции:\n  \
         --host <host>                   адрес сервера (127.0.0.1)\n  \
         --port, -p <port>               порт (8080)\n  \
         --data <dir>                    документы (documents)\n  \
         --index <dir>                   индексы (index)\n  \
         --results <dir>                 результаты (results)\n  \
         --top-k-before <n>              кандидатов (20)\n  \
         --top-k-after <n>               чанков в контексте (5)\n  \
         --threshold <0..1>              порог «не знаю» (0.42)\n  \
         --strategy fixed|structural     индекс для бенчмарка\n  \
         --variant vector|filter|hybrid  retrieval для бенчмарка\n  \
         --force                         пересобрать индекс\n\n\
         Переменные окружения:\n  \
         DEEPSEEK_API_KEY                ключ DeepSeek\n  \
         DEEPSEEK_MODEL                  модель (deepseek-chat)"
    )
}
