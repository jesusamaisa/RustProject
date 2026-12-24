//! Referans verinin özeti ve ondan türetilen alarm eşikleri.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::Rng;
use crate::stats::{entropy, psi};

/// Profil dosyasının biçimi. Alanlar değişirse artar.
pub const FORMAT: u32 = 1;
const BINS: usize = 10;
/// KS için saklanan en çok referans değeri.
const MAX_SAMPLE: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `edges`: onluk dilim sınırları. `sample`: KS için sıralı değerler.
    Numeric { edges: Vec<f64>, sample: Vec<f64> },
    /// Son kutu, referansta görülmeyen değerlere ayrılmıştır.
    Category { values: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    /// Referanstaki kutu sayıları.
    pub counts: Vec<u64>,
    pub entropy: f64,
    pub psi_limit: f64,
    pub entropy_limit: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub format: u32,
    /// Verinin kendi şema sürümü. Satırlarda `schema_version` kolonu varsa karşılaştırılır.
    pub schema_version: String,
    pub window: usize,
    /// Kayma yokken bir pencerenin alarm verme olasılığı için hedef.
    pub alpha: f64,
    pub columns: Vec<Column>,
}

/// Alarm üreten ölçüt sayısı: PSI, KS/ki-kare, entropi.
pub const DETECTORS: usize = 3;

impl Column {
    /// Kategori ya da sayı değerinin kutusu. Sayı değilse `None`.
    pub fn bin(&self, raw: &str) -> Option<(usize, f64)> {
        match &self.kind {
            Kind::Category { values } => {
                let i = values.binary_search_by(|v| v.as_str().cmp(raw));
                Some((i.unwrap_or(values.len()), 0.0))
            }
            Kind::Numeric { edges, .. } => {
                let x: f64 = raw.trim().parse().ok()?;
                Some((edges.partition_point(|e| *e < x), x))
            }
        }
    }
}

/// Satırları `names` sırasında verilen referanstan profil çıkarır.
pub struct Fit<'a> {
    pub schema_version: String,
    pub window: usize,
    pub alpha: f64,
    pub seed: u64,
    /// Sayısal görünse de kategori sayılacak kolonlar (ör. posta kodu).
    pub categorical: &'a [String],
}

impl Fit<'_> {
    pub fn run(&self, names: &[String], rows: &[Vec<String>]) -> Result<Profile> {
        ensure!(self.window >= 50, "pencere en az 50 satır olmalı");
        ensure!(
            self.alpha > 0.0 && self.alpha < 1.0,
            "alfa (0, 1) aralığında olmalı"
        );
        ensure!(
            rows.len() >= self.window * 2,
            "referans en az iki pencere ({} satır) içermeli, {} satır var",
            self.window * 2,
            rows.len()
        );
        for c in self.categorical {
            ensure!(names.contains(c), "`{c}` kolonu referansta yok");
        }
        let mut rng = Rng(self.seed);
        // Bonferroni: toplam alfa, kolon ve ölçüt sayısına bölünür.
        let tail = self.alpha / (names.len() * DETECTORS) as f64;
        let columns = names.iter().enumerate().map(|(i, name)| {
            let raw: Vec<&str> = rows.iter().map(|r| r[i].as_str()).collect();
            let forced = self.categorical.contains(name);
            self.column(name, &raw, forced, tail, &mut rng)
                .with_context(|| format!("`{name}` kolonu"))
        });
        Ok(Profile {
            format: FORMAT,
            schema_version: self.schema_version.clone(),
            window: self.window,
            alpha: self.alpha,
            columns: columns.collect::<Result<_>>()?,
        })
    }

    fn column(
        &self,
        name: &str,
        raw: &[&str],
        forced: bool,
        tail: f64,
        rng: &mut Rng,
    ) -> Result<Column> {
        let parsed: Vec<f64> = raw.iter().filter_map(|v| v.trim().parse().ok()).collect();
        let kind = if !forced && parsed.len() == raw.len() {
            ensure!(
                parsed.iter().all(|x| x.is_finite()),
                "referansta NaN ya da sonsuz değer var"
            );
            let mut sorted = parsed;
            sorted.sort_by(f64::total_cmp);
            let mut edges: Vec<f64> = (1..BINS).map(|q| sorted[sorted.len() * q / BINS]).collect();
            edges.dedup();
            let step = sorted.len().div_ceil(MAX_SAMPLE);
            let sample = sorted.into_iter().step_by(step).collect();
            Kind::Numeric { edges, sample }
        } else {
            // Sayıların arasına karışmış metin çoğunlukla bozuk veridir, kategori değil.
            if !forced && parsed.len() * 2 > raw.len() {
                bail!("değerlerin çoğu sayı ama hepsi değil; temizleyin ya da kategori ilan edin");
            }
            let mut values: Vec<String> = raw.iter().map(|v| (*v).to_string()).collect();
            values.sort_unstable();
            values.dedup();
            ensure!(
                values.len() <= 1000,
                "{} farklı değer: kategori için çok",
                values.len()
            );
            ensure!(
                !values.iter().any(String::is_empty),
                "referansta boş değer var"
            );
            Kind::Category { values }
        };
        let bins = match &kind {
            Kind::Numeric { edges, .. } => edges.len() + 1,
            Kind::Category { values } => values.len() + 1,
        };
        let mut col = Column {
            name: name.into(),
            kind,
            counts: vec![0; bins],
            entropy: 0.0,
            psi_limit: 0.0,
            entropy_limit: 0.0,
        };
        let of: Vec<usize> = raw.iter().filter_map(|v| Some(col.bin(v)?.0)).collect();
        of.iter().for_each(|&b| col.counts[b] += 1);
        col.entropy = entropy(&col.counts);
        (col.psi_limit, col.entropy_limit) = limits(&of, &col, self.window, tail, rng);
        Ok(col)
    }
}

