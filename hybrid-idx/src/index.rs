//! Segmentlerden oluşan dizin: kurma, açma, arama.

use std::collections::HashSet;
use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fusion::{rrf, sort_hits};
use crate::segment::{self, Repair, Segment, StoredDoc, VERSION};
use crate::{bm25, hnsw, text};

const MANIFEST: &str = "manifest.json";
const RRF_K: f32 = 60.0;

#[derive(Debug, Clone, Deserialize)]
pub struct Doc {
    pub id: String,
    pub text: String,
    /// Verilmezse yerleşik n-gram gömmesi kullanılır. Ya tüm belgelerde ya hiçbirinde.
    #[serde(default)]
    pub vector: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Copy)]
pub struct IndexConfig {
    pub docs_per_segment: usize,
    pub hnsw: hnsw::Params,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            docs_per_segment: 10_000,
            hnsw: hnsw::Params::default(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    dim: usize,
    external_vectors: bool,
    m: usize,
    ef_construction: usize,
    seed: u64,
    segments: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Bm25,
    Dense,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Herhangi bir bozulmada hata verir.
    Strict,
    /// Kurtarılabileni kurtarır; yapılanlar [`Index::repairs`] içinde.
    Recover,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub score: f32,
}

pub struct Index {
    segments: Vec<Segment>,
    /// Segment başına ilk genel belge numarası.
    bases: Vec<u32>,
    corpus: bm25::Corpus,
    dim: usize,
    external: bool,
    pub repairs: Vec<(String, Repair)>,
}

/// Vektörü denetler ve birim uzunluğa getirir.
fn unit_vector(mut v: Vec<f32>, dim: usize, what: &str) -> Result<Vec<f32>> {
    if v.len() != dim {
        return Err(Error::Dimension {
            expected: dim,
            got: v.len(),
        });
    }
    let reason = if v.iter().any(|x| !x.is_finite()) {
        "NaN ya da sonsuz değer var"
    } else if !text::normalize(&mut v) {
        "sıfır vektörün yönü yok"
    } else {
        return Ok(v);
    };
    Err(Error::BadVector {
        what: what.into(),
        reason,
    })
}

/// Dizini `dir` içine yazar. Manifest en son yazılır: yarım kalan kurulum açılmaz.
pub fn build(dir: &Path, docs: Vec<Doc>, cfg: IndexConfig) -> Result<()> {
    assert!(cfg.docs_per_segment > 0);
    let first = docs.first().and_then(|d| d.vector.as_ref());
    let external = first.is_some();
    let dim = first.map_or(text::HASH_DIM, Vec::len);

    let mut seen = HashSet::new();
    let mut stored = Vec::with_capacity(docs.len());
    let mut vectors = Vec::with_capacity(docs.len() * dim);
    for Doc { id, text, vector } in docs {
        let reason = if !seen.insert(id.clone()) {
            Some("yinelenen kimlik")
        } else if vector.is_some() != external {
            Some("`vector` ya tüm belgelerde ya hiçbirinde olmalı")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(Error::BadDoc { id, reason });
        }
        match vector {
            Some(v) => vectors.extend(unit_vector(v, dim, &id)?),
            None => vectors.extend(text::embed(&text)),
        }
        stored.push(StoredDoc { id, text });
    }

    std::fs::create_dir_all(dir).map_err(Error::io(dir))?;
    let manifest_path = dir.join(MANIFEST);
    if manifest_path.exists() {
        std::fs::remove_file(&manifest_path).map_err(Error::io(&manifest_path))?;
    }
    let n = cfg.docs_per_segment;
    let segments = stored
        .par_chunks(n)
        .zip(vectors.par_chunks((n * dim).max(1)))
        .enumerate()
        .map(|(i, (d, v))| {
            let name = format!("seg-{i:04}.hyb");
            segment::write(&dir.join(&name), d, v, dim, cfg.hnsw)?;
            Ok(name)
        })
        .collect::<Result<Vec<_>>>()?;
    let manifest = Manifest {
        version: VERSION,
        dim,
        external_vectors: external,
        m: cfg.hnsw.m,
        ef_construction: cfg.hnsw.ef_construction,
        seed: cfg.hnsw.seed,
        segments,
    };
    let json = serde_json::to_vec_pretty(&manifest).expect("manifest JSON'a çevrilebilir");
    let tmp = dir.join("manifest.tmp");
    std::fs::write(&tmp, json).map_err(Error::io(&tmp))?;
    std::fs::rename(&tmp, &manifest_path).map_err(Error::io(&manifest_path))
}

impl Index {
    pub fn open(dir: &Path, mode: OpenMode) -> Result<Self> {
        let path = dir.join(MANIFEST);
        let raw = std::fs::read(&path).map_err(Error::io(&path))?;
        let m: Manifest =
            serde_json::from_slice(&raw).map_err(|source| Error::Manifest { path, source })?;
        if m.version != VERSION {
            return Err(Error::Version {
                found: m.version,
                expected: VERSION,
            });
        }
        let params = hnsw::Params {
            m: m.m.max(2),
            ef_construction: m.ef_construction,
            seed: m.seed,
        };
        let mut ix = Self {
            segments: vec![],
            bases: vec![],
            corpus: bm25::Corpus { docs: 0, tokens: 0 },
            dim: m.dim,
            external: m.external_vectors,
            repairs: vec![],
        };
        for name in m.segments {
            let path = dir.join(&name);
            let (seg, repairs) = match Segment::open(&path, params) {
                Err(Error::Io { .. }) if mode == OpenMode::Recover => {
                    (None, vec![Repair::SegmentLost])
                }
                r => r?,
            };
            if mode == OpenMode::Strict && !repairs.is_empty() {
                return Err(Error::Corrupt { path, repairs });
            }
            ix.repairs
                .extend(repairs.into_iter().map(|r| (name.clone(), r)));
            if let Some(seg) = seg {
                ix.bases.push(ix.corpus.docs as u32);
                ix.corpus.docs += seg.docs.len() as u64;
                let lens = seg.lexical().lens;
                ix.corpus.tokens += lens.iter().map(|l| u64::from(*l)).sum::<u64>();
                ix.segments.push(seg);
            }
        }
        Ok(ix)
    }

