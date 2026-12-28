use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use mcp_guard::{Guard, Policy, Store, http};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = "Ajan araç çağrıları için politika vekili")]
struct Cli {
    #[arg(
        long,
        global = true,
        env = "GUARD_POLICY",
        default_value = "data/policy.yaml"
    )]
    policy: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve {
        #[arg(long, env = "GUARD_ADDR", default_value = "127.0.0.1:8090")]
        addr: String,
        #[arg(long, env = "GUARD_DB", default_value = "guard.db")]
        db: PathBuf,
        #[arg(long, default_value_t = 64)]
        max_in_flight: usize,
        /// Tamamlanmış idempotency anahtarlarının saklanma süresi (saat).
        #[arg(long, default_value_t = 24)]
        keep_keys_hours: u32,
    },
    /// Etiketli çağrı kümesini politikaya karşı koşar; beklenmeyen karar varsa başarısız olur.
    Eval {
        #[arg(long, default_value = "data/cases.jsonl")]
        cases: PathBuf,
    },
    /// Karar gecikmesini ve denetim kaybını ölçer.
    Bench {
        #[arg(long, default_value_t = 1000)]
        calls: usize,
    },
    /// Belirtecin politikaya yazılacak özetini basar (belirteç stdin'den okunur).
    HashToken,
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    match cli.command {
        Command::Serve {
            addr,
            db,
            max_in_flight,
            keep_keys_hours,
        } => {
            ensure!(max_in_flight > 0, "`--max-in-flight` sıfır olamaz");
            let guard = start(&cli.policy, &db, None).await?;
            let store = guard.store().clone();
            let keep = i64::from(keep_keys_hours) * 3_600_000;
            tokio::spawn(async move {
                loop {
                    if let Err(e) = store.purge(keep).await {
                        tracing::warn!(error = %e, "eski anahtarlar silinemedi");
                    }
                    tokio::time::sleep(Duration::from_secs(600)).await;
                }
            });
            let listener = tokio::net::TcpListener::bind(&addr)
                .await
                .with_context(|| format!("{addr} dinlenemiyor"))?;
            tracing::info!(addr = %listener.local_addr()?, "dinleniyor");
            axum::serve(listener, http::router(guard, max_in_flight))
                .with_graceful_shutdown(async {
                    if tokio::signal::ctrl_c().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                })
                .await?;
            Ok(())
        }
        Command::Eval { cases } => eval(&cli.policy, &cases).await,
        Command::Bench { calls } => bench(&cli.policy, calls).await,
        Command::HashToken => {
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            println!("{}", mcp_guard::policy::token_hash(s.trim_end()));
            Ok(())
        }
    }
}

/// `per_minute`: ölçümde kotayı devre dışı bırakmak için geçersiz kılma.
async fn start(policy: &Path, db: &Path, per_minute: Option<u32>) -> Result<Arc<Guard>> {
    let yaml = std::fs::read_to_string(policy)
        .with_context(|| format!("{} okunamadı", policy.display()))?;
    let mut policy = Policy::parse(&yaml)?;
    // Göreli program adı önce vekilin kendi dizininde aranır.
    if let Some(dir) = std::env::current_exe()?.parent() {
        let name = &policy.server.command[0];
        let local = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if local.is_file() {
            policy.server.command[0] = local.to_string_lossy().into_owned();
        }
    }
    if let Some(n) = per_minute {
        policy.override_quotas(n);
    }
    let store = Store::open(db)
        .await
        .with_context(|| format!("{} açılamadı", db.display()))?;
    Ok(Guard::start(policy, store).await?)
}

#[derive(Deserialize)]
struct Case {
    /// Ajan belirteci (demo politikası).
    agent: String,
    tool: String,
    args: Value,
    key: Option<String>,
    expect: String,
}

struct TempDb(PathBuf);

impl TempDb {
    fn new(name: &str) -> Self {
        let file = format!("mcp-guard-{name}-{}.db", std::process::id());
        Self(std::env::temp_dir().join(file))
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}

async fn eval(policy: &Path, cases: &Path) -> Result<()> {
    let db = TempDb::new("eval");
    let guard = start(policy, &db.0, None).await?;
    let (mut bad, mut caught, mut passed, mut wrong) = (0, 0, 0, 0);
    let mut good = 0;
    for (i, line) in std::fs::read_to_string(cases)?.lines().enumerate() {
        let c: Case = serde_json::from_str(line).with_context(|| format!("satır {}", i + 1))?;
        let agent = guard
            .authenticate(&c.agent)
            .with_context(|| format!("satır {}: bilinmeyen ajan", i + 1))?;
        let got = match guard.call(agent, &c.tool, c.args, c.key).await {
            Ok(_) => "allow",
            Err(r) => r.reason,
        };
        if c.expect == "allow" {
            good += 1;
            passed += usize::from(got == "allow");
        } else {
            bad += 1;
            caught += usize::from(got != "allow");
        }
        if got != c.expect {
            wrong += 1;
            println!("satır {}: beklenen {}, gelen {got}", i + 1, c.expect);
        }
    }
    println!("ihlal yakalama: {caught}/{bad}, meşru çağrı geçişi: {passed}/{good}");
    guard.store().close().await;
    ensure!(wrong == 0, "{wrong} beklenmeyen karar");
    Ok(())
}

fn row(name: &str, mut us: Vec<f64>) {
    us.sort_by(f64::total_cmp);
    let p = |q: usize| us[(us.len() * q).div_ceil(100).max(1) - 1] / 1e3;
    println!("| {name} | {:.2} | {:.2} | {:.2} |", p(50), p(95), p(99));
}

async fn bench(policy: &Path, calls: usize) -> Result<()> {
    ensure!(calls > 0, "`--calls` sıfır olamaz");
    let db = TempDb::new("bench");
    let guard = start(policy, &db.0, Some(u32::MAX)).await?;
    let agent = guard
        .authenticate("okur-demo")
        .context("demo politikası gerekli")?;
    let ok = json!({"path": "/data/rapor.txt"});
    let evil = json!({"path": "/etc/passwd"});

    println!("| Yol ({calls} çağrı) | p50 (ms) | p95 (ms) | p99 (ms) |\n|:--|--:|--:|--:|");
    let mut direct = Vec::new();
    for _ in 0..calls {
        let t = Instant::now();
        guard.upstream().call_tool("read_file", &ok).await?;
        direct.push(t.elapsed().as_secs_f64() * 1e6);
    }
    row("Doğrudan araç (vekilsiz)", direct);
    for (name, args, key) in [
        ("İzinli", &ok, false),
        ("İzinli + idempotency", &ok, true),
        ("Ret (politika ihlali)", &evil, false),
    ] {
        let mut us = Vec::new();
        for i in 0..calls {
            let key = key.then(|| format!("k{i}"));
            let t = Instant::now();
            let r = guard.call(agent, "read_file", args.clone(), key).await;
            us.push(t.elapsed().as_secs_f64() * 1e6);
            ensure!(
                r.is_ok() == std::ptr::eq(args, &ok),
                "beklenmeyen karar: {r:?}"
            );
        }
        row(name, us);
    }
    let rows = guard.store().outcomes().await?;
    let total: i64 = rows.iter().map(|r| r.1).sum();
    println!(
        "\ndenetim: {} çağrı, {total} satır, kayıp {} ({rows:?})",
        calls * 3,
        (calls * 3) as i64 - total
    );
    guard.store().close().await;
    Ok(())
}
