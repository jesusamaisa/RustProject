use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EngineKind {
    /// Deterministik sahte motor; model dosyası istemez.
    Mock,
    /// candle ile GGUF çıkarımı (CPU).
    Gguf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ContextPolicy {
    /// İstemin başını keser, kesilen token sayısını yanıtta bildirir.
    Truncate,
    /// 400 `context_length_exceeded` döner.
    Reject,
}

#[derive(Debug, Clone, Args)]
pub struct ServeArgs {
    #[arg(long, env = "EDGE_ADDR", default_value = "127.0.0.1:8080")]
    pub addr: String,
    #[arg(long, env = "EDGE_ENGINE", value_enum, default_value = "mock")]
    pub engine: EngineKind,
    /// GGUF dosyası (`--engine gguf` için zorunlu).
    #[arg(long, env = "EDGE_MODEL")]
    pub model: Option<PathBuf>,
    /// Aynı anda üretim yapan istek sayısı.
    #[arg(long, env = "EDGE_SLOTS", default_value_t = 2, value_parser = clap::value_parser!(u16).range(1..=256))]
    pub slots: u16,
    /// candle'ın hesap iş parçacığı sayısı; slotlar arasında paylaşılır.
    /// Varsayılan: mantıksal çekirdeklerin yarısı (bkz. docs/BOLUM.md, 6.3).
    #[arg(long, env = "EDGE_THREADS", value_parser = clap::value_parser!(u16).range(1..))]
    pub threads: Option<u16>,
    /// Slot bekleyebilecek istek sayısı; aşılırsa 429.
    #[arg(long, env = "EDGE_QUEUE", default_value_t = 16, value_parser = clap::value_parser!(u16).range(1..))]
    pub queue: u16,
    /// Kuyrukta en uzun bekleme; aşılırsa 503.
    #[arg(long, env = "EDGE_QUEUE_TIMEOUT_MS", default_value_t = 30_000)]
    pub queue_timeout_ms: u64,
    /// Okumayan istemci bu süre sonunda kesilir.
    #[arg(long, env = "EDGE_STALL_TIMEOUT_MS", default_value_t = 10_000)]
    pub stall_timeout_ms: u64,
    /// Kapanışta süren istekler için en uzun bekleme.
    #[arg(long, env = "EDGE_DRAIN_TIMEOUT_MS", default_value_t = 30_000)]
    pub drain_timeout_ms: u64,
    /// Bağlam penceresini modelin sınırının altına indirir.
    #[arg(long, env = "EDGE_CONTEXT_LEN")]
    pub context_len: Option<usize>,
    #[arg(
        long,
        env = "EDGE_CONTEXT_POLICY",
        value_enum,
        default_value = "truncate"
    )]
    pub context_policy: ContextPolicy,
    /// İstek başına `max_tokens` tavanı.
    #[arg(long, env = "EDGE_MAX_TOKENS", default_value_t = 1024)]
    pub max_tokens: usize,
    /// Mock: token başına üretim gecikmesi (mikrosaniye).
    #[arg(long, env = "EDGE_MOCK_DECODE_US", default_value_t = 5_000)]
    pub mock_decode_us: u64,
    /// Günlükleri JSON satırları olarak yazar.
    #[arg(long, env = "EDGE_LOG_JSON")]
    pub log_json: bool,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub max_tokens: usize,
    pub queue_timeout: Duration,
    pub context_policy: ContextPolicy,
    pub max_body_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tokens: 1024,
            queue_timeout: Duration::from_secs(30),
            context_policy: ContextPolicy::Truncate,
            max_body_bytes: 1 << 20,
        }
    }
}
