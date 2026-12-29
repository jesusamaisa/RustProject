//! Katman katman denetim, iki modelin eşleştirilmesi ve taban çizgisi karşılaştırması.

use std::collections::BTreeMap;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::model::{Model, Tensor};
use crate::quant::{Scheme, Stats, compare, quantize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub shape: Vec<usize>,
    pub original_bytes: usize,
    /// Yöntem adına göre sonuçlar. Boşsa `kept` nedeni yazar.
    pub results: BTreeMap<String, Stats>,
    /// Katmanın neden nicemlenmediği.
    pub kept: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub schemes: Vec<String>,
    pub layers: Vec<Layer>,
    /// Kayan noktalı olmadığı için denetlenmeyen tensörler.
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Total {
    pub original: usize,
    /// Nicemlenmeyen katmanlar özgün boyutuyla sayılır.
    pub quantized: usize,
    pub worst: Option<(String, f64)>,
    /// Nicemlenen katmanların SQNR ortancası.
    pub median: Option<f64>,
}

pub fn audit(model: &Model, schemes: &[Scheme]) -> Report {
    let one = |(name, t): (&String, &Tensor)| {
        let bad = t.non_finite();
        let kept = if bad > 0 {
            Some(format!("{bad} NaN/sonsuz değer var"))
        } else if t.data.is_empty() {
            Some("boş tensör".into())
        } else if t.shape.len() < 2 {
            Some("tek boyutlu (bias/norm)".into())
        } else {
            None
        };
        let mut results = BTreeMap::new();
        if kept.is_none() {
            for s in schemes {
                results.insert(s.to_string(), quantize(&t.data, t.shape[0], s).1);
            }
        }
        Layer {
            name: name.clone(),
            shape: t.shape.clone(),
            original_bytes: t.bytes,
            results,
            kept,
        }
    };
    let tensors: Vec<_> = model.tensors.iter().collect();
    Report {
        schemes: schemes.iter().map(ToString::to_string).collect(),
        layers: tensors.into_par_iter().map(one).collect(),
        skipped: model.skipped.clone(),
    }
}

impl Report {
    pub fn total(&self, scheme: &str) -> Total {
        let mut dbs: Vec<(f64, &str)> = Vec::new();
        let (mut original, mut quantized) = (0, 0);
        for l in &self.layers {
            original += l.original_bytes;
            let s = l.results.get(scheme);
            quantized += s.map_or(l.original_bytes, |s| s.bytes);
            dbs.extend(s.and_then(|s| s.sqnr_db).map(|d| (d, l.name.as_str())));
        }
        dbs.sort_by(|a, b| a.0.total_cmp(&b.0));
        Total {
            original,
            quantized,
            worst: dbs.first().map(|(d, n)| ((*n).to_string(), *d)),
            median: dbs.get(dbs.len() / 2).map(|d| d.0),
        }
    }

    /// Taban çizgisine göre kötüleşmeler. Boşsa regresyon yoktur.
    pub fn regressions(&self, base: &Self, max_drop_db: f64) -> Vec<String> {
        let mut out = Vec::new();
        let now: BTreeMap<_, _> = self.layers.iter().map(|l| (&l.name, l)).collect();
        for old in &base.layers {
            let Some(new) = now.get(&old.name) else {
                out.push(format!("`{}`: katman artık yok", old.name));
                continue;
            };
            for (scheme, a) in &old.results {
                let Some(b) = new.results.get(scheme) else {
                    let why = new.kept.as_deref().unwrap_or("yöntem çalıştırılmadı");
                    out.push(format!("`{}` {scheme}: ölçülemedi ({why})", old.name));
                    continue;
                };
                // `None` hatasız demektir: sonsuz SQNR gibi davranır.
                let (x, y) = (
                    a.sqnr_db.unwrap_or(f64::INFINITY),
                    b.sqnr_db.unwrap_or(f64::INFINITY),
                );
                if y < x - max_drop_db {
                    out.push(format!("`{}` {scheme}: SQNR {x:.2} → {y:.2} dB", old.name));
                }
                if b.bytes > a.bytes {
                    out.push(format!(
                        "`{}` {scheme}: {} → {} bayt",
                        old.name, a.bytes, b.bytes
                    ));
                }
            }
        }
        out
    }
}

/// İki model dosyasının tensör eşleşmesi.
#[derive(Debug, Default, PartialEq)]
pub struct Match {
    pub same: Vec<(String, Stats)>,
    /// Yalnızca ilk dosyada; biliniyorsa ikincideki olası karşılığı.
    pub missing: Vec<(String, Option<String>)>,
    /// Yalnızca ikinci dosyada.
    pub extra: Vec<String>,
    pub shape: Vec<(String, Vec<usize>, Vec<usize>)>,
    pub non_finite: Vec<String>,
}

impl Match {
    pub fn is_complete(&self) -> bool {
        let Self {
            same: _,
            missing,
            extra,
            shape,
            non_finite,
        } = self;
        missing.is_empty() && extra.is_empty() && shape.is_empty() && non_finite.is_empty()
    }
}

/// `model.layers.0.weight` ile `layers.0.weight` gibi adların ortak son parçaları.
fn common_tail(a: &str, b: &str) -> usize {
    a.rsplit('.')
        .zip(b.rsplit('.'))
        .take_while(|(x, y)| x == y)
        .count()
}

pub fn match_models(a: &Model, b: &Model) -> Match {
    let mut m = Match::default();
    let extra: Vec<&String> = b
        .tensors
        .keys()
        .filter(|n| !a.tensors.contains_key(*n))
        .collect();
    for (name, x) in &a.tensors {
        let Some(y) = b.tensors.get(name) else {
            // Aynı biçimli ve adının sonu en uzun tutan aday; eşitlikte öneri yok.
            let score = |n: &str| common_tail(name, n);
            let fits = extra.iter().filter(|n| b.tensors[**n].shape == x.shape);
            let best = fits.clone().map(|n| score(n)).max().filter(|s| *s >= 2);
            let mut top = fits.filter(|n| Some(score(n)) == best);
            let hint = match (top.next(), top.next()) {
                (Some(n), None) => Some((*n).clone()),
                _ => None,
            };
            m.missing.push((name.clone(), hint));
            continue;
        };
        if x.shape != y.shape {
            m.shape
                .push((name.clone(), x.shape.clone(), y.shape.clone()));
        } else if x.non_finite() + y.non_finite() > 0 {
            m.non_finite.push(name.clone());
        } else {
            m.same.push((name.clone(), compare(&x.data, &y.data)));
        }
    }
    m.extra = extra.into_iter().cloned().collect();
    m
}
