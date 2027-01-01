use std::collections::BTreeMap;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use schema_gate::extract::{Place, parse};
use schema_gate::provider::{OpenAi, words};
use schema_gate::{Completion, Gate, Message, Provider, ProviderError, Record};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    version,
    about = "Model çıktısını JSON şemasına göre doğrular ve onartır"
)]
struct Cli {
    #[arg(long, global = true, default_value = "data/schema.json")]
    schema: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Bir metindeki JSON'u ayıklayıp doğrular; `-` standart girdidir.
    Check {
        #[arg(default_value = "-")]
        input: PathBuf,
    },
    /// Hata enjekte eden sahte modelle her aşamanın katkısını ölçer.
    Bench {
        #[arg(long, default_value_t = 5000)]
        requests: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Görevleri OpenAI uyumlu gerçek bir servisle koşar. Anahtar: `OPENAI_API_KEY`.
    Run {
        #[arg(long, default_value = "data/tasks.jsonl")]
        tasks: PathBuf,
        #[arg(long, default_value = "http://127.0.0.1:11434/v1/chat/completions")]
        url: String,
        #[arg(long)]
        model: String,
        /// İsteme eklenecek örnek yanıt (JSON dosyası).
        #[arg(long)]
        example: Option<PathBuf>,
        #[arg(long, default_value_t = 2)]
        max_retries: usize,
        #[arg(long, default_value_t = 300)]
        timeout_s: u64,
        /// Doğrulama kayıtları, satır başına bir JSON.
        #[arg(long, default_value = "records.jsonl")]
        records: PathBuf,
    },
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    let schema = read(&cli.schema)?;
    let schema = serde_json::from_str(&schema).context("şema dosyası JSON değil")?;
    let mut gate = Gate::new(schema)?;
    match cli.command {
        Command::Check { input } => {
            let text = if input.as_os_str() == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            } else {
                read(&input)?
            };
            let (value, attempt) = gate.check(&text);
            let Some(value) = value else {
                for v in &attempt.violations {
                    let class = serde_json::to_value(v.class)?;
                    eprintln!("{} {} {}", class.as_str().unwrap_or(""), v.path, v.message);
                }
                return Ok(ExitCode::FAILURE);
            };
            println!("{value}");
        }
        Command::Bench { requests, seed } => {
            ensure!(requests > 0, "`--requests` sıfır olamaz");
            bench(&mut gate, requests, seed);
        }
        Command::Run {
            tasks,
            url,
            model,
            example,
            max_retries,
            timeout_s,
            records,
        } => {
            if let Some(path) = example {
                let example = serde_json::from_str(&read(&path)?).context("örnek JSON değil")?;
                gate = gate.with_example(example)?;
            }
            gate.max_retries = max_retries;
            let mut p = OpenAi::new(url, model, Duration::from_secs(timeout_s));
            p.api_key = std::env::var("OPENAI_API_KEY").ok();
            run(&gate, &mut p, &read(&tasks)?, &records)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("{} okunamadı", path.display()))
}

/// İlk yanıtın hangi aşamada kabul edilebilir hale geldiği.
#[derive(Default)]
struct Funnel {
    total: usize,
    /// Metnin tamamı, hiç dokunulmadan geçerli.
    strict: usize,
    /// Kod bloğundan ya da düz yazıdan ayıklanınca geçerli.
    extracted: usize,
    /// Söz dizimi de düzeltilince geçerli.
    fixed: usize,
    /// Onarım istekleriyle birlikte sonuçta geçerli.
    final_ok: usize,
    tokens: u64,
    extra: u64,
    classes: BTreeMap<String, usize>,
}

impl Funnel {
    fn add(&mut self, r: &Record, ok: bool) {
        self.total += 1;
        self.final_ok += usize::from(ok);
        self.tokens += r.total_tokens();
        self.extra += r.extra_tokens();
        let Some(first) = r.attempts.first() else {
            return;
        };
        if first.violations.is_empty() {
            self.fixed += 1;
            self.extracted += usize::from(first.fixes.is_empty());
            let whole = first.place == Some(Place::Whole) && first.fixes.is_empty();
            self.strict += usize::from(whole);
        }
        for v in &first.violations {
            let name = serde_json::to_value(v.class).expect("sabit ad");
            *self
                .classes
                .entry(name.as_str().unwrap_or("").into())
                .or_default() += 1;
        }
    }

    fn print(&self, retries: usize) {
        let pct = |n: usize| {
            format!(
                "{n}/{} (%{:.1})",
                self.total,
                100.0 * n as f64 / self.total as f64
            )
        };
        println!("| Aşama | Geçerli çıktı |\n|:--|--:|");
        println!("| Yalnızca ayrıştırıcı ve şema | {} |", pct(self.strict));
        println!("| + metinden ayıklama | {} |", pct(self.extracted));
        println!(
            "| + söz dizimi düzeltme (ilk geçiş) | {} |",
            pct(self.fixed)
        );
        println!(
            "| + en çok {retries} onarım isteği | {} |",
            pct(self.final_ok)
        );
        let base = (self.tokens - self.extra).max(1);
        println!(
            "\nEk token: %{:.1} ({} / {base})",
            100.0 * self.extra as f64 / base as f64,
            self.extra
        );
        if !self.classes.is_empty() {
            println!("\n| İlk yanıttaki ihlal | Sayı |\n|:--|--:|");
            for (c, n) in &self.classes {
                println!("| `{c}` | {n} |");
            }
        }
    }
}

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn chance(&mut self, p: f64) -> bool {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64 <= p
    }
}

