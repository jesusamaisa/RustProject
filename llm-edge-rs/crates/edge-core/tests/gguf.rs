//! Gerçek candle yolunu, kodla üretilen minik model üzerinde sınar.
#![cfg(feature = "candle")]

use std::path::PathBuf;

use edge_core::gguf::GgufEngine;
use edge_core::tiny::write_tiny_gguf;
use edge_core::{Engine, GenParams, Step};

fn tiny(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    write_tiny_gguf(&p, 42).unwrap();
    p
}

fn generate(e: &GgufEngine, prompt: &str, seed: u64, temperature: f64) -> Vec<u8> {
    let ids = e.tokenize(prompt);
    let params = GenParams {
        seed,
        temperature,
        top_p: Some(0.95),
        max_tokens: 24,
    };
    let mut s = e.start(&ids, &params).unwrap();
    while !s.prefill_step().unwrap() {}
    let mut out = Vec::new();
    for _ in 0..params.max_tokens {
        match s.next_token().unwrap() {
            Step::Token(b) => out.extend(b),
            Step::Eos => break,
        }
    }
    out
}

#[test]
fn model_file_is_byte_identical_for_same_seed() {
    let a = std::fs::read(tiny("a.gguf")).unwrap();
    let b = std::fs::read(tiny("b.gguf")).unwrap();
    assert!(a == b);
}

#[test]
fn seed_controls_sampling() {
    let e = GgufEngine::load(&tiny("seed.gguf"), None).unwrap();
    let a = generate(&e, "merhaba", 7, 1.0);
    assert_eq!(a, generate(&e, "merhaba", 7, 1.0));
    assert_ne!(a, generate(&e, "merhaba", 8, 1.0));
    // Sıcaklık 0: seed etkisiz.
    assert_eq!(
        generate(&e, "merhaba", 1, 0.0),
        generate(&e, "merhaba", 2, 0.0)
    );
}

#[test]
fn concurrent_sessions_do_not_share_state() {
    let e = GgufEngine::load(&tiny("conc.gguf"), None).unwrap();
    // Uzun olanlar 64 token'lık prefill parçasını aşar.
    let prompts: Vec<String> = (1..=6).map(|i| "abc ".repeat(i * 8)).collect();
    let alone: Vec<_> = prompts.iter().map(|p| generate(&e, p, 3, 1.0)).collect();
    let together: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = prompts
            .iter()
            .map(|p| s.spawn(|| generate(&e, p, 3, 1.0)))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(alone, together);
}

#[test]
fn bad_files_are_errors_not_panics() {
    let good = std::fs::read(tiny("good.gguf")).unwrap();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let cases: [(&str, &[u8]); 3] = [
        ("empty.gguf", b""),
        ("garbage.gguf", b"bu bir model degil"),
        ("truncated.gguf", &good[..good.len() / 2]),
    ];
    for (name, bytes) in cases {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        assert!(GgufEngine::load(&p, None).is_err(), "{name}");
    }
    assert!(GgufEngine::load(&dir.join("yok.gguf"), None).is_err());
}

#[test]
fn context_limit_only_narrows() {
    let p = tiny("ctx.gguf");
    let ctx = |l| GgufEngine::load(&p, l).unwrap().info().context_len;
    assert_eq!(
        (ctx(None), ctx(Some(100)), ctx(Some(9999))),
        (256, 100, 256)
    );
}
