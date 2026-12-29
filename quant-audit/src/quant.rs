//! Benzetilmiş nicemleme: değerler tam sayıya yuvarlanıp geri çevrilir.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Aynı ölçeği paylaşan değerler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    Tensor,
    /// İlk boyutun her dilimi (doğrusal katmanda satır, evrişimde süzgeç).
    Channel,
    /// Her satırda ardışık `n` değer.
    Group(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scheme {
    pub bits: u32,
    pub grain: Grain,
    /// Aralık sıfır etrafında bakışık değil; grup başına sıfır noktası saklanır.
    pub asymmetric: bool,
    /// Aralık, karesel hatayı en küçültecek kadar daraltılır; uç değerler kırpılır.
    pub mse: bool,
}

impl FromStr for Scheme {
    type Err = String;

    /// `int8-tensor`, `int4-g32-asym-mse` gibi.
    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("`{s}` anlaşılmadı; örnek: int8-channel, int4-g32-asym, int4-g32-mse");
        let mut parts = s.split('-');
        let bits = match parts.next() {
            Some("int8") => 8,
            Some("int4") => 4,
            _ => return Err(bad()),
        };
        let grain = match parts.next() {
            Some("tensor") => Grain::Tensor,
            Some("channel") => Grain::Channel,
            Some(g) => match g.strip_prefix('g').and_then(|n| n.parse().ok()) {
                Some(n) if n > 0 => Grain::Group(n),
                _ => return Err(bad()),
            },
            None => return Err(bad()),
        };
        let rest: Vec<&str> = parts.collect();
        let (asymmetric, mse) = match rest[..] {
            [] => (false, false),
            ["asym"] => (true, false),
            ["mse"] => (false, true),
            ["asym", "mse"] => (true, true),
            _ => return Err(bad()),
        };
        Ok(Self {
            bits,
            grain,
            asymmetric,
            mse,
        })
    }
}

impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "int{}-", self.bits)?;
        match self.grain {
            Grain::Tensor => f.write_str("tensor")?,
            Grain::Channel => f.write_str("channel")?,
            Grain::Group(n) => write!(f, "g{n}")?,
        }
        f.write_str(if self.asymmetric { "-asym" } else { "" })?;
        f.write_str(if self.mse { "-mse" } else { "" })
    }
}

/// Nicemlenmiş bir tensörün hatası ve boyutu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Sinyal/niceleme gürültüsü (dB). `None`: hata yok ya da tensör tümüyle sıfır.
    pub sqnr_db: Option<f64>,
    /// `None`: vektörlerden biri sıfır.
    pub cosine: Option<f64>,
    pub max_abs_error: f64,
    /// Temsil aralığının dışında kalıp uç değere çekilen eleman sayısı.
    pub clipped: usize,
    /// Ölçeği sıfır çıkan grup sayısı (tümü sıfır ya da ölçülemeyecek kadar küçük).
    pub zero_scale: usize,
    pub groups: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone, Copy)]
struct Params {
    scale: f32,
    zero: f32,
    low: f32,
    high: f32,
}

impl Params {
    /// `min`..`max` aralığını kapsayan ölçek. Taşan ya da sıfırlanan ölçek `None`.
    fn new(min: f32, max: f32, s: &Scheme) -> Option<Self> {
        let top = (1_i32 << (s.bits - 1)) as f32 - 1.0;
        let (scale, low) = if s.asymmetric {
            // f64: f32 uçlarında max - min taşardı.
            let span = f64::from(max) - f64::from(min);
            ((span / f64::from(2.0 * top + 1.0)) as f32, -top - 1.0)
        } else {
            // Bakışık aralık: -128 / -8 kullanılmaz.
            (max.max(-min) / top, -top)
        };
        if scale == 0.0 || !scale.is_finite() || scale.is_subnormal() {
            return None;
        }
        let zero = if s.asymmetric {
            (low - min / scale).round().clamp(low, top)
        } else {
            0.0
        };
        Some(Self {
            scale,
            zero,
            low,
            high: top,
        })
    }

