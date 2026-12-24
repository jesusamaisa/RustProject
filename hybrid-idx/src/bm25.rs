//! BM25 ters dizini. Dört düz dizi halinde tutulur; hepsi diskten doğrudan eşlenir.

use std::collections::{BTreeMap, HashMap};

use crate::text::tokenize;

const K1: f32 = 1.2;
const B: f32 = 0.75;
/// Sözlük kaydı: metin ofseti, metin uzunluğu, posting ofseti, posting sayısı.
const REC: usize = 4;

#[derive(Debug, Default, PartialEq)]
pub struct Postings {
    /// Belge başına sözcük sayısı.
    pub lens: Vec<u32>,
    /// Sözcüğe göre sıralı `REC` uzunluklu kayıtlar.
    pub terms: Vec<u32>,
    pub strings: Vec<u8>,
    /// Ardışık (belge, frekans) çiftleri.
    pub postings: Vec<u32>,
}

pub fn build<'a>(texts: impl Iterator<Item = &'a str>) -> Postings {
    let mut out = Postings::default();
    let mut map: BTreeMap<String, Vec<(u32, u32)>> = BTreeMap::new();
    for (doc, text) in texts.enumerate() {
        let mut tf: HashMap<String, u32> = HashMap::new();
        let mut len = 0;
        for t in tokenize(text) {
            *tf.entry(t).or_default() += 1;
            len += 1;
        }
        out.lens.push(len);
        for (t, n) in tf {
            map.entry(t).or_default().push((doc as u32, n));
        }
    }
    for (term, list) in map {
        out.terms.extend([
            out.strings.len() as u32,
            term.len() as u32,
            (out.postings.len() / 2) as u32,
            list.len() as u32,
        ]);
        out.strings.extend(term.as_bytes());
        out.postings.extend(list.iter().flat_map(|(d, n)| [*d, *n]));
    }
    out
}

#[derive(Clone, Copy)]
pub struct View<'a> {
    pub lens: &'a [u32],
    pub terms: &'a [u32],
    pub strings: &'a [u8],
    pub postings: &'a [u32],
}

impl<'a> View<'a> {
    /// CRC doğru olsa da tutarsız bir dosya aramada panik üretmesin.
    pub fn is_valid(&self, docs: usize) -> bool {
        self.lens.len() == docs
            && self.terms.len().is_multiple_of(REC)
            && self.postings.len().is_multiple_of(2)
            && self
                .postings
                .as_chunks::<2>()
                .0
                .iter()
                .all(|p| (p[0] as usize) < docs)
            && self.terms.as_chunks::<REC>().0.iter().all(|r| {
                r[0] as usize + r[1] as usize <= self.strings.len()
                    && (r[2] as usize + r[3] as usize) * 2 <= self.postings.len()
            })
    }

    /// Sözcüğün (belge, frekans) çiftleri.
    pub fn lookup(&self, term: &str) -> &'a [u32] {
        let rec = |i: usize| &self.terms[i * REC..(i + 1) * REC];
        let (mut lo, mut hi) = (0, self.terms.len() / REC);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let r = rec(mid);
            let s = &self.strings[r[0] as usize..(r[0] + r[1]) as usize];
            match s.cmp(term.as_bytes()) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let (off, n) = (r[2] as usize, r[3] as usize);
                    return &self.postings[off * 2..(off + n) * 2];
                }
            }
        }
        &[]
    }
}

/// Tüm segmentler üzerinden toplanan istatistikler: segment sayısı skoru değiştirmez.
pub struct Corpus {
    pub docs: u64,
    pub tokens: u64,
}

/// Sorguyu puanlar; `emit(segment, belge, skor)` yalnızca eşleşenler için çağrılır.
pub fn score(
    segments: &[View<'_>],
    corpus: &Corpus,
    query: &str,
    mut emit: impl FnMut(usize, u32, f32),
) {
    let mut terms = tokenize(query);
    terms.sort_unstable();
    terms.dedup();
    let lists: Vec<Vec<&[u32]>> = terms
        .iter()
        .map(|t| segments.iter().map(|s| s.lookup(t)).collect())
        .collect();
    let avg = corpus.tokens as f32 / corpus.docs.max(1) as f32;
    for (si, seg) in segments.iter().enumerate() {
        let mut acc: HashMap<u32, f32> = HashMap::new();
        for per_seg in &lists {
            let df: usize = per_seg.iter().map(|p| p.len() / 2).sum();
            let idf = (1.0 + (corpus.docs as f32 - df as f32 + 0.5) / (df as f32 + 0.5)).ln();
            for p in per_seg[si].as_chunks::<2>().0 {
                let (doc, tf) = (p[0], p[1] as f32);
                let norm = K1 * (1.0 - B + B * seg.lens[doc as usize] as f32 / avg);
                *acc.entry(doc).or_default() += idf * tf * (K1 + 1.0) / (tf + norm);
            }
        }
        acc.into_iter().for_each(|(d, s)| emit(si, d, s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(p: &Postings) -> View<'_> {
        View {
            lens: &p.lens,
            terms: &p.terms,
            strings: &p.strings,
            postings: &p.postings,
        }
    }

    #[test]
    fn matches_hand_computed_score() {
        // N=2, avgdl=2; "a" yalnızca ilk belgede, tf=1, dl=2 -> norm = k1
        let p = build(["a b", "b c"].into_iter());
        let mut got = vec![];
        let corpus = Corpus { docs: 2, tokens: 4 };
        score(&[view(&p)], &corpus, "a", |_, d, s| got.push((d, s)));
        let idf = (1.0_f32 + 1.5 / 1.5).ln();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 0);
        assert!((got[0].1 - idf * 2.2 / 2.2).abs() < 1e-6);
    }

    #[test]
    fn lookup_is_exact() {
        let p = build(["ab abc b", "abc"].into_iter());
        let v = view(&p);
        assert_eq!(v.lookup("abc"), [0, 1, 1, 1]);
        assert!(v.lookup("a").is_empty() && v.lookup("zz").is_empty());
        assert!(v.is_valid(2) && !v.is_valid(1));
    }
}
