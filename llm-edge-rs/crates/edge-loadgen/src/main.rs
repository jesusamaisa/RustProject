//! Kapalı döngü yük üreteci: her sanal istemci yanıtı bitince yenisini yollar.
//!
//! Gecikmeler istemci tarafında ölçülür (istek gönderimi -> ilk SSE metni).
//! Aynı istemin farklı koşumlardaki çıktıları karşılaştırılarak
//! tekrarlanabilirlik de denetlenir.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(version, about = "llm-edge için kapalı döngü yük üreteci")]
struct Args {
    #[arg(long, env = "EDGE_URL", default_value = "http://127.0.0.1:8080")]
    url: String,
    #[arg(long, default_value = "data/prompts.jsonl")]
    prompts: PathBuf,
    /// Denenecek eşzamanlı istemci sayıları.
    #[arg(long, value_delimiter = ',', default_value = "1,2,4,8")]
    concurrency: Vec<usize>,
    /// Her eşzamanlılık düzeyinde gönderilecek istek sayısı.
    #[arg(long, default_value_t = 64)]
    requests: usize,
    #[arg(long, default_value_t = 64)]
    max_tokens: usize,
    #[arg(long, default_value_t = 42)]
    seed: u64,
    #[arg(long, default_value_t = 0.8)]
    temperature: f64,
    /// Yük yerine iptal gecikmesini ölçer: ilk metinden sonra bağlantıyı koparır.
    #[arg(long)]
    cancel_probes: Option<usize>,
    /// Sonuçları JSON olarak da yazar.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
struct Prompt {
    id: String,
    prompt: String,
}

struct Success {
    ttft: Duration,
    total: Duration,
    tokens: usize,
    text: String,
}

enum Reply {
    Ok(Success),
    Http(u16),
    Failed(String),
}

#[derive(Debug, Serialize)]
struct Level {
    concurrency: usize,
    ok: usize,
    http_429: usize,
    http_503: usize,
    failed: usize,
    ttft_p50_ms: f64,
    ttft_p95_ms: f64,
    ttft_p99_ms: f64,
    /// İstek başına üretim hızı, medyan (ilk token hariç).
    tokens_per_s_request_p50: f64,
    /// Toplam token / düzeyin duvar saati süresi.
    tokens_per_s_total: f64,
    rss_peak_mib: f64,
    nondeterministic: usize,
}

struct Load {
    http: Client,
    args: Args,
    prompts: Vec<Prompt>,
    /// İstem kimliği -> ilk görülen çıktı.
    reference: Mutex<HashMap<String, String>>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        args.requests > 0 && args.concurrency.iter().all(|c| *c > 0),
        "istek ve istemci sayısı sıfır olamaz"
    );
    let raw = std::fs::read_to_string(&args.prompts)
        .with_context(|| format!("{} okunamadı", args.prompts.display()))?;
    let prompts = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<Vec<Prompt>, _>>()
        .context("prompts.jsonl biçimi hatalı")?;
    ensure!(!prompts.is_empty(), "istem dosyası boş");

    let load = Arc::new(Load {
        http: Client::new(),
        args,
        prompts,
        reference: Mutex::default(),
    });
    load.wait_ready().await?;
    if let Some(n) = load.args.cancel_probes {
        return load.probe_cancel(n).await;
    }
    // Isınma: ilk bağlantı ve sayfa hataları ölçüme girmesin.
    if let Reply::Failed(e) = load.request(0).await {
        bail!("ısınma isteği başarısız: {e}");
    }

    println!(
        "| İstemci | 200 | 429 | 503 | Hata | TTFT p50 (ms) | p95 | p99 | token/s (istek) | token/s (toplam) | Tepe RSS (MiB) | Farklı çıktı |"
    );
    println!("|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|");
    let mut levels = Vec::new();
    for c in load.args.concurrency.clone() {
        let l = load.clone().level(c).await?;
        println!(
            "| {} | {} | {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.0} | {} |",
            l.concurrency,
            l.ok,
            l.http_429,
            l.http_503,
            l.failed,
            l.ttft_p50_ms,
            l.ttft_p95_ms,
            l.ttft_p99_ms,
            l.tokens_per_s_request_p50,
            l.tokens_per_s_total,
            l.rss_peak_mib,
            l.nondeterministic
        );
        levels.push(l);
    }
    if let Some(path) = &load.args.out {
        std::fs::write(path, serde_json::to_string_pretty(&levels)?)?;
    }
    ensure!(
        levels
            .iter()
            .all(|l| l.failed == 0 && l.nondeterministic == 0),
        "başarısız ya da tekrarlanamayan istek var"
    );
    Ok(())
}