    fn apply(&self, x: f32) -> (f32, bool) {
        let q = (x / self.scale).round() + self.zero;
        let c = q.clamp(self.low, self.high);
        // f32 uçlarında yuvarlanan ölçekle geri çarpım sonsuza taşabilir.
        let y = ((c - self.zero) * self.scale).clamp(f32::MIN, f32::MAX);
        (y, c != q)
    }

    fn squared_error(&self, values: &[f32]) -> f64 {
        values
            .iter()
            .map(|&x| f64::from(x - self.apply(x).0).powi(2))
            .sum()
    }
}

fn fit(values: &[f32], s: &Scheme) -> Option<Params> {
    // Sıfır her zaman aralıktadır ve tam temsil edilir.
    let (min, max) = values
        .iter()
        .fold((0.0_f32, 0.0_f32), |(a, b), &x| (a.min(x), b.max(x)));
    let full = Params::new(min, max, s)?;
    if !s.mse {
        return Some(full);
    }
    let mut best = (full.squared_error(values), full);
    for step in 1..=50 {
        let k = 1.0 - step as f32 * 0.01;
        if let Some(p) = Params::new(min * k, max * k, s) {
            let e = p.squared_error(values);
            if e < best.0 {
                best = (e, p);
            }
        }
    }
    Some(best.1)
}

/// `values`, `rows` eşit satırdan oluşur. Tüm değerler sonlu olmalıdır.
pub fn quantize(values: &[f32], rows: usize, s: &Scheme) -> (Vec<f32>, Stats) {
    let row = (values.len() / rows.max(1)).max(1);
    let chunks: Vec<&[f32]> = match s.grain {
        Grain::Tensor => values.chunks(values.len().max(1)).collect(),
        Grain::Channel => values.chunks(row).collect(),
        Grain::Group(n) => values.chunks(row).flat_map(|r| r.chunks(n)).collect(),
    };
    let mut out = Vec::with_capacity(values.len());
    let (mut clipped, mut zero_scale) = (0, 0);
    for g in &chunks {
        match fit(g, s) {
            Some(p) => out.extend(g.iter().map(|&x| {
                let (y, c) = p.apply(x);
                clipped += usize::from(c);
                y
            })),
            None => {
                // Sıfıra bölmek yerine grup sıfır sayılır ve raporda görünür.
                zero_scale += 1;
                out.resize(out.len() + g.len(), 0.0);
            }
        }
    }
    let bits: usize = chunks
        .iter()
        .map(|g| (g.len() * s.bits as usize).next_multiple_of(8))
        .sum();
    // Grup başına f32 ölçek, bakışımsızda bir de 1 baytlık sıfır noktası.
    let per_group = 4 + usize::from(s.asymmetric);
    let stats = Stats {
        clipped,
        zero_scale,
        groups: chunks.len(),
        bytes: bits / 8 + per_group * chunks.len(),
        ..compare(values, &out)
    };
    (out, stats)
}

