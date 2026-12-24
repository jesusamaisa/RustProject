use edge_core::{JobReport, Observer};
use prometheus::{
    Histogram, HistogramOpts, IntCounter, IntCounterVec, IntGauge, Opts, Registry, TextEncoder,
};

pub struct Metrics {
    registry: Registry,
    /// Kabul edilip biten işler; `outcome` = stop | length | context_length |
    /// cancelled | stalled | error.
    jobs: IntCounterVec,
    /// Kuyruğa hiç girmeyen ya da slot alamadan dönen istekler.
    pub rejected: IntCounterVec,
    prompt_tokens: IntCounter,
    completion_tokens: IntCounter,
    ttft: Histogram,
    queue_wait: Histogram,
    decode_rate: Histogram,
    pub queue_depth: IntGauge,
    pub active: IntGauge,
    pub resident_bytes: IntGauge,
    pub kv_bytes_per_token: IntGauge,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();
        // Adlar sabit olduğundan kayıt hatası ancak bir programlama hatası olabilir.
        macro_rules! reg {
            ($m:expr) => {{
                let m = $m.expect("geçerli metrik tanımı");
                registry
                    .register(Box::new(m.clone()))
                    .expect("benzersiz metrik adı");
                m
            }};
        }
        let seconds = |name: &str, help: &str| {
            let buckets = vec![
                0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
            ];
            Histogram::with_opts(HistogramOpts::new(name, help).buckets(buckets))
        };
        Self {
            jobs: reg!(IntCounterVec::new(
                Opts::new("edge_jobs_total", "Biten işler (sonuca göre)"),
                &["outcome"]
            )),
            rejected: reg!(IntCounterVec::new(
                Opts::new("edge_rejected_total", "Reddedilen istekler (nedene göre)"),
                &["reason"]
            )),
            prompt_tokens: reg!(IntCounter::new(
                "edge_prompt_tokens_total",
                "İstem token'ları"
            )),
            completion_tokens: reg!(IntCounter::new(
                "edge_completion_tokens_total",
                "Üretilen token'lar"
            )),
            ttft: reg!(seconds(
                "edge_ttft_seconds",
                "Kuyruğa girişten ilk token'a kadar geçen süre"
            )),
            queue_wait: reg!(seconds("edge_queue_wait_seconds", "Slot bekleme süresi")),
            decode_rate: reg!(Histogram::with_opts(
                HistogramOpts::new(
                    "edge_decode_tokens_per_second",
                    "İstek başına üretim hızı (ilk token hariç)"
                )
                .buckets(vec![
                    1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0
                ])
            )),
            queue_depth: reg!(IntGauge::new("edge_queue_depth", "Slot bekleyen istekler")),
            active: reg!(IntGauge::new(
                "edge_active_requests",
                "Üretim yapan istekler"
            )),
            resident_bytes: reg!(IntGauge::new(
                "edge_resident_memory_bytes",
                "Sürecin fiziksel bellek kullanımı"
            )),
            kv_bytes_per_token: reg!(IntGauge::new(
                "edge_kv_bytes_per_token",
                "Token başına hesaplanan KV önbelleği"
            )),
            registry,
        }
    }

    pub fn render(&self) -> Result<String, prometheus::Error> {
        TextEncoder::new().encode_to_string(&self.registry.gather())
    }
}

impl Observer for Metrics {
    fn on_finish(&self, r: &JobReport) {
        self.jobs.with_label_values(&[r.outcome.as_str()]).inc();
        self.prompt_tokens.inc_by(r.prompt_tokens as u64);
        self.completion_tokens.inc_by(r.completion_tokens as u64);
        self.queue_wait.observe(r.queue_wait.as_secs_f64());
        if let Some(t) = r.ttft {
            self.ttft.observe(t.as_secs_f64());
        }
        let decode = r.decode.as_secs_f64();
        if r.completion_tokens > 1 && decode > 0.0 {
            self.decode_rate
                .observe((r.completion_tokens - 1) as f64 / decode);
        }
        tracing::info!(
            outcome = r.outcome.as_str(),
            prompt_tokens = r.prompt_tokens,
            completion_tokens = r.completion_tokens,
            queue_ms = r.queue_wait.as_millis() as u64,
            ttft_ms = r.ttft.map(|t| t.as_millis() as u64),
            "iş bitti"
        );
    }
}
