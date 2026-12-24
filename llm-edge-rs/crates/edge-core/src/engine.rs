//! Motor sözleşmesi. Zamanlayıcı yalnızca bu trait'leri tanır.

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("model yüklenemedi: {0}")]
    Load(String),
    #[error("çıkarım hatası: {0}")]
    Inference(String),
}

#[derive(Debug, Clone)]
pub struct EngineInfo {
    pub name: String,
    /// İstem + üretim için toplam token sınırı.
    pub context_len: usize,
    /// Slot başına, token başına KV önbelleği (bayt). Mock için 0.
    pub kv_bytes_per_token: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenParams {
    pub seed: u64,
    /// 0 ise açgözlü (argmax) seçim yapılır ve `seed` etkisizdir.
    pub temperature: f64,
    pub top_p: Option<f64>,
    pub max_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Token'ın ham baytları. Tek başına geçerli UTF-8 olmak zorunda değildir.
    Token(Vec<u8>),
    Eos,
}

/// İstekler arasında paylaşılan, değişmez model.
pub trait Engine: Send + Sync + 'static {
    fn info(&self) -> &EngineInfo;
    fn tokenize(&self, text: &str) -> Vec<u32>;
    /// Yeni ve diğer isteklerden yalıtılmış bir üretim oturumu açar.
    fn start(&self, prompt: &[u32], params: &GenParams) -> Result<Box<dyn Session>, EngineError>;
}

/// Tek isteğin durumu (KV önbelleği, RNG). Tek bir işçi iş parçacığında yaşar.
///
/// Her çağrı kısa sürmelidir: iptal yalnızca iki çağrı arasında fark edilir.
pub trait Session {
    /// İstemin bir parçasını işler; istem bittiğinde `true` döner.
    fn prefill_step(&mut self) -> Result<bool, EngineError>;
    fn next_token(&mut self) -> Result<Step, EngineError>;
}