/// İki tensörün farkı; boyut alanları sıfır kalır.
pub fn compare(a: &[f32], b: &[f32]) -> Stats {
    assert_eq!(a.len(), b.len());
    let (mut aa, mut bb, mut ab, mut ee, mut worst) = (0.0_f64, 0.0, 0.0, 0.0, 0.0_f64);
    for (&x, &y) in a.iter().zip(b) {
        let (x, y) = (f64::from(x), f64::from(y));
        aa += x * x;
        bb += y * y;
        ab += x * y;
        ee += (x - y) * (x - y);
        worst = worst.max((x - y).abs());
    }
    Stats {
        sqnr_db: (aa > 0.0 && ee > 0.0).then(|| 10.0 * (aa / ee).log10()),
        cosine: (aa > 0.0 && bb > 0.0).then(|| (ab / (aa.sqrt() * bb.sqrt())).clamp(-1.0, 1.0)),
        max_abs_error: worst,
        clipped: 0,
        zero_scale: 0,
        groups: 0,
        bytes: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheme(s: &str) -> Scheme {
        s.parse().unwrap()
    }

    fn ramp(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| 2.0 * i as f32 / (n - 1) as f32 - 1.0)
            .collect()
    }

    #[test]
    fn names_round_trip() {
        for n in [
            "int8-tensor",
            "int8-channel-asym",
            "int4-g32",
            "int4-g128-asym-mse",
        ] {
            assert_eq!(scheme(n).to_string(), n);
        }
        for n in [
            "int2-tensor",
            "int8",
            "int4-g0",
            "int4-g32-mse-asym",
            "int8-tensor-x",
        ] {
            assert!(n.parse::<Scheme>().is_err(), "{n}");
        }
    }

    #[test]
    fn uniform_noise_matches_theory() {
        // Düzgün dağılımda SQNR = 20·log10(adım sayısı).
        for (name, steps) in [("int8-tensor", 254.0_f64), ("int4-tensor", 14.0)] {
            let (_, s) = quantize(&ramp(100_001), 1, &scheme(name));
            let want = 20.0 * steps.log10();
            assert!(
                (s.sqnr_db.unwrap() - want).abs() < 0.1,
                "{name}: {s:?} / {want}"
            );
        }
    }

    #[test]
    fn error_is_at_most_half_a_step() {
        let v = ramp(999);
        let (_, s) = quantize(&v, 1, &scheme("int8-tensor"));
        assert!(s.max_abs_error <= 0.5 / 127.0 + 1e-6 && s.clipped == 0);
    }

    #[test]
    fn zero_and_tiny_groups_do_not_divide_by_zero() {
        let mut v = ramp(8);
        v.extend([0.0; 8]);
        v.extend([1e-44; 8]);
        for n in ["int4-g8", "int4-g8-asym", "int4-g8-asym-mse"] {
            let (out, s) = quantize(&v, 1, &scheme(n));
            assert_eq!(s.zero_scale, 2, "{n}");
            assert!(out.iter().all(|x| x.is_finite()) && out[8..].iter().all(|x| *x == 0.0));
        }
        let s = quantize(&[0.0; 4], 1, &scheme("int8-tensor")).1;
        assert_eq!((s.sqnr_db, s.cosine, s.max_abs_error), (None, None, 0.0));
    }

    #[test]
    fn extreme_values_do_not_overflow() {
        let v = [f32::MAX, f32::MIN, 0.0, 1.0];
        for n in ["int8-tensor", "int8-tensor-asym", "int4-tensor-mse"] {
            let (out, s) = quantize(&v, 1, &scheme(n));
            assert!(out.iter().all(|x| x.is_finite()), "{n}: {out:?} {s:?}");
        }
    }

    #[test]
    fn asymmetric_helps_one_sided_data() {
        let v: Vec<f32> = ramp(1000).iter().map(|x| x + 1.0).collect();
        let db = |n: &str| quantize(&v, 1, &scheme(n)).1.sqnr_db.unwrap();
        assert!(db("int8-tensor-asym") > db("int8-tensor") + 5.0);
    }

    #[test]
    fn mse_search_clips_outliers_and_never_hurts() {
        let mut v = ramp(255);
        v.push(4.0);
        let (plain, best) = (
            quantize(&v, 1, &scheme("int4-tensor")).1,
            quantize(&v, 1, &scheme("int4-tensor-mse")).1,
        );
        assert!(best.sqnr_db > plain.sqnr_db);
        assert!(plain.clipped == 0 && best.clipped > 0);
    }

    #[test]
    fn footprint_counts_scales_and_padding() {
        let v = ramp(2 * 33);
        // Satır başına 32'lik ve 1'lik grup: (16 + 1) bayt + 2 ölçek.
        assert_eq!(quantize(&v, 2, &scheme("int4-g32")).1.bytes, 2 * (17 + 8));
        assert_eq!(
            quantize(&v, 2, &scheme("int8-channel-asym")).1.bytes,
            2 * (33 + 5)
        );
    }
}
