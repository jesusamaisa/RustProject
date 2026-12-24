use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser};
use drift_stream::monitor::{Monitor, Reason, VERSION_COLUMN, Window};
use drift_stream::profile::{Fit, Profile};
use drift_stream::synth::{self, Drift, Plan};

#[derive(Parser)]
#[command(version, about = "CSV akışında veri kayması algılama")]
enum Cli {
    /// Referans CSV'den profil ve alarm eşikleri çıkarır.
    Fit {
        reference: PathBuf,
        #[arg(long, default_value = "profile.json")]
        out: PathBuf,
        #[command(flatten)]
        fit: FitArgs,
    },
    /// Akışı profile göre izler; `-` standart girdidir.
    Run {
        input: PathBuf,
        #[arg(long, default_value = "profile.json")]
        profile: PathBuf,
        #[arg(long, default_value = "quarantine.csv")]
        quarantine: PathBuf,
        /// Pencerelerin tüm puanları, satır başına bir JSON.
        #[arg(long)]
        jsonl: Option<PathBuf>,
        /// Bir pencerede kabul edilen en yüksek karantina payı.
        #[arg(long, default_value_t = 0.05)]
        max_quarantine: f64,
        /// Kayma ya da karantina uyarısında çıkış kodu 3 olur.
        #[arg(long)]
        fail_on_drift: bool,
    },
    /// Sentetik veri üretir, kayma ve bozuk satır ekler, tüm hattı çalıştırır.
    Demo {
        #[arg(long, default_value = "demo")]
        dir: PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Yanlış alarm oranını, algılama gecikmesini ve pencere süresini ölçer.
    Bench {
        #[arg(long, default_value_t = 100)]
        trials: usize,
    },
}

#[derive(Args)]
struct FitArgs {
    #[arg(long, default_value_t = 500)]
    window: usize,
    /// Kayma yokken bir pencerenin alarm verme olasılığı için hedef.
    #[arg(long, default_value_t = 0.01)]
    alpha: f64,
    #[arg(long, default_value = "1")]
    schema_version: String,
    /// Kategori sayılacak sayısal görünümlü kolonlar.
    #[arg(long, value_delimiter = ',')]
    categorical: Vec<String>,
    #[arg(long, default_value_t = 42)]
    seed: u64,
}

fn main() -> Result<ExitCode> {
    match Cli::parse() {
        Cli::Fit {
            reference,
            out,
            fit,
        } => {
            let p = fit_file(&reference, &fit)?;
            std::fs::write(&out, serde_json::to_string(&p)?)
                .with_context(|| format!("{} yazılamadı", out.display()))?;
            eprintln!(
                "{}: {} kolon, pencere {}",
                out.display(),
                p.columns.len(),
                p.window
            );
        }
        Cli::Run {
            input,
            profile,
            quarantine,
            jsonl,
            max_quarantine,
            fail_on_drift,
        } => {
            let profile = load(&profile)?;
            let source: Box<dyn Read> = if input.as_os_str() == "-" {
                Box::new(std::io::stdin().lock())
            } else {
                Box::new(open(&input)?)
            };
            let r = watch(
                &profile,
                source,
                &quarantine,
                jsonl.as_deref(),
                max_quarantine,
            )?;
            print!("{}", r.text);
            if fail_on_drift && r.alarm {
                return Ok(ExitCode::from(3));
            }
        }
        Cli::Demo { dir, seed } => demo(&dir, seed)?,
        Cli::Bench { trials } => {
            ensure!(trials > 0, "`--trials` sıfır olamaz");
            bench(trials)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn open(path: &Path) -> Result<File> {
    File::open(path).with_context(|| format!("{} açılamadı", path.display()))
}

fn load(path: &Path) -> Result<Profile> {
    let json =
        std::fs::read_to_string(path).with_context(|| format!("{} okunamadı", path.display()))?;
    Profile::parse(&json)
}

fn fit_file(reference: &Path, a: &FitArgs) -> Result<Profile> {
    let mut reader = csv::Reader::from_reader(open(reference)?);
    let header: Vec<String> = reader.headers()?.iter().map(String::from).collect();
    let keep: Vec<usize> = (0..header.len())
        .filter(|&i| header[i] != VERSION_COLUMN)
        .collect();
    let mut rows = Vec::new();
    // Referans temiz olmalıdır: bozuk satır atlanmaz, hata verilir.
    for r in reader.records() {
        let r = r?;
        rows.push(keep.iter().map(|&i| r[i].to_string()).collect());
    }
    let names: Vec<String> = keep.iter().map(|&i| header[i].clone()).collect();
    Fit {
        schema_version: a.schema_version.clone(),
        window: a.window,
        alpha: a.alpha,
        seed: a.seed,
        categorical: &a.categorical,
    }
    .run(&names, &rows)
}

struct Report {
    text: String,
    alarm: bool,
}

fn reason_name(r: Reason) -> String {
    let v = serde_json::to_value(r).expect("sabit ad");
    v.as_str().unwrap_or_default().to_string()
}

fn watch(
    profile: &Profile,
    source: impl Read,
    quarantine: &Path,
    jsonl: Option<&Path>,
    max_quarantine: f64,
) -> Result<Report> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(source);
    let header: Vec<String> = reader.headers()?.iter().map(String::from).collect();
    let mut monitor = Monitor::new(profile, &header, max_quarantine)?;
    let create = |p: &Path| File::create(p).with_context(|| format!("{} yazılamadı", p.display()));
    let mut bad = csv::Writer::from_writer(create(quarantine)?);
    bad.write_record(["line", "reason", "fields"])?;
    let mut log = jsonl.map(create).transpose()?.map(BufWriter::new);

    let mut windows: Vec<Window> = Vec::new();
    let mut reasons = std::collections::BTreeMap::<Reason, u64>::new();
    let mut rows = 0_u64;
    let mut record = csv::ByteRecord::new();
    while reader.read_byte_record(&mut record)? {
        rows += 1;
        let fields: Vec<&[u8]> = record.iter().collect();
        let (reason, window) = monitor.push(&fields);
        if let Some(r) = reason {
            *reasons.entry(r).or_default() += 1;
            let line = record.position().map_or(0, csv::Position::line).to_string();
            let text: Vec<_> = fields.iter().map(|f| String::from_utf8_lossy(f)).collect();
            bad.write_record([line, reason_name(r), serde_json::to_string(&text)?])?;
        }
        if let Some(w) = window {
            if let Some(f) = &mut log {
                writeln!(f, "{}", serde_json::to_string(&w)?)?;
            }
            windows.push(w);
        }
    }
    bad.flush()?;
    if let Some(f) = &mut log {
        f.flush()?;
    }

    let alarm = windows.iter().any(|w| w.drifted() || w.dirty);
    let total: u64 = reasons.values().sum();
    let (left, _) = monitor.leftover();
    let mut s = String::from("# Kayma raporu\n\n");
    let drifted = windows.iter().filter(|w| w.drifted()).count();
    let _ = writeln!(
        s,
        "- Satır: {rows}, karantina: {total}\n- Pencere: {} ({} satırlık), kayma alarmı: {drifted}",
        windows.len(),
        profile.window
    );
    let _ = writeln!(
        s,
        "- Değerlendirilmeyen son satırlar: {left} (pencere dolmadı)"
    );
    for (r, n) in &reasons {
        let _ = writeln!(s, "- Karantina nedeni `{}`: {n}", reason_name(*r));
    }
    if !alarm {
        s.push_str("\nAlarm yok.\n");
        return Ok(Report { text: s, alarm });
    }
    s.push_str(
        "\n| Pencere | Son satır | Karantina | Kolon | PSI | p değeri | Entropi farkı | Alarm |\n",
    );
    s.push_str("|--:|--:|--:|:--|--:|--:|--:|:--|\n");
    for w in &windows {
        let head = format!("| {} | {} | {}", w.index, w.rows_seen, w.quarantined);
        if w.dirty {
            let _ = writeln!(s, "{head} | – | – | – | – | karantina |");
        }
        for c in w.scores.iter().filter(|c| !c.alarms.is_empty()) {
            let _ = writeln!(
                s,
                "{head} | {} | {:.3} | {:.1e} | {:.3} | {} |",
                c.column,
                c.psi,
                c.p_value,
                c.entropy_delta,
                c.alarms.join(", ")
            );
        }
    }
    Ok(Report { text: s, alarm })
}

fn demo(dir: &Path, seed: u64) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let write = |name: &str, rows: &[Vec<String>]| -> Result<PathBuf> {
        let path = dir.join(name);
        let mut w = csv::WriterBuilder::new().flexible(true).from_path(&path)?;
        w.write_record(synth::COLUMNS.iter().chain([&VERSION_COLUMN]))?;
        for r in rows {
            w.write_record(r)?;
        }
        w.flush()?;
        Ok(path)
    };
    let versioned = |mut rows: Vec<Vec<String>>| {
        rows.iter_mut().for_each(|r| r.push("1".into()));
        rows
    };
    let reference = write("reference.csv", &versioned(synth::rows(seed, 20_000, None)))?;
    // Kayma 5000. satırda başlar, 5000 satır içinde bir standart sapmaya çıkar.
    let plan = Plan {
        drift: Drift::Mean(1.0),
        onset: 5000,
        ramp: 5000,
    };
    let mut rows = versioned(synth::rows(seed + 1, 12_000, Some(&plan)));
    rows[100][0] = "NaN".into();
    rows[200][0] = "inf".into();
    rows[300][1] = "kırk".into();
    rows[400][3] = String::new();
    rows[500].truncate(3);
    rows[600][5] = "2".into();
    let stream = write("stream.csv", &rows)?;

    let args = FitArgs {
        window: 500,
        alpha: 0.01,
        schema_version: "1".into(),
        categorical: Vec::new(),
        seed,
    };
    let profile = fit_file(&reference, &args)?;
    let path = dir.join("profile.json");
    std::fs::write(&path, serde_json::to_string(&profile)?)?;
    let quarantine = dir.join("quarantine.csv");
    let windows = dir.join("windows.jsonl");
    let r = watch(
        &load(&path)?,
        open(&stream)?,
        &quarantine,
        Some(&windows),
        0.05,
    )?;
    std::fs::write(dir.join("report.md"), &r.text)?;
    print!("{}", r.text);
    Ok(())
}

fn fit_synth(seed: u64, window: usize) -> Result<Profile> {
    Fit {
        schema_version: "1".into(),
        window,
        alpha: 0.01,
        seed,
        categorical: &[],
    }
    .run(&synth::names(), &synth::rows(seed, 20_000, None))
}

fn push_all(m: &mut Monitor, rows: &[Vec<String>]) -> Vec<Window> {
    let mut out = Vec::new();
    for r in rows {
        let f: Vec<&[u8]> = r.iter().map(String::as_bytes).collect();
        out.extend(m.push(&f).1);
    }
    out
}

fn bench(trials: usize) -> Result<()> {
    const WINDOW: usize = 500;
    // Her deneme kendi referansını kullanır: sonuç tek bir şanslı referansa bağlı kalmasın.
    let profiles: Vec<Profile> = (0..10)
        .map(|i| fit_synth(1000 + i, WINDOW))
        .collect::<Result<_>>()?;

    println!("Yanlış alarm: kayma yok, pencere {WINDOW}, hedef pencere başına %1\n");
    let mut windows = Vec::new();
    for (i, p) in profiles.iter().enumerate() {
        let mut m = Monitor::new(p, &synth::names(), 1.0)?;
        let rows = synth::rows(5000 + i as u64, WINDOW * 500, None);
        windows.extend(push_all(&mut m, &rows));
    }
    println!("| Kural | Alarm veren pencere | Oran |\n|:--|--:|--:|");
    let share = |name: &str, f: &dyn Fn(&Window) -> bool| {
        let n = windows.iter().filter(|w| f(w)).count();
        let pct = 100.0 * n as f64 / windows.len() as f64;
        println!("| {name} | {n}/{} | %{pct:.2} |", windows.len());
    };
    let by = |d: &'static str| move |w: &Window| w.scores.iter().any(|s| s.alarms.contains(&d));
    share("PSI (kalibre eşik)", &by("psi"));
    share("KS / ki-kare", &by("test"));
    share("Entropi (kalibre eşik)", &by("entropy"));
    share("Üçü birlikte", &|w| w.drifted());
    share("Sabit PSI > 0,1", &|w| w.scores.iter().any(|s| s.psi > 0.1));
    share("Sabit PSI > 0,2", &|w| w.scores.iter().any(|s| s.psi > 0.2));

    println!("\nAlgılama gecikmesi: {trials} deneme, kayma sonrası 20.000 satır izlendi\n");
    println!(
        "| Kayma | Tür | Algılanan | Ortanca (satır) | p95 (satır) | İlk alarm: PSI / test / entropi | Sabit PSI > 0,2 ile algılanan |"
    );
    println!("|:--|:--|--:|--:|--:|:--|--:|");
    for (name, drift, ramp) in [
        ("Ortalama +0,1σ", Drift::Mean(0.1), 0),
        ("Ortalama +0,25σ", Drift::Mean(0.25), 0),
        ("Ortalama +0,5σ", Drift::Mean(0.5), 0),
        ("Ortalama +1σ", Drift::Mean(1.0), 0),
        ("Ortalama +1σ", Drift::Mean(1.0), 10_000),
        ("Yayılım ×1,3", Drift::Spread(1.3), 0),
        ("Kanal payı 10 puan", Drift::Mix(0.1), 0),
        ("Kanal payı 10 puan", Drift::Mix(0.1), 10_000),
        ("Yeni kanal, pay %2", Drift::NewValue(0.02), 0),
    ] {
        let mut delays = Vec::new();
        let mut first = [0; 3];
        let mut fixed = 0;
        for t in 0..trials {
            // Başlangıç pencere sınırına denk gelmesin.
            let onset = 1000 + t * 37 % WINDOW;
            let plan = Plan { drift, onset, ramp };
            let rows = synth::rows(9000 + t as u64, onset + 20_000, Some(&plan));
            let p = &profiles[t % profiles.len()];
            let mut m = Monitor::new(p, &synth::names(), 1.0)?;
            let after: Vec<Window> = push_all(&mut m, &rows)
                .into_iter()
                .filter(|w| w.rows_seen > onset as u64)
                .collect();
            let of = |w: &Window| {
                let mut s = w.scores.iter();
                s.find(|s| s.column == drift.column())
                    .cloned()
                    .expect("kolon var")
            };
            if let Some(w) = after.iter().find(|w| !of(w).alarms.is_empty()) {
                delays.push(w.rows_seen - onset as u64);
                for (i, d) in ["psi", "test", "entropy"].iter().enumerate() {
                    first[i] += usize::from(of(w).alarms.contains(d));
                }
            }
            fixed += usize::from(after.iter().any(|w| of(w).psi > 0.2));
        }
        delays.sort_unstable();
        let at = |q: usize| match delays.len() {
            0 => "–".to_string(),
            n => delays[(n * q).div_ceil(100).max(1) - 1].to_string(),
        };
        let kind = if ramp == 0 {
            "ani"
        } else {
            "10.000 satırda kademeli"
        };
        println!(
            "| {name} | {kind} | {}/{trials} | {} | {} | {} / {} / {} | {fixed}/{trials} |",
            delays.len(),
            at(50),
            at(95),
            first[0],
            first[1],
            first[2]
        );
    }

    println!("\nİşlem süresi: 5 kolon, tek iş parçacığı, bellekteki satırlar\n");
    println!("| Pencere | Pencere başına (ms) | Satır/s |\n|--:|--:|--:|");
    for window in [500, 2000, 10_000] {
        let p = fit_synth(1, window)?;
        let rows = synth::rows(2, 200_000, None);
        let mut m = Monitor::new(&p, &synth::names(), 1.0)?;
        let t = Instant::now();
        let n = push_all(&mut m, &rows).len();
        let s = t.elapsed().as_secs_f64();
        println!(
            "| {window} | {:.3} | {:.0} |",
            s * 1e3 / n as f64,
            rows.len() as f64 / s
        );
    }
    Ok(())
}
