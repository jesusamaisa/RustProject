use std::io::{IsTerminal, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use edge_core::mock::{MockConfig, MockEngine};
use edge_core::{Engine, SchedulerConfig};
use llm_edge::config::{EngineKind, Limits, ServeArgs};
use llm_edge::{App, router};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = "Tek düğümlü, SSE akışlı yerel LLM çıkarım ağ geçidi")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// HTTP servisini başlatır.
    Serve(ServeArgs),
    /// Rastgele ağırlıklı minik bir GGUF üretir (test ve CI için).
    #[cfg(feature = "candle")]
    MakeTiny {
        path: std::path::PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// `/readyz` 200 dönmüyorsa hata koduyla çıkar (Docker HEALTHCHECK).
    Healthcheck {
        #[arg(long, default_value = "127.0.0.1:8080")]
        addr: String,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Serve(args) => {
            limit_threads(args.threads);
            serve(args)
        }
        #[cfg(feature = "candle")]
        Command::MakeTiny { path, seed } => edge_core::tiny::write_tiny_gguf(&path, seed)
            .with_context(|| format!("{} yazılamadı", path.display())),
        Command::Healthcheck { addr } => healthcheck(&addr),
    }
}

/// candle iş parçacığı sayısını yalnızca ortam değişkeninden okur.
///
/// Havuzu dönerek bekler (spin); havuz + slotlar çekirdek sayısını aşınca
/// verim çöker. Bu yüzden kullanıcı bir şey belirtmediyse havuzu küçültürüz.
#[allow(unsafe_code)]
fn limit_threads(threads: Option<u16>) {
    const VAR: &str = "RAYON_NUM_THREADS";
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    let n = match threads {
        Some(n) => usize::from(n),
        None if std::env::var_os(VAR).is_some() => return,
        None => (cores / 2).max(1),
    };
    // SAFETY: `main`in ilk işi; tokio dahil başka iş parçacığı henüz yok.
    unsafe { std::env::set_var(VAR, n.to_string()) }
}

fn load_engine(args: &ServeArgs) -> Result<Arc<dyn Engine>> {
    match args.engine {
        EngineKind::Mock => Ok(Arc::new(MockEngine::new(MockConfig {
            context_len: args.context_len.unwrap_or(2048),
            decode_per_token: Duration::from_micros(args.mock_decode_us),
            ..MockConfig::default()
        }))),
        #[cfg(feature = "candle")]
        EngineKind::Gguf => {
            let path = args
                .model
                .as_deref()
                .context("`--engine gguf` için `--model` gerekli")?;
            Ok(Arc::new(edge_core::gguf::GgufEngine::load(
                path,
                args.context_len,
            )?))
        }
        #[cfg(not(feature = "candle"))]
        EngineKind::Gguf => bail!("bu ikili `candle` özelliği olmadan derlenmiş"),
    }
}

#[tokio::main]
async fn serve(args: ServeArgs) -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    if args.log_json {
        log.json().init();
    } else {
        log.init();
    }
    if args.context_len.is_some_and(|c| c < 2) {
        bail!("`--context-len` en az 2 olmalı");
    }

    let app = App::new(Limits {
        max_tokens: args.max_tokens,
        queue_timeout: Duration::from_millis(args.queue_timeout_ms),
        context_policy: args.context_policy,
        ..Limits::default()
    });
    let listener = tokio::net::TcpListener::bind(&args.addr)
        .await
        .with_context(|| format!("{} dinlenemiyor", args.addr))?;
    tracing::info!(addr = %listener.local_addr()?, engine = ?args.engine, "dinleniyor");

    // Port hemen açılır, model arka planda yüklenir; bu sırada /readyz 503 döner.
    let sched_cfg = SchedulerConfig {
        slots: args.slots.into(),
        queue_capacity: args.queue.into(),
        stall_timeout: Duration::from_millis(args.stall_timeout_ms),
        ..SchedulerConfig::default()
    };
    let drain_timeout = Duration::from_millis(args.drain_timeout_ms);
    let loader = {
        let app = app.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let t = std::time::Instant::now();
            let engine = load_engine(&args)?;
            tracing::info!(model = %engine.info().name, context_len = engine.info().context_len,
                load_ms = t.elapsed().as_millis() as u64, "model hazır");
            Ok(app.attach(engine, sched_cfg)?)
        })
    };

    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(());
    let server = axum::serve(listener, router(app.clone())).with_graceful_shutdown(async move {
        let _ = stop_rx.changed().await;
    });
    let supervisor = {
        let app = app.clone();
        async move {
            let load = async {
                loader.await.context("model yükleyici çöktü")??;
                std::future::pending::<Result<()>>().await
            };
            tokio::select! {
                r = load => r,
                () = shutdown_signal() => {
                    tracing::info!("kapanıyor: süren istekler tamamlanıyor");
                    app.begin_drain();
                    let _ = stop_tx.send(());
                    tokio::time::sleep(drain_timeout).await;
                    tracing::warn!("boşaltma süresi doldu, kalan istekler kesiliyor");
                    Ok(())
                }
            }
        }
    };
    tokio::select! {
        r = server => r.context("HTTP sunucusu durdu")?,
        r = supervisor => r?,
    }
    // İşçi iş parçacıklarını beklemeden çık; boşaltma süresi zaten işledi.
    std::process::exit(0)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
}

fn healthcheck(addr: &str) -> Result<()> {
    let timeout = Duration::from_secs(2);
    let sock = addr.to_socket_addrs()?.next().context("adres çözülemedi")?;
    let mut s = TcpStream::connect_timeout(&sock, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    write!(
        s,
        "GET /readyz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )?;
    let mut head = [0; 12];
    s.read_exact(&mut head)?;
    if &head != b"HTTP/1.1 200" {
        bail!("hazır değil: {}", String::from_utf8_lossy(&head));
    }
    Ok(())
}
