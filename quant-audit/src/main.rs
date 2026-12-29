use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use quant_audit::quant::{Scheme, Stats};
use quant_audit::report::{Report, audit, match_models};
use quant_audit::{model, synth};

const DEFAULT: &str =
    "int8-tensor,int8-channel,int8-channel-asym,int4-channel,int4-g32,int4-g32-asym,int4-g32-mse";

/// Çıkış kodu: 0 sorun yok, 1 regresyon ya da eşleşmeyen tensör, 2 hata.
#[derive(Parser)]
#[command(
    version,
    about = "Model ağırlıklarında INT8/INT4 nicemleme hatasını katman katman ölçer"
)]
enum Cli {
    /// Bir safetensors dosyasını benzetilmiş nicemlemeyle denetler.
    Audit {
        model: PathBuf,
        /// Virgülle ayrılmış yöntemler: int{4,8}-{tensor,channel,gN}[-asym][-mse]
        #[arg(long, value_delimiter = ',', default_value = DEFAULT)]
        schemes: Vec<Scheme>,
        /// Raporu JSON olarak yazar; sonraki çalışmada taban çizgisi olur.
        #[arg(long)]
        save: Option<PathBuf>,
        /// Önceki rapor; SQNR bundan fazla düşerse çıkış kodu 1 olur.
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[arg(long, default_value_t = 0.5)]
        max_drop_db: f64,
        /// Yalnızca özet tabloyu yazar.
        #[arg(long)]
        summary: bool,
    },
    /// İki dosyanın tensörlerini ada göre eşleştirip farkını ölçer.
    Compare { reference: PathBuf, other: PathBuf },
    /// Sentetik örnek modeli yazar.
    Gen {
        #[arg(long, default_value = "data/synthetic.safetensors")]
        out: PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, default_value_t = 128)]
        side: usize,
    },
    /// Denetim hızını ölçer.
    Bench,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("hata: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<bool> {
    match cli {
        Cli::Audit {
            model: path,
            schemes,
            save,
            baseline,
            max_drop_db,
            summary,
        } => {
            // Taban çizgisi önce okunur: `--save` aynı dosyaya yazabilir.
            let base = baseline.map(|p| -> Result<Report> {
                let text = std::fs::read_to_string(&p)
                    .with_context(|| format!("{} okunamadı", p.display()))?;
                serde_json::from_str(&text).with_context(|| format!("{} bozuk", p.display()))
            });
            let base = base.transpose()?;
            let report = audit(&model::load(&path)?, &schemes);
            print(&report, summary);
            if let Some(p) = save {
                let text = serde_json::to_string_pretty(&report)? + "\n";
                std::fs::write(&p, text).with_context(|| format!("{} yazılamadı", p.display()))?;
            }
            let Some(base) = base else { return Ok(true) };
            let worse = report.regressions(&base, max_drop_db);
            if worse.is_empty() {
                println!("\nTaban çizgisine göre regresyon yok.");
            } else {
                println!("\nRegresyon ({}):", worse.len());
                worse.iter().for_each(|w| println!("- {w}"));
            }
            Ok(worse.is_empty())
        }
        Cli::Compare { reference, other } => {
            let m = match_models(&model::load(&reference)?, &model::load(&other)?);
            println!("| Tensör | SQNR (dB) | Kosinüs | En büyük hata |\n|:--|--:|--:|--:|");
            for (name, s) in &m.same {
                println!(
                    "| {name} | {} | {} | {:.2e} |",
                    db(s),
                    cosine(s),
                    s.max_abs_error
                );
            }
            if !m.is_complete() {
                println!("\nEşleşmeyenler:");
            }
            for (n, hint) in &m.missing {
                let hint = hint.as_ref().map(|h| format!("; `{h}` olabilir mi?"));
                println!("- `{n}` ikinci dosyada yok{}", hint.unwrap_or_default());
            }
            m.extra
                .iter()
                .for_each(|n| println!("- `{n}` yalnızca ikinci dosyada"));
            for (n, a, b) in &m.shape {
                println!("- `{n}` biçimi farklı: {a:?} / {b:?}");
            }
            m.non_finite
                .iter()
                .for_each(|n| println!("- `{n}` NaN ya da sonsuz içeriyor"));
            Ok(m.is_complete())
        }
        Cli::Gen { out, seed, side } => {
            ensure!(side >= 8, "`--side` en az 8 olmalı");
            let bytes = model::encode(&synth::model(seed, side))?;
            std::fs::write(&out, &bytes)
                .with_context(|| format!("{} yazılamadı", out.display()))?;
            println!("{}: {} bayt", out.display(), bytes.len());
            Ok(true)
        }
        Cli::Bench => {
            bench()?;
            Ok(true)
        }
    }
}