    pub fn len(&self) -> usize {
        self.corpus.docs as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn doc(&self, global: u32) -> &StoredDoc {
        let s = self.bases.partition_point(|b| *b <= global) - 1;
        &self.segments[s].docs[(global - self.bases[s]) as usize]
    }

    fn lexical(&self, query: &str, k: usize) -> Vec<(u32, f32)> {
        let views: Vec<_> = self.segments.iter().map(Segment::lexical).collect();
        let mut hits = Vec::new();
        bm25::score(&views, &self.corpus, query, |s, d, score| {
            hits.push((self.bases[s] + d, score));
        });
        sort_hits(&mut hits);
        hits.truncate(k);
        hits
    }

    fn dense(&self, q: &[f32], k: usize) -> Vec<(u32, f32)> {
        let ef = k.max(64);
        let mut hits = Vec::new();
        for (s, base) in self.segments.iter().zip(&self.bases) {
            let found = s.search_dense(q, k, ef);
            hits.extend(found.into_iter().map(|(d, x)| (base + d, x)));
        }
        sort_hits(&mut hits);
        hits.truncate(k);
        hits
    }

    /// `None`: sorguda harf/rakam yok, n-gram gömmesi tanımsız.
    fn query_vector(&self, query: &str, vector: Option<&[f32]>) -> Result<Option<Vec<f32>>> {
        match vector {
            Some(v) => unit_vector(v.to_vec(), self.dim, "sorgu").map(Some),
            None if self.external => Err(Error::NeedsVector),
            None => Ok(Some(text::embed(query)).filter(|v| v.iter().any(|x| *x != 0.0))),
        }
    }

    /// En iyi `k` belge. Hibrit kipte her listeden `max(5k, 50)` aday birleştirilir.
    pub fn search(
        &self,
        query: &str,
        vector: Option<&[f32]>,
        k: usize,
        mode: Mode,
    ) -> Result<Vec<Hit<'_>>> {
        let dense = |k| -> Result<_> {
            let q = self.query_vector(query, vector)?;
            Ok(q.map_or(vec![], |q| self.dense(&q, k)))
        };
        let hits = match mode {
            Mode::Bm25 => self.lexical(query, k),
            Mode::Dense => dense(k)?,
            Mode::Hybrid => {
                let pool = (5 * k).max(50);
                rrf(&[&self.lexical(query, pool), &dense(pool)?], RRF_K, k)
            }
        };
        let hit = |(global, score)| {
            let d = self.doc(global);
            Hit {
                id: &d.id,
                text: &d.text,
                score,
            }
        };
        Ok(hits.into_iter().map(hit).collect())
    }
}
