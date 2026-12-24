use std::path::Path;
use std::process::{Command, Output};

use drift_stream::monitor::{Monitor, Reason};
use drift_stream::profile::{Fit, Profile};
use drift_stream::synth::{self, Drift, Plan};

fn cli(dir: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_drift-stream"));
    c.current_dir(dir).args(args).output().unwrap()
}

fn profile(seed: u64) -> Profile {
    let fit = Fit {
        schema_version: "1".into(),
        window: 500,
        alpha: 0.01,
        seed,
        categorical: &[],
    };
    fit.run(&synth::names(), &synth::rows(seed, 10_000, None))
        .unwrap()
}

fn fields(r: &[String]) -> Vec<&[u8]> {
    r.iter().map(String::as_bytes).collect()
}

/// Alarm veren pencerelerin son satırları.
fn alarms(p: &Profile, rows: &[Vec<String>]) -> Vec<u64> {
    let mut m = Monitor::new(p, &synth::names(), 0.05).unwrap();
    let windows = rows.iter().filter_map(|r| m.push(&fields(r)).1);
    windows
        .filter(|w| w.drifted())
        .map(|w| w.rows_seen)
        .collect()
}

#[test]
fn demo_finds_the_injected_drift_and_bad_rows() {
    let dir = tempfile::tempdir().unwrap();
    let out = cli(dir.path(), &["demo"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let d = dir.path().join("demo");
    let report = std::fs::read_to_string(d.join("report.md")).unwrap();
    assert!(report.contains("Satır: 12000, karantina: 6"), "{report}");
    assert!(report.contains("| tutar |"), "{report}");
    let mut q = csv::Reader::from_path(d.join("quarantine.csv")).unwrap();
    let got: Vec<(String, String)> = q
        .records()
        .map(|r| r.map(|r| (r[0].into(), r[1].into())).unwrap())
        .collect();
    // Dosyada başlık 1. satırdır; 100. veri satırı (0 tabanlı) 102. satıra düşer.
    let want = [
        ("102", "not_finite"),
        ("202", "not_finite"),
        ("302", "not_a_number"),
        ("402", "empty"),
        ("502", "field_count"),
        ("602", "schema_version"),
    ];
    assert_eq!(got, want.map(|(l, r)| (l.to_string(), r.to_string())));
    // Kayma varsa betikler bunu çıkış kodundan anlayabilmeli.
    let args = [
        "run",
        "demo/stream.csv",
        "--profile",
        "demo/profile.json",
        "--fail-on-drift",
    ];
    assert_eq!(cli(dir.path(), &args).status.code(), Some(3));
}

#[test]
fn sudden_and_gradual_drift_are_detected_after_onset() {
    let p = profile(1);
    for ramp in [0, 5000] {
        let plan = Plan {
            drift: Drift::Mean(1.0),
            onset: 2000,
            ramp,
        };
        let a = alarms(&p, &synth::rows(2, 10_000, Some(&plan)));
        assert!(a.iter().filter(|&&r| r > 2000).count() > 5, "{a:?}");
    }
    let plan = Plan {
        drift: Drift::NewValue(0.05),
        onset: 0,
        ramp: 0,
    };
    assert_eq!(alarms(&p, &synth::rows(3, 500, Some(&plan))), [500]);
}

#[test]
fn false_alarm_rate_stays_near_its_target() {
    let n: usize = (0..4)
        .map(|s| alarms(&profile(10 + s), &synth::rows(50 + s, 250_000, None)).len())
        .sum();
    // 2000 pencere, hedef %1: beklenen en çok 20.
    assert!(n <= 40, "{n} yanlış alarm");
}

#[test]
fn fully_corrupt_stream_is_reported() {
    let p = profile(1);
    let mut m = Monitor::new(&p, &synth::names(), 0.05).unwrap();
    let mut row = synth::rows(1, 1, None).remove(0);
    row[0] = "NaN".into();
    let mut windows = Vec::new();
    for _ in 0..1000 {
        let (reason, w) = m.push(&fields(&row));
        assert_eq!(reason, Some(Reason::NotFinite));
        windows.extend(w);
    }
    assert_eq!(windows.len(), 2);
    assert!(windows.iter().all(|w| w.dirty && !w.drifted()));
}

#[test]
fn rejected_row_leaves_no_trace() {
    let p = profile(1);
    let good = synth::rows(4, 500, None);
    let run = |with_bad: bool| {
        let mut m = Monitor::new(&p, &synth::names(), 1.0).unwrap();
        let mut last = None;
        for r in &good {
            if with_bad {
                // İlk alanları geçerli, sonuncusu bozuk.
                let mut bad = fields(r);
                bad[4] = b"\xff";
                assert_eq!(m.push(&bad).0, Some(Reason::InvalidUtf8));
            }
            last = m.push(&fields(r)).1.or(last);
        }
        serde_json::to_string(&last.unwrap().scores).unwrap()
    };
    // 500 ret, aynı anda bir uyarı penceresi üretir; puanlar yine de değişmemeli.
    assert_eq!(run(false), run(true));
}

#[test]
fn schema_problems_are_explained() {
    let dir = tempfile::tempdir().unwrap();
    let p = serde_json::to_string(&profile(1)).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write("profile.json", &p);
    write("a.csv", "tutar,yas\n1,2\n");
    let err = |args: &[&str]| {
        let o = cli(dir.path(), args);
        assert_eq!(o.status.code(), Some(1));
        String::from_utf8(o.stderr).unwrap()
    };
    assert!(err(&["run", "a.csv"]).contains("eksik kolon: skor, kanal, ulke"));
    write("profile.json", "{\"format\": 99}");
    assert!(err(&["run", "a.csv"]).contains("profil biçimi 99"));
    write("ref.csv", &format!("x\n{}", "1\n2\nNaN\n".repeat(400)));
    assert!(err(&["fit", "ref.csv"]).contains("NaN ya da sonsuz"));
}

#[test]
fn column_order_does_not_matter() {
    let p = profile(1);
    let rows = synth::rows(8, 500, None);
    let score = |order: [usize; 5]| {
        let header: Vec<String> = order.iter().map(|&i| synth::names()[i].clone()).collect();
        let mut m = Monitor::new(&p, &header, 0.05).unwrap();
        let mut w = None;
        for r in &rows {
            let f: Vec<&[u8]> = order.iter().map(|&i| r[i].as_bytes()).collect();
            w = m.push(&f).1;
        }
        serde_json::to_string(&w.unwrap()).unwrap()
    };
    assert_eq!(score([0, 1, 2, 3, 4]), score([4, 2, 0, 1, 3]));
}
