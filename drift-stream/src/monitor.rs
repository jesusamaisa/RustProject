//! Akışı pencerelere böler, bozuk satırları ayırır ve kaymayı puanlar.

use serde::Serialize;

use crate::profile::{DETECTORS, Kind, Profile};
use crate::stats::{chi2_p, entropy, ks, ks_p, psi};

pub const VERSION_COLUMN: &str = "schema_version";

/// Satırın istatistiğe girmeme nedeni.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    FieldCount,
    InvalidUtf8,
    SchemaVersion,
    Empty,
    NotANumber,
    NotFinite,
}

#[derive(Debug, Clone, Serialize)]
pub struct Score {
    pub column: String,
    pub psi: f64,
    /// Sayısal kolonda KS, kategoride ki-kare testinin p değeri.
    pub p_value: f64,
    pub entropy_delta: f64,
    pub alarms: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Window {
    pub index: usize,
    /// Pencereyi kapatan satıra kadar okunan satır (karantina dahil).
    pub rows_seen: u64,
    pub quarantined: u64,
    /// Boşsa pencere dolmadan, ret sayısı yüzünden kapanmıştır.
    pub scores: Vec<Score>,
    /// Karantina payı sınırı aştı.
    pub dirty: bool,
}

impl Window {
    pub fn drifted(&self) -> bool {
        self.scores.iter().any(|s| !s.alarms.is_empty())
    }
}

pub struct Monitor<'a> {
    profile: &'a Profile,
    /// Profil kolonlarının satırdaki yerleri.
    at: Vec<usize>,
    version_at: Option<usize>,
    width: usize,
    max_quarantine: f64,
    counts: Vec<Vec<u64>>,
    values: Vec<Vec<f64>>,
    filled: usize,
    seen: u64,
    quarantined: u64,
    index: usize,
}

impl<'a> Monitor<'a> {
    pub fn new(
        profile: &'a Profile,
        header: &[String],
        max_quarantine: f64,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            profile,
            at: profile.locate(header)?,
            version_at: header.iter().position(|h| h == VERSION_COLUMN),
            width: header.len(),
            max_quarantine,
            counts: profile
                .columns
                .iter()
                .map(|c| vec![0; c.counts.len()])
                .collect(),
            values: vec![Vec::with_capacity(profile.window); profile.columns.len()],
            filled: 0,
            seen: 0,
            quarantined: 0,
            index: 0,
        })
    }

    /// Satırı işler; satırın ret nedenini ve bu satırla kapanan pencereyi döndürür.
    pub fn push(&mut self, row: &[&[u8]]) -> (Option<Reason>, Option<Window>) {
        self.seen += 1;
        match self.check(row) {
            Ok(bins) => {
                for (i, (bin, x)) in bins.into_iter().enumerate() {
                    self.counts[i][bin] += 1;
                    self.values[i].push(x);
                }
                self.filled += 1;
                let full = self.filled == self.profile.window;
                (None, full.then(|| self.close()))
            }
            Err(r) => {
                self.quarantined += 1;
                // Akışın tamamı bozuksa pencere hiç dolmaz; sessiz kalmamak için
                // bir pencere boyu ret birikince puansız bir uyarı verilir.
                let flood = self.quarantined >= self.profile.window as u64;
                (Some(r), flood.then(|| self.emit(Vec::new())))
            }
        }
    }

    /// Tüm alanlar denetlenmeden hiçbir sayaç değişmez.
    fn check(&self, row: &[&[u8]]) -> Result<Vec<(usize, f64)>, Reason> {
        if row.len() != self.width {
            return Err(Reason::FieldCount);
        }
        let text = |i: usize| std::str::from_utf8(row[i]).map_err(|_| Reason::InvalidUtf8);
        if let Some(i) = self.version_at
            && text(i)? != self.profile.schema_version
        {
            return Err(Reason::SchemaVersion);
        }
        let pairs = self.profile.columns.iter().zip(&self.at);
        pairs
            .map(|(c, &i)| {
                let raw = text(i)?;
                if raw.trim().is_empty() {
                    return Err(Reason::Empty);
                }
                let (bin, x) = c.bin(raw).ok_or(Reason::NotANumber)?;
                // Rust "NaN" ve "inf" metinlerini sayı olarak okur.
                if !x.is_finite() {
                    return Err(Reason::NotFinite);
                }
                Ok((bin, x))
            })
            .collect()
    }

    fn close(&mut self) -> Window {
        let p = self.profile;
        let tail = p.alpha / (p.columns.len() * DETECTORS) as f64;
        let mut scores = Vec::with_capacity(p.columns.len());
        for (i, c) in p.columns.iter().enumerate() {
            let counts = &self.counts[i];
            let p_value = match &c.kind {
                Kind::Category { .. } => chi2_p(&c.counts, counts),
                Kind::Numeric { sample, .. } => {
                    self.values[i].sort_unstable_by(f64::total_cmp);
                    let d = ks(sample, &self.values[i]);
                    ks_p(d, sample.len(), self.values[i].len())
                }
            };
            let psi = psi(&c.counts, counts);
            let entropy_delta = (entropy(counts) - c.entropy).abs();
            let mut alarms = Vec::new();
            if psi > c.psi_limit {
                alarms.push("psi");
            }
            if p_value < tail {
                alarms.push("test");
            }
            if entropy_delta > c.entropy_limit {
                alarms.push("entropy");
            }
            scores.push(Score {
                column: c.name.clone(),
                psi,
                p_value,
                entropy_delta,
                alarms,
            });
        }
        self.counts.iter_mut().for_each(|c| c.fill(0));
        self.values.iter_mut().for_each(Vec::clear);
        let w = self.emit(scores);
        self.filled = 0;
        w
    }

    fn emit(&mut self, scores: Vec<Score>) -> Window {
        let total = self.filled as u64 + self.quarantined;
        let w = Window {
            index: self.index,
            rows_seen: self.seen,
            quarantined: self.quarantined,
            scores,
            dirty: self.quarantined as f64 > self.max_quarantine * total as f64,
        };
        self.quarantined = 0;
        self.index += 1;
        w
    }

    /// Akış bittiğinde dolmamış penceredeki geçerli satır ve karantina sayısı.
    pub fn leftover(&self) -> (usize, u64) {
        (self.filled, self.quarantined)
    }
}
