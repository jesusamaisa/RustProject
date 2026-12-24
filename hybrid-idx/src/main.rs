use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use hybrid_idx::eval::{mrr_at, ndcg_at, percentile, recall_at};
use hybrid_idx::hnsw::{self, Graph, Params, Vectors};
use hybrid_idx::{Doc, Index, IndexConfig, Mode, OpenMode, index, uniform};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const CORPUS: &str = include_str!("../data/corpus.jsonl");
const QUERIES: &str = include_str!("../data/queries.jsonl");

#[derive(Parser)]
#[command(version, about = "Hibrit (BM25 + HNSW + RRF) arama motoru")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Bm25,
    Dense,
    Hybrid,
}

impl From<ModeArg> for Mode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Bm25 => Self::Bm25,
            ModeArg::Dense => Self::Dense,
            ModeArg::Hybrid => Self::Hybrid,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// JSONL belgelerden (`id`, `text`, isteğe bağlı `vector`) dizin kurar.
    Index {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 10_000)]
        docs_per_segment: usize,
    },
    /// Dizinde arar.
    Search {
        #[arg(long)]
        index: PathBuf,
        query: String,
        #[arg(short, default_value_t = 10)]
        k: usize,
        #[arg(long, value_enum, default_value = "hybrid")]
        mode: ModeArg,
        /// Bozuk bölümleri onararak aç (onarımlar stderr'e yazılır).
        #[arg(long)]
        recover: bool,
        /// Dış vektörlü dizinler için JSON dizisi olarak sorgu vektörü.
        #[arg(long)]
        vector: Option<String>,
    },
    /// CRC ve yapı denetimi yapar; bozulma varsa hata koduyla çıkar.
    Verify { index: PathBuf },
    /// Gömülü derlemde kalite, sentetik veride gecikme ve HNSW geri çağırması ölçer.
    Bench {
        #[arg(long, default_value_t = 20_000)]
        docs: usize,
        #[arg(long, default_value_t = 1_000)]
        queries: usize,
    },
}

#[derive(Deserialize)]
struct Judged {
    query: String,
    relevant: Vec<String>,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Index {
            input,
            out,
            docs_per_segment,
        } => {
            ensure!(docs_per_segment > 0, "`--docs-per-segment` sıfır olamaz");
            let file = std::fs::File::open(&input)
                .with_context(|| format!("{} açılamadı", input.display()))?;
            let docs: Vec<Doc> = jsonl(std::io::BufReader::new(file))?;
            let n = docs.len();
            let t = Instant::now();
            let cfg = IndexConfig {
                docs_per_segment,
                ..Default::default()
            };
            index::build(&out, docs, cfg)?;
            println!("{n} belge, {:.2} sn", t.elapsed().as_secs_f64());
            Ok(())
        }
        Command::Search {
            index,
            query,
            k,
            mode,
            recover,
            vector,
        } => {
            let open = if recover {
                OpenMode::Recover
            } else {
                OpenMode::Strict
            };
            let ix = Index::open(&index, open)?;
            for (seg, r) in &ix.repairs {
                eprintln!("uyarı: {seg}: {r:?}");
            }
            let vector: Option<Vec<f32>> = vector
                .map(|v| serde_json::from_str(&v))
                .transpose()
                .context("`--vector` bir JSON sayı dizisi olmalı")?;
            for (i, h) in ix
                .search(&query, vector.as_deref(), k, mode.into())?
                .iter()
                .enumerate()
            {
                println!("{:>2}. {:.4}  {}  {}", i + 1, h.score, h.id, h.text);
            }
            Ok(())
        }
        Command::Verify { index } => {
            let ix = Index::open(&index, OpenMode::Strict)?;
            println!("sağlam: {} belge", ix.len());
            Ok(())
        }
        Command::Bench { docs, queries } => {
            ensure!(
                docs > 0 && queries > 0,
                "belge ve sorgu sayısı sıfır olamaz"
            );
            quality()?;
            latency(docs, queries)?;
            hnsw_recall(docs, queries.min(500));
            Ok(())
        }
    }
}

fn jsonl<T: DeserializeOwned>(r: impl BufRead) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for (i, line) in r.lines().enumerate() {
        let line = line?;
        if !line.trim().is_empty() {
            let v = serde_json::from_str(&line).with_context(|| format!("satır {}", i + 1))?;
            out.push(v);
        }
    }
    Ok(out)
}

const MODES: [(&str, Mode); 3] = [
    ("BM25", Mode::Bm25),
    ("Yoğun", Mode::Dense),
    ("Hibrit (RRF)", Mode::Hybrid),
];

fn quality() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let docs: Vec<Doc> = jsonl(CORPUS.as_bytes())?;
    let judged: Vec<Judged> = jsonl(QUERIES.as_bytes())?;
    println!(
        "### Sıralama kalitesi ({} belge, {} etiketli sorgu)\n",
        docs.len(),
        judged.len()
    );
    index::build(dir.path(), docs, IndexConfig::default())?;
    let ix = Index::open(dir.path(), OpenMode::Strict)?;
    println!("| Yöntem | Recall@1 | Recall@5 | MRR@10 | nDCG@10 |");
    println!("|:--|--:|--:|--:|--:|");
    for (name, mode) in MODES {
        let mut sum = [0.0; 4];
        for q in &judged {
            let hits = ix.search(&q.query, None, 10, mode)?;
            let ids: Vec<&str> = hits.iter().map(|h| h.id).collect();
            sum[0] += recall_at(&ids, &q.relevant, 1);
            sum[1] += recall_at(&ids, &q.relevant, 5);
            sum[2] += mrr_at(&ids, &q.relevant, 10);
            sum[3] += ndcg_at(&ids, &q.relevant, 10);
        }
        let [r1, r5, mrr, ndcg] = sum.map(|s| s / judged.len() as f64);
        println!("| {name} | {r1:.3} | {r5:.3} | {mrr:.3} | {ndcg:.3} |");
    }
    Ok(())
}

