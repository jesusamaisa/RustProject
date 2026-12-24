//! Kayma enjekte edilebilen sentetik sipariş verisi.

use crate::Rng;

pub const COLUMNS: [&str; 5] = ["tutar", "yas", "skor", "kanal", "ulke"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drift {
    /// `tutar`ın logaritması bu kadar standart sapma kayar.
    Mean(f64),
    /// `tutar`ın logaritmasının yayılımı bu katsayıyla çarpılır.
    Spread(f64),
    /// `kanal`da bu kadar pay "web"den "mobil"e geçer.
    Mix(f64),
    /// `kanal`da referansta olmayan bir değer bu payla görünür.
    NewValue(f64),
}

impl Drift {
    pub fn column(self) -> &'static str {
        match self {
            Self::Mean(_) | Self::Spread(_) => "tutar",
            Self::Mix(_) | Self::NewValue(_) => "kanal",
        }
    }
}

/// Kaymanın zamanı: `onset` satırında başlar, `ramp` satır içinde tam güce ulaşır.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub drift: Drift,
    pub onset: usize,
    /// 0: ani kayma.
    pub ramp: usize,
}

impl Plan {
    fn strength(&self, row: usize) -> f64 {
        match (row < self.onset, self.ramp) {
            (true, _) => 0.0,
            (false, 0) => 1.0,
            (false, ramp) => ((row - self.onset + 1) as f64 / ramp as f64).min(1.0),
        }
    }
}

fn pick(rng: &mut Rng, options: &[(&'static str, f64)]) -> &'static str {
    let mut u = rng.unit();
    for (name, share) in options {
        u -= share;
        if u < 0.0 {
            return name;
        }
    }
    options[0].0
}

/// `row` numaralı satır, `COLUMNS` sırasında.
pub fn row(rng: &mut Rng, row: usize, plan: Option<&Plan>) -> Vec<String> {
    let (drift, s) = plan.map_or((Drift::Mean(0.0), 0.0), |p| (p.drift, p.strength(row)));
    let (mut shift, mut spread, mut mix, mut new) = (0.0, 1.0, 0.0, 0.0);
    match drift {
        Drift::Mean(d) => shift = d * s,
        Drift::Spread(f) => spread = 1.0 + (f - 1.0) * s,
        Drift::Mix(d) => mix = d * s,
        Drift::NewValue(d) => new = d * s,
    }
    let amount = (4.0 + 0.8 * (rng.normal() * spread + shift)).exp();
    let age = (38.0 + 11.0 * rng.normal()).round().clamp(18.0, 90.0);
    let score = rng.unit().max(rng.unit());
    let channel = pick(
        rng,
        &[
            ("web", 0.5 - mix - new),
            ("mobil", 0.3 + mix),
            ("magaza", 0.15),
            ("telefon", 0.05),
            ("kiosk", new),
        ],
    );
    let country = pick(
        rng,
        &[
            ("TR", 0.7),
            ("DE", 0.12),
            ("NL", 0.08),
            ("FR", 0.06),
            ("AT", 0.04),
        ],
    );
    vec![
        format!("{amount:.2}"),
        format!("{age}"),
        format!("{score:.4}"),
        channel.into(),
        country.into(),
    ]
}

pub fn rows(seed: u64, n: usize, plan: Option<&Plan>) -> Vec<Vec<String>> {
    let mut rng = Rng(seed);
    (0..n).map(|i| row(&mut rng, i, plan)).collect()
}

pub fn names() -> Vec<String> {
    COLUMNS.map(String::from).to_vec()
}
