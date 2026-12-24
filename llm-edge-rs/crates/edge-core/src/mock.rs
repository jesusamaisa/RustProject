//! Model dosyası ve API anahtarı gerektirmeyen deterministik motor.
//!
//! Çıktı yalnızca (istem, parametreler) değerine bağlıdır; gecikmeler yapaydır.
//! Kuyruk, akış ve iptal davranışını modelden yalıtılmış biçimde ölçmek içindir.

use std::time::Duration;

use crate::engine::{Engine, EngineError, EngineInfo, GenParams, Session, Step};
use crate::splitmix64;

const WORDS: &[&str] = &[
    " kuyruk",
    " token",
    " akış",
    " sınır",
    " bellek",
    " ölçüm",
    " istek",
    " yanıt",
    " model",
    " gecikme",
    " tohum",
    " iptal",
    " bağlam",
    " düğüm",
    " sıra",
    " eşik",
];

#[derive(Debug, Clone)]
pub struct MockConfig {
    pub context_len: usize,
    pub prefill_per_token: Duration,
    pub decode_per_token: Duration,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            context_len: 2048,
            prefill_per_token: Duration::from_micros(200),
            decode_per_token: Duration::from_millis(5),
        }
    }
}

pub struct MockEngine {
    info: EngineInfo,
    cfg: MockConfig,
}

impl MockEngine {
    pub fn new(cfg: MockConfig) -> Self {
        Self {
            info: EngineInfo {
                name: "mock".into(),
                context_len: cfg.context_len,
                kv_bytes_per_token: 0,
            },
            cfg,
        }
    }
}

impl Engine for MockEngine {
    fn info(&self) -> &EngineInfo {
        &self.info
    }

    /// Boşlukla ayrılmış her sözcük bir token'dır (FNV-1a özeti).
    fn tokenize(&self, text: &str) -> Vec<u32> {
        text.split_whitespace()
            .map(|w| {
                w.bytes().fold(0x811C_9DC5_u32, |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
                })
            })
            .collect()
    }

    fn start(&self, prompt: &[u32], params: &GenParams) -> Result<Box<dyn Session>, EngineError> {
        let mut state = prompt
            .iter()
            .fold(0, |h: u64, t| h.rotate_left(5) ^ u64::from(*t));
        if params.temperature > 0.0 {
            state ^= params.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        Ok(Box::new(MockSession {
            state,
            remaining: prompt.len(),
            cfg: self.cfg.clone(),
        }))
    }
}

struct MockSession {
    state: u64,
    remaining: usize,
    cfg: MockConfig,
}

impl Session for MockSession {
    fn prefill_step(&mut self) -> Result<bool, EngineError> {
        let n = self.remaining.min(64);
        std::thread::sleep(self.cfg.prefill_per_token * n as u32);
        self.remaining -= n;
        Ok(self.remaining == 0)
    }

    fn next_token(&mut self) -> Result<Step, EngineError> {
        std::thread::sleep(self.cfg.decode_per_token);
        let i = splitmix64(&mut self.state) as usize % WORDS.len();
        Ok(Step::Token(WORDS[i].as_bytes().to_vec()))
    }
}
