//! Rastgele ağırlıklı minik bir `llama` GGUF dosyası üretir.
//!
//! Çıktısı anlamsızdır; amaç, gerçek GGUF okuma + tokenizer + KV önbelleği +
//! örnekleme yolunu indirme yapmadan CI'da çalıştırmaktır.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use candle_core::quantized::gguf_file::{self, Value};
use candle_core::quantized::{GgmlDType, QTensor};
use candle_core::{DType, Device, Result, Tensor};

use crate::splitmix64;

const EMBD: usize = 64;
const FFN: usize = 128;
const HEADS: usize = 4;
const KV_HEADS: usize = 2;
const LAYERS: usize = 2;
const CONTEXT: u32 = 256;

pub fn write_tiny_gguf(path: &Path, seed: u64) -> Result<()> {
    let mut tokens: Vec<String> = ["<unk>", "<s>", "</s>"].map(String::from).to_vec();
    let mut types = vec![2, 3, 3];
    for b in 0..=255u8 {
        tokens.push(format!("<0x{b:02X}>"));
        types.push(6);
    }
    for c in ('a'..='z').chain(['\u{2581}']) {
        tokens.push(c.to_string());
        types.push(1);
    }
    let vocab = tokens.len();

    let mut rng = seed;
    let mut tensor = |shape: &[usize]| -> Result<QTensor> {
        let n = shape.iter().product();
        // [-0.1, 0.1) aralığında düzgün dağılım
        let data: Vec<f32> = (0..n)
            .map(|_| ((splitmix64(&mut rng) >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.2)
            .collect();
        QTensor::quantize(
            &Tensor::from_vec(data, shape, &Device::Cpu)?,
            GgmlDType::Q8_0,
        )
    };
    let ones = || {
        QTensor::quantize(
            &Tensor::ones(EMBD, DType::F32, &Device::Cpu)?,
            GgmlDType::F32,
        )
    };

    let kv_dim = EMBD / HEADS * KV_HEADS;
    let mut tensors = vec![
        ("token_embd.weight".to_string(), tensor(&[vocab, EMBD])?),
        ("output.weight".to_string(), tensor(&[vocab, EMBD])?),
        ("output_norm.weight".to_string(), ones()?),
    ];
    for l in 0..LAYERS {
        for (name, shape) in [
            ("attn_q", [EMBD, EMBD]),
            ("attn_k", [kv_dim, EMBD]),
            ("attn_v", [kv_dim, EMBD]),
            ("attn_output", [EMBD, EMBD]),
            ("ffn_gate", [FFN, EMBD]),
            ("ffn_up", [FFN, EMBD]),
            ("ffn_down", [EMBD, FFN]),
        ] {
            tensors.push((format!("blk.{l}.{name}.weight"), tensor(&shape)?));
        }
        tensors.push((format!("blk.{l}.attn_norm.weight"), ones()?));
        tensors.push((format!("blk.{l}.ffn_norm.weight"), ones()?));
    }

    let s = |v: &str| Value::String(v.into());
    let n = |v: usize| Value::U32(v as u32);
    let metadata = [
        ("general.architecture", s("llama")),
        ("llama.context_length", Value::U32(CONTEXT)),
        ("llama.embedding_length", n(EMBD)),
        ("llama.block_count", n(LAYERS)),
        ("llama.feed_forward_length", n(FFN)),
        ("llama.rope.dimension_count", n(EMBD / HEADS)),
        ("llama.attention.head_count", n(HEADS)),
        ("llama.attention.head_count_kv", n(KV_HEADS)),
        ("llama.attention.layer_norm_rms_epsilon", Value::F32(1e-5)),
        ("tokenizer.ggml.model", s("llama")),
        (
            "tokenizer.ggml.scores",
            Value::Array(vec![Value::F32(0.0); vocab]),
        ),
        (
            "tokenizer.ggml.tokens",
            Value::Array(tokens.into_iter().map(Value::String).collect()),
        ),
        (
            "tokenizer.ggml.token_type",
            Value::Array(types.into_iter().map(Value::I32).collect()),
        ),
        ("tokenizer.ggml.bos_token_id", Value::U32(1)),
        ("tokenizer.ggml.eos_token_id", Value::U32(2)),
    ];
    let metadata: Vec<_> = metadata.iter().map(|(k, v)| (*k, v)).collect();
    let tensors: Vec<_> = tensors.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut w = BufWriter::new(File::create(path)?);
    gguf_file::write(&mut w, &metadata, &tensors)?;
    w.flush()?;
    Ok(())
}