/// Zipf dağılımlı sözlükten tohumlu sözcük üreteci.
struct Words {
    vocab: Vec<String>,
    rng: u64,
}

impl Words {
    fn new(seed: u64) -> Self {
        const SYL: [&str; 20] = [
            "ka", "le", "mi", "ru", "to", "sa", "de", "bi", "yo", "nu", "çe", "gı", "pa", "şe",
            "lü", "ha", "zi", "vo", "er", "an",
        ];
        let mut rng = seed;
        let vocab = (0..20_000)
            .map(|_| {
                let n = 2 + (uniform(&mut rng) * 4.0) as usize;
                (0..n)
                    .map(|_| SYL[(uniform(&mut rng) * SYL.len() as f64) as usize])
                    .collect()
            })
            .collect();
        Self { vocab, rng }
    }

    fn text(&mut self, n: usize) -> String {
        let max = (self.vocab.len() as f64).ln();
        let words: Vec<&str> = (0..n)
            .map(|_| {
                // Log-düzgün sıra ≈ Zipf(1)
                let rank = (uniform(&mut self.rng) * max).exp() as usize - 1;
                self.vocab[rank.min(self.vocab.len() - 1)].as_str()
            })
            .collect();
        words.join(" ")
    }
}

fn dir_size(dir: &Path) -> Result<u64> {
    let mut n = 0;
    for e in std::fs::read_dir(dir)? {
        n += e?.metadata()?.len();
    }
    Ok(n)
}

fn latency(n: usize, queries: usize) -> Result<()> {
    let mut words = Words::new(7);
    let mut raw = 0;
    let docs: Vec<Doc> = (0..n)
        .map(|i| {
            let text = words.text(30);
            raw += text.len();
            Doc {
                id: i.to_string(),
                text,
                vector: None,
            }
        })
        .collect();
    let dir = tempfile::tempdir()?;
    let t = Instant::now();
    index::build(dir.path(), docs, IndexConfig::default())?;
    let build = t.elapsed();
    let t = Instant::now();
    let ix = Index::open(dir.path(), OpenMode::Strict)?;
    println!(
        "\n### Gecikme ({n} sentetik belge, {queries} sorgu, 3 sözcük, k=10)\n\n\
         Kurulum {:.1} sn, açılış (CRC dahil) {:.0} ms, ham metin {:.1} MiB, dizin {:.1} MiB\n",
        build.as_secs_f64(),
        t.elapsed().as_secs_f64() * 1e3,
        raw as f64 / f64::from(1 << 20),
        dir_size(dir.path())? as f64 / f64::from(1 << 20)
    );
    let qs: Vec<String> = (0..queries).map(|_| words.text(3)).collect();
    println!("| Yöntem | p50 (ms) | p95 (ms) | p99 (ms) |");
    println!("|:--|--:|--:|--:|");
    for (name, mode) in MODES {
        let mut ms = Vec::with_capacity(queries);
        for q in &qs {
            let t = Instant::now();
            std::hint::black_box(ix.search(q, None, 10, mode)?);
            ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
        ms.sort_by(f64::total_cmp);
        println!(
            "| {name} | {:.3} | {:.3} | {:.3} |",
            percentile(&ms, 50),
            percentile(&ms, 95),
            percentile(&ms, 99)
        );
    }
    Ok(())
}

fn hnsw_recall(n: usize, queries: usize) {
    const DIM: usize = 128;
    let data = hnsw::clustered(n + queries, DIM, 100, 11);
    let (base, qs) = data.split_at(n * DIM);
    let v = Vectors {
        data: base,
        dim: DIM,
    };
    let qs: Vec<&[f32]> = qs.as_chunks::<DIM>().0.iter().map(|q| &q[..]).collect();
    let t = Instant::now();
    let raw = hnsw::build(v, Params::default());
    let build = t.elapsed().as_secs_f64();
    let g = Graph::parse_trusted(&raw, n);
    let t = Instant::now();
    let truth: Vec<Vec<u32>> = qs
        .iter()
        .map(|q| hnsw::exact(v, q, 10).iter().map(|h| h.0).collect())
        .collect();
    let exact_ms = t.elapsed().as_secs_f64() * 1e3 / qs.len() as f64;
    println!(
        "\n### HNSW doğruluk/hız ({n} kümelenmiş vektör, {DIM} boyut, {} sorgu)\n\n\
         Kurulum {build:.1} sn (tek iş parçacığı); kaba kuvvet {exact_ms:.3} ms/sorgu\n",
        qs.len()
    );
    println!("| ef | Recall@10 | ms/sorgu | Kaba kuvvete göre |");
    println!("|--:|--:|--:|--:|");
    for ef in [10, 32, 64, 128, 256] {
        let t = Instant::now();
        let found: Vec<_> = qs.iter().map(|q| g.search(v, q, 10, ef)).collect();
        let ms = t.elapsed().as_secs_f64() * 1e3 / qs.len() as f64;
        let hit: usize = found
            .iter()
            .zip(&truth)
            .map(|(f, t)| f.iter().filter(|h| t.contains(&h.0)).count())
            .sum();
        let wanted: usize = truth.iter().map(Vec::len).sum();
        println!(
            "| {ef} | {:.3} | {ms:.3} | {:.0}x |",
            hit as f64 / wanted as f64,
            exact_ms / ms
        );
    }
}
