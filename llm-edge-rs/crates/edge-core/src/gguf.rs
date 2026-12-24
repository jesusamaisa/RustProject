//! candle üzerinde GGUF çıkarımı (CPU, `llama` mimarisi: Llama 2, Mistral 7B, TinyLlama...).

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use candle_core::quantized::gguf_file::{Content, Value};
use candle_core::{Device, Tensor};
use candle_transformers::generation::LogitsProcessor;
use candle_transformers::models::quantized_llama::{MAX_SEQ_LEN, ModelWeights};

use crate::engine::{Engine, EngineError, EngineInfo, GenParams, Session, Step};
use crate::spm::{SpmTokenizer, SpmVocab};

/// İstem bu boyda parçalarla işlenir; iptal iki parça arasında yakalanır.
const PREFILL_CHUNK: usize = 64;

pub struct GgufEngine {
    info: EngineInfo,
    /// Hiç çalıştırılmamış kopya. Tensörler `Arc` olduğundan klonlamak ağırlık kopyalamaz.
    model: ModelWeights,
    tokenizer: Arc<SpmTokenizer>,
}

fn load_err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Load(e.to_string())
}

fn infer_err(e: candle_core::Error) -> EngineError {
    EngineError::Inference(e.to_string())
}

fn int(v: &Value) -> Option<i64> {
    Some(match v {
        Value::U8(x) => i64::from(*x),
        Value::I8(x) => i64::from(*x),
        Value::U16(x) => i64::from(*x),
        Value::I16(x) => i64::from(*x),
        Value::U32(x) => i64::from(*x),
        Value::I32(x) => i64::from(*x),
        Value::U64(x) => i64::try_from(*x).ok()?,
        Value::I64(x) => *x,
        _ => return None,
    })
}

fn get<'a>(ct: &'a Content, key: &str) -> Result<&'a Value, EngineError> {
    ct.metadata
        .get(key)
        .ok_or_else(|| load_err(format!("GGUF üstverisinde `{key}` yok")))
}

fn get_usize(ct: &Content, key: &str) -> Result<usize, EngineError> {
    int(get(ct, key)?)
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| load_err(format!("`{key}` negatif olmayan bir tamsayı değil")))
}