fn db(s: &Stats) -> String {
    s.sqnr_db.map_or("hatasız".into(), |d| format!("{d:.1}"))
}

fn cosine(s: &Stats) -> String {
    s.cosine.map_or("–".into(), |c| format!("{c:.6}"))
}

fn print(r: &Report, summary: bool) {
    if !summary {
        println!(
            "| Katman | Yöntem | SQNR (dB) | Kosinüs | En büyük hata | Kırpılan | Sıfır ölçekli grup | Boyut |"
        );
        println!("|:--|:--|--:|--:|--:|--:|--:|--:|");
        for l in &r.layers {
            for name in &r.schemes {
                let Some(s) = l.results.get(name) else {
                    continue;
                };
                println!(
                    "| {} {:?} | {name} | {} | {} | {:.2e} | {} | {}/{} | %{:.1} |",
                    l.name,
                    l.shape,
                    db(s),
                    cosine(s),
                    s.max_abs_error,
                    s.clipped,
                    s.zero_scale,
                    s.groups,
                    100.0 * s.bytes as f64 / l.original_bytes as f64
                );
            }
        }
        println!();
    }
    println!(
        "| Yöntem | Ortanca SQNR (dB) | En kötü katman | Toplam (KiB) | Küçülme |\n|:--|--:|:--|--:|--:|"
    );
    for name in &r.schemes {
        let t = r.total(name);
        let worst = t
            .worst
            .map_or("–".into(), |(n, d)| format!("{n} ({d:.1} dB)"));
        println!(
            "| {name} | {} | {worst} | {:.1} | {:.2}x |",
            t.median.map_or("–".into(), |d| format!("{d:.1}")),
            t.quantized as f64 / 1024.0,
            t.original as f64 / t.quantized as f64
        );
    }
    let kept: Vec<_> = r
        .layers
        .iter()
        .filter_map(|l| Some((&l.name, l.kept.as_ref()?)))
        .collect();
    if !kept.is_empty() {
        println!("\nNicemlenmeyen katmanlar ({}):", kept.len());
        kept.iter()
            .take(10)
            .for_each(|(n, why)| println!("- `{n}`: {why}"));
        if kept.len() > 10 {
            println!("- ve {} katman daha", kept.len() - 10);
        }
    }
    if !r.skipped.is_empty() {
        println!(
            "\nKayan noktalı olmadığı için atlanan tensör: {}",
            r.skipped.len()
        );
    }
}

fn bench() -> Result<()> {
    let bytes = model::encode(&synth::model(1, 2048))?;
    let m = model::parse(&bytes)?;
    let params: usize = m.tensors.values().map(|t| t.data.len()).sum();
    println!(
        "{:.1} milyon parametre, {} tensör\n",
        params as f64 / 1e6,
        m.tensors.len()
    );
    println!("| Yöntem | Süre (ms) | Milyon parametre/s |\n|:--|--:|--:|");
    for name in DEFAULT.split(',') {
        let s: Scheme = name.parse().map_err(anyhow::Error::msg)?;
        let mut best = f64::INFINITY;
        for _ in 0..5 {
            let t = Instant::now();
            std::hint::black_box(audit(&m, &[s]));
            best = best.min(t.elapsed().as_secs_f64());
        }
        println!(
            "| {name} | {:.1} | {:.0} |",
            best * 1e3,
            params as f64 / 1e6 / best
        );
    }
    Ok(())
}