impl Load {
    async fn wait_ready(&self) -> Result<()> {
        let url = format!("{}/readyz", self.args.url);
        let end = Instant::now() + Duration::from_secs(120);
        while Instant::now() < end {
            if let Ok(r) = self.http.get(&url).send().await
                && r.status().is_success()
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        bail!("{url} 120 sn içinde hazır olmadı")
    }

    async fn level(self: Arc<Self>, concurrency: usize) -> Result<Level> {
        let next = Arc::new(AtomicUsize::new(0));
        let rss_peak = Arc::new(Mutex::new(0.0_f64));
        let sampler = tokio::spawn({
            let (load, peak) = (self.clone(), rss_peak.clone());
            async move {
                loop {
                    if let Ok(v) = load.metric("edge_resident_memory_bytes").await {
                        let mut p = peak.lock().unwrap();
                        *p = p.max(v / f64::from(1 << 20));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        });
        let start = Instant::now();
        let clients: Vec<_> = (0..concurrency)
            .map(|_| {
                let (load, next) = (self.clone(), next.clone());
                tokio::spawn(async move {
                    let mut replies = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= load.args.requests {
                            return replies;
                        }
                        replies.push((i, load.request(i).await));
                    }
                })
            })
            .collect();
        let mut replies = Vec::new();
        for c in clients {
            replies.extend(c.await?);
        }
        let wall = start.elapsed();
        sampler.abort();
        let rss_peak = *rss_peak.lock().unwrap();
        Ok(self.summarize(concurrency, &replies, wall, rss_peak))
    }

    fn summarize(
        &self,
        concurrency: usize,
        replies: &[(usize, Reply)],
        wall: Duration,
        rss_peak_mib: f64,
    ) -> Level {
        let (mut http_429, mut http_503, mut failed, mut nondeterministic) = (0, 0, 0, 0);
        let (mut ttft, mut rate, mut tokens, mut ok) = (Vec::new(), Vec::new(), 0, 0);
        let mut reference = self.reference.lock().unwrap();
        for (i, r) in replies {
            match r {
                Reply::Ok(s) => {
                    ok += 1;
                    tokens += s.tokens;
                    ttft.push(s.ttft.as_secs_f64() * 1e3);
                    let decode = (s.total - s.ttft).as_secs_f64();
                    if s.tokens > 1 && decode > 0.0 {
                        rate.push((s.tokens - 1) as f64 / decode);
                    }
                    let id = &self.prompts[i % self.prompts.len()].id;
                    let first = reference
                        .entry(id.clone())
                        .or_insert_with(|| s.text.clone());
                    nondeterministic += usize::from(*first != s.text);
                }
                Reply::Http(429) => http_429 += 1,
                Reply::Http(503) => http_503 += 1,
                Reply::Http(code) => {
                    failed += 1;
                    eprintln!("istek {i}: HTTP {code}");
                }
                Reply::Failed(e) => {
                    failed += 1;
                    eprintln!("istek {i}: {e}");
                }
            }
        }
        ttft.sort_by(f64::total_cmp);
        rate.sort_by(f64::total_cmp);
        Level {
            concurrency,
            ok,
            http_429,
            http_503,
            failed,
            ttft_p50_ms: percentile(&ttft, 50),
            ttft_p95_ms: percentile(&ttft, 95),
            ttft_p99_ms: percentile(&ttft, 99),
            tokens_per_s_request_p50: percentile(&rate, 50),
            tokens_per_s_total: tokens as f64 / wall.as_secs_f64(),
            rss_peak_mib,
            nondeterministic,
        }
    }

    fn body(&self, i: usize) -> Value {
        json!({
            "prompt": self.prompts[i % self.prompts.len()].prompt,
            "max_tokens": self.args.max_tokens,
            "seed": self.args.seed,
            "temperature": self.args.temperature,
            "stream": true,
        })
    }

    async fn request(&self, i: usize) -> Reply {
        match self.try_request(i).await {
            Ok(r) => r,
            Err(e) => Reply::Failed(format!("{e:#}")),
        }
    }

    async fn try_request(&self, i: usize) -> Result<Reply> {
        let start = Instant::now();
        let url = format!("{}/v1/completions", self.args.url);
        let res = self.http.post(url).json(&self.body(i)).send().await?;
        if !res.status().is_success() {
            return Ok(Reply::Http(res.status().as_u16()));
        }
        let mut stream = res.bytes_stream();
        let mut buf = Vec::new();
        let (mut text, mut ttft, mut tokens) = (String::new(), None, None);
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk?);
            while let Some(end) = buf.windows(2).position(|w| w == b"\n\n") {
                let event: Vec<u8> = buf.drain(..end + 2).collect();
                for line in std::str::from_utf8(&event)?.lines() {
                    let Some(data) = line.strip_prefix("data: ") else {
                        continue;
                    };
                    if data == "[DONE]" {
                        return Ok(Reply::Ok(Success {
                            ttft: ttft.context("hiç metin gelmedi")?,
                            total: start.elapsed(),
                            tokens: tokens.context("kullanım bilgisi gelmedi")?,
                            text,
                        }));
                    }
                    let v: Value = serde_json::from_str(data)?;
                    if let Some(e) = v.get("error") {
                        bail!("akış hatası: {e}");
                    }
                    let piece = v["choices"][0]["text"].as_str().unwrap_or_default();
                    if !piece.is_empty() {
                        ttft.get_or_insert_with(|| start.elapsed());
                        text.push_str(piece);
                    }
                    if let Some(n) = v["usage"]["completion_tokens"].as_u64() {
                        tokens = Some(n as usize);
                    }
                }
            }
        }
        bail!("akış [DONE] gelmeden kapandı")
    }

    /// Etiketsiz bir metriğin değerini okur.
    async fn metric(&self, name: &str) -> Result<f64> {
        let url = format!("{}/metrics", self.args.url);
        let body = self.http.get(url).send().await?.text().await?;
        body.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
            .with_context(|| format!("`{name}` metriği yok"))
    }

    async fn probe_cancel(&self, n: usize) -> Result<()> {
        let mut ms = Vec::with_capacity(n);
        for i in 0..n {
            let url = format!("{}/v1/completions", self.args.url);
            let res = self.http.post(url).json(&self.body(i)).send().await?;
            ensure!(res.status().is_success(), "HTTP {}", res.status());
            let mut stream = res.bytes_stream();
            stream.next().await.context("boş akış")??;
            ensure!(
                self.metric("edge_active_requests").await? >= 1.0,
                "istek bağlantı kesilmeden bitti; --max-tokens değerini artırın"
            );
            drop(stream);
            let t = Instant::now();
            while self.metric("edge_active_requests").await? > 0.0 {
                ensure!(t.elapsed() < Duration::from_secs(60), "iş iptal edilmedi");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
        ms.sort_by(f64::total_cmp);
        println!(
            "iptal -> slot serbest (n={n}): p50 {:.1} ms, p95 {:.1} ms, en uzun {:.1} ms",
            percentile(&ms, 50),
            percentile(&ms, 95),
            percentile(&ms, 100)
        );
        Ok(())
    }
}

/// En yakın sıra (nearest-rank) yüzdeliği; girdi sıralı olmalıdır.
fn percentile(sorted: &[f64], p: usize) -> f64 {
    let rank = (sorted.len() * p).div_ceil(100).max(1);
    sorted.get(rank - 1).copied().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn nearest_rank() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&v, 50), 50.0);
        assert_eq!(percentile(&v, 99), 99.0);
        assert_eq!(percentile(&[7.0], 95), 7.0);
        assert!(percentile(&[], 50).is_nan());
    }
}