/// Geçerli bir yanıtı varsayılmış olasılıklarla bozan model. Oranlar ölçüm değil girdidir.
struct Faulty(Rng);

impl Provider for Faulty {
    fn complete(&mut self, messages: &[Message]) -> Result<Completion, ProviderError> {
        // Onarım isteminde hata yapma olasılığı yarıya iner.
        let k = if messages.len() > 2 { 0.5 } else { 1.0 };
        let r = &mut self.0;
        let mut v = json!({"kategori": "kargo", "siparis_no": "TR-123456", "tutar_tl": 10.5,
                           "iade_istiyor": false, "ozet": format!("Özet {}", r.next_u64())});
        if r.chance(0.06 * k) {
            v["kategori"] = json!("şikayet");
        }
        if r.chance(0.05 * k) {
            v["tutar_tl"] = json!("10,5 TL");
        }
        if r.chance(0.05 * k) {
            v["aciklama"] = json!("ek alan");
        }
        if r.chance(0.05 * k) {
            v.as_object_mut().expect("nesne").remove("iade_istiyor");
        }
        let mut text = serde_json::to_string_pretty(&v).expect("JSON");
        if r.chance(0.04 * k) {
            text = text.replace("\n}", ",\n}");
        }
        if r.chance(0.03 * k) {
            text = text.replace("false", "False");
        }
        if r.chance(0.02 * k) {
            text.truncate(text.floor_char_boundary(text.len() / 3));
        } else if r.chance(0.35 * k) {
            text = format!("Tabii, işte sonuç:\n```json\n{text}\n```");
        } else if r.chance(0.1 * k) {
            text = format!("Sonuç: {text}\nBaşka sorunuz var mı?");
        }
        Ok(Completion {
            prompt_tokens: messages.iter().map(|m| words(&m.content)).sum(),
            completion_tokens: words(&text),
            text,
        })
    }
}

fn bench(gate: &mut Gate, requests: usize, seed: u64) {
    println!("{requests} istek, hata enjekte eden sahte model, tohum {seed}");
    for retries in [0, 1, 2, 3] {
        gate.max_retries = retries;
        let mut model = Faulty(Rng(seed));
        let mut f = Funnel::default();
        for _ in 0..requests {
            match gate.run(&mut model, "Kargom gecikti.") {
                Ok(a) => f.add(&a.record, true),
                Err(e) => f.add(&e.record, false),
            }
        }
        println!("\n### En çok {retries} onarım\n");
        f.print(retries);
    }
}

#[derive(Deserialize)]
struct Task {
    text: String,
    /// Doğruluğu denetlenecek alanlar.
    #[serde(default)]
    expect: BTreeMap<String, Value>,
}

fn run(gate: &Gate, model: &mut OpenAi, tasks: &str, records: &Path) -> Result<()> {
    let file = std::fs::File::create(records)
        .with_context(|| format!("{} yazılamadı", records.display()))?;
    let mut out = BufWriter::new(file);
    let mut f = Funnel::default();
    let mut fields = BTreeMap::<String, (usize, usize)>::new();
    let mut correct = 0;
    for (i, line) in tasks
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let task = parse(line).and_then(serde_json::from_value::<Task>);
        let task = task.with_context(|| format!("görev {}", i + 1))?;
        let result = gate.run(model, &task.text);
        let (value, cause, record) = match result {
            Ok(a) => (Some(a.value), None, a.record),
            Err(e) => (None, Some(e.cause.to_string()), e.record),
        };
        f.add(&record, value.is_some());
        if let Some(v) = &value {
            let mut all = true;
            for (k, want) in &task.expect {
                // 340 ile 340.0 aynı sayıdır.
                let same = match (v[k].as_f64(), want.as_f64()) {
                    (Some(a), Some(b)) => a == b,
                    _ => v[k] == *want,
                };
                let n = fields.entry(k.clone()).or_default();
                n.0 += usize::from(same);
                n.1 += 1;
                all &= same;
            }
            correct += usize::from(all);
        }
        let row = json!({"task": i + 1, "value": value, "cause": cause, "record": record});
        writeln!(out, "{row}")?;
        eprintln!(
            "{}. görev: {}",
            i + 1,
            cause.as_deref().unwrap_or("geçerli")
        );
    }
    out.flush()?;
    ensure!(f.total > 0, "görev yok");
    println!("Model `{}`, {} görev\n", model.model, f.total);
    f.print(gate.max_retries);
    println!("\n| Geçerli çıktıda doğru alan | Doğru |\n|:--|--:|");
    for (k, (ok, n)) in &fields {
        println!("| `{k}` | {ok}/{n} |");
    }
    println!("| Dört alanın tümü | {correct}/{} |", f.final_ok);
    Ok(())
}