/// Referanstan rastgele pencereler çekip ölçütlerin kayma yokken aldığı değerlerin
/// `1 - tail` niceliğini bulur: sabit "PSI > 0,2" kuralı pencere boyunu hesaba katmaz.
fn limits(of: &[usize], col: &Column, window: usize, tail: f64, rng: &mut Rng) -> (f64, f64) {
    // Kuyrukta en az 10 örnek kalsın.
    let draws = ((10.0 / tail) as usize).clamp(10_000, 100_000);
    let mut psis = Vec::with_capacity(draws);
    let mut deltas = Vec::with_capacity(draws);
    let mut counts = vec![0_u64; col.counts.len()];
    for _ in 0..draws {
        counts.fill(0);
        for _ in 0..window {
            counts[of[rng.below(of.len())]] += 1;
        }
        psis.push(psi(&col.counts, &counts));
        deltas.push((entropy(&counts) - col.entropy).abs());
    }
    let quantile = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[(((1.0 - tail) * draws as f64) as usize).min(draws - 1)]
    };
    (quantile(psis), quantile(deltas))
}

impl Profile {
    pub fn parse(json: &str) -> Result<Self> {
        #[derive(Deserialize)]
        struct Head {
            format: u32,
        }
        // Önce yalnızca biçim numarası: eski dosyada anlaşılır hata verilsin.
        let head: Head = serde_json::from_str(json).context("profil okunamadı")?;
        ensure!(
            head.format == FORMAT,
            "profil biçimi {}, bu sürüm {FORMAT} bekliyor; `fit` ile yeniden üretin",
            head.format
        );
        let p: Self = serde_json::from_str(json).context("profil okunamadı")?;
        ensure!(p.window > 0 && !p.columns.is_empty(), "profil boş");
        for c in &p.columns {
            let (bins, filled) = match &c.kind {
                Kind::Numeric { edges, sample } => (edges.len() + 1, !sample.is_empty()),
                Kind::Category { values } => (values.len() + 1, true),
            };
            ensure!(
                bins == c.counts.len() && filled,
                "`{}` kolonu tutarsız",
                c.name
            );
        }
        Ok(p)
    }

    /// Başlıktaki kolonların profildeki sıraya göre yerleri.
    pub fn locate(&self, header: &[String]) -> Result<Vec<usize>> {
        let mut at = BTreeMap::new();
        for (i, h) in header.iter().enumerate() {
            ensure!(
                at.insert(h.as_str(), i).is_none(),
                "`{h}` kolonu iki kez var"
            );
        }
        let missing: Vec<&str> = self
            .columns
            .iter()
            .map(|c| c.name.as_str())
            .filter(|n| !at.contains_key(n))
            .collect();
        ensure!(
            missing.is_empty(),
            "başlıkta eksik kolon: {}",
            missing.join(", ")
        );
        Ok(self.columns.iter().map(|c| at[c.name.as_str()]).collect())
    }
}