fn get_array<T>(
    ct: &Content,
    key: &str,
    f: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>, EngineError> {
    get(ct, key)?
        .to_vec()
        .map_err(load_err)?
        .iter()
        .map(f)
        .collect::<Option<_>>()
        .ok_or_else(|| load_err(format!("`{key}` beklenmeyen türde öğe içeriyor")))
}

fn load_tokenizer(ct: &Content) -> Result<SpmTokenizer, EngineError> {
    let kind = get(ct, "tokenizer.ggml.model")?
        .to_string()
        .map_err(load_err)?;
    if kind != "llama" {
        return Err(load_err(format!(
            "desteklenmeyen tokenizer `{kind}` (yalnızca SentencePiece/`llama`)"
        )));
    }
    let add_bos = match ct.metadata.get("tokenizer.ggml.add_bos_token") {
        Some(v) => v.to_bool().map_err(load_err)?,
        None => true,
    };
    let id = |key| get_usize(ct, key).map(|v| v as u32);
    SpmTokenizer::new(SpmVocab {
        tokens: get_array(ct, "tokenizer.ggml.tokens", |v| v.to_string().ok().cloned())?,
        scores: get_array(ct, "tokenizer.ggml.scores", |v| v.to_f32().ok())?,
        types: get_array(ct, "tokenizer.ggml.token_type", int)?,
        bos: if add_bos {
            Some(id("tokenizer.ggml.bos_token_id")?)
        } else {
            None
        },
        eos: id("tokenizer.ggml.eos_token_id")?,
    })
    .map_err(load_err)
}

impl GgufEngine {
    /// `context_limit`, modelin kendi bağlamını yalnızca daraltabilir.
    pub fn load(path: &Path, context_limit: Option<usize>) -> Result<Self, EngineError> {
        let file = File::open(path).map_err(|e| load_err(format!("{}: {e}", path.display())))?;
        let mut reader = BufReader::new(file);
        let ct = Content::read(&mut reader).map_err(load_err)?;

        let arch = get(&ct, "general.architecture")?
            .to_string()
            .map_err(load_err)?;
        if arch != "llama" {
            return Err(load_err(format!(
                "desteklenmeyen mimari `{arch}` (yalnızca `llama`)"
            )));
        }
        let tokenizer = load_tokenizer(&ct)?;

        let layers = get_usize(&ct, "llama.block_count")?;
        let embd = get_usize(&ct, "llama.embedding_length")?;
        let heads = get_usize(&ct, "llama.attention.head_count")?;
        let kv_heads = get_usize(&ct, "llama.attention.head_count_kv")?;
        if heads == 0 || kv_heads == 0 {
            return Err(load_err("dikkat başlığı sayısı sıfır olamaz"));
        }
        // candle RoPE tablosu MAX_SEQ_LEN ile sınırlı; aşmak çalışma zamanı hatası olur.
        let context_len = get_usize(&ct, "llama.context_length")?
            .min(MAX_SEQ_LEN)
            .min(context_limit.unwrap_or(usize::MAX));

        let model = ModelWeights::from_gguf(ct, &mut reader, &Device::Cpu).map_err(load_err)?;
        let name = path
            .file_stem()
            .map_or_else(|| "gguf".into(), |s| s.to_string_lossy().into_owned());
        Ok(Self {
            info: EngineInfo {
                name,
                context_len,
                // K ve V, f32, katman başına kv_heads * head_dim.
                kv_bytes_per_token: 2 * 4 * layers * kv_heads * (embd / heads),
            },
            model,
            tokenizer: Arc::new(tokenizer),
        })
    }
}

impl Engine for GgufEngine {
    fn info(&self) -> &EngineInfo {
        &self.info
    }

    fn tokenize(&self, text: &str) -> Vec<u32> {
        self.tokenizer.encode(text)
    }

    fn start(&self, prompt: &[u32], params: &GenParams) -> Result<Box<dyn Session>, EngineError> {
        Ok(Box::new(GgufSession {
            model: self.model.clone(),
            tokenizer: self.tokenizer.clone(),
            sampler: LogitsProcessor::new(params.seed, Some(params.temperature), params.top_p),
            pending: prompt.to_vec(),
            pos: 0,
            logits: None,
        }))
    }
}

struct GgufSession {
    model: ModelWeights,
    tokenizer: Arc<SpmTokenizer>,
    sampler: LogitsProcessor,
    /// Henüz modele verilmemiş token'lar: önce istem, sonra son üretilen token.
    pending: Vec<u32>,
    pos: usize,
    logits: Option<Tensor>,
}

impl GgufSession {
    fn feed(&mut self, n: usize) -> Result<(), EngineError> {
        let chunk: Vec<u32> = self.pending.drain(..n).collect();
        let x = Tensor::new(chunk.as_slice(), &Device::Cpu)
            .and_then(|t| t.unsqueeze(0))
            .map_err(infer_err)?;
        let logits = self.model.forward(&x, self.pos).map_err(infer_err)?;
        self.pos += n;
        self.logits = Some(logits.squeeze(0).map_err(infer_err)?);
        Ok(())
    }
}

impl Session for GgufSession {
    fn prefill_step(&mut self) -> Result<bool, EngineError> {
        let n = self.pending.len().min(PREFILL_CHUNK);
        if n > 0 {
            self.feed(n)?;
        }
        Ok(self.pending.is_empty())
    }

    fn next_token(&mut self) -> Result<Step, EngineError> {
        if !self.pending.is_empty() {
            self.feed(self.pending.len())?;
        }
        let logits = self
            .logits
            .as_ref()
            .ok_or_else(|| EngineError::Inference("boş istem".into()))?;
        let id = self.sampler.sample(logits).map_err(infer_err)?;
        if id == self.tokenizer.eos() {
            return Ok(Step::Eos);
        }
        self.pending.push(id);
        Ok(Step::Token(self.tokenizer.decode(id).to_vec()))
    }
}
