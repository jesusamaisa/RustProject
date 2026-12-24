//! HNSW (Malkov & Yashunin, 2016). Vektörler birim uzunlukta; benzerlik = iç çarpım.
//!
//! Kurulum tek iş parçacıklı ve tohumludur: aynı girdi bayt bayt aynı grafı verir.
//! Paralellik segment düzeyindedir.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::uniform;

const NONE: u32 = u32::MAX;
const MAX_LEVEL: usize = 15;
/// Düz graf başlığı: m, giriş düğümü, en üst katman, düğüm sayısı.
const HEAD: usize = 4;

#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// Üst katmanlarda komşu sayısı; 0. katmanda iki katı.
    pub m: usize,
    pub ef_construction: usize,
    pub seed: u64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            m: 16,
            ef_construction: 128,
            seed: 42,
        }
    }
}

/// `n x dim` satır-öncelikli matris.
#[derive(Clone, Copy)]
pub struct Vectors<'a> {
    pub data: &'a [f32],
    pub dim: usize,
}

impl<'a> Vectors<'a> {
    pub fn len(&self) -> usize {
        self.data.len() / self.dim
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub fn row(&self, i: u32) -> &'a [f32] {
        &self.data[i as usize * self.dim..(i as usize + 1) * self.dim]
    }
}

/// 8'li şeritlerle iç çarpım; derleyici SIMD'e çevirebilsin diye.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0.0_f32; 8];
    let ((ca, ra), (cb, rb)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    let tail: f32 = ra.iter().zip(rb).map(|(x, y)| x * y).sum();
    acc.iter().sum::<f32>() + tail
}

/// Benzerlik + kimlik; eşitlikte küçük kimlik daha iyidir.
#[derive(Clone, Copy, PartialEq)]
struct Cand(f32, u32);
impl Eq for Cand {}
impl Ord for Cand {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0).then(o.1.cmp(&self.1))
    }
}
impl PartialOrd for Cand {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

trait Links {
    fn neighbors(&self, node: u32, layer: usize) -> &[u32];
}

/// Diskten eşlenen düz graf: başlık, `n + 1` ofset, sonra düğüm başına
/// `2m + katman * m` genişliğinde, `NONE` ile doldurulmuş komşu listeleri.
#[derive(Clone, Copy)]
pub struct Graph<'a> {
    m: usize,
    entry: u32,
    top: usize,
    offsets: &'a [u32],
    links: &'a [u32],
}

impl<'a> Graph<'a> {
    /// Biçimi ve tüm ofset/komşu sınırlarını denetler. O(dosya boyu).
    pub fn parse(raw: &'a [u32], n: usize) -> Option<Self> {
        if raw.len() < HEAD + n + 1 || raw[0] == 0 || raw[3] as usize != n {
            return None;
        }
        let g = Self::parse_trusted(raw, n);
        let widths_ok = g.offsets.windows(2).all(|w| {
            let width = (w[1] as usize).checked_sub(w[0] as usize);
            width.is_some_and(|x| x >= 2 * g.m && x.is_multiple_of(g.m))
        });
        let ok = g.offsets[0] == 0
            && g.offsets[n] as usize == g.links.len()
            && widths_ok
            && g.links.iter().all(|l| *l == NONE || (*l as usize) < n)
            && (n == 0 || ((g.entry as usize) < n && g.levels(g.entry) == g.top));
        ok.then_some(g)
    }

    /// Daha önce [`Graph::parse`] ile doğrulanmış veri için O(1) görünüm.
    pub fn parse_trusted(raw: &'a [u32], n: usize) -> Self {
        let (offsets, links) = raw[HEAD..].split_at(n + 1);
        Self {
            m: raw[0] as usize,
            entry: raw[1],
            top: raw[2] as usize,
            offsets,
            links,
        }
    }

    fn levels(&self, node: u32) -> usize {
        let i = node as usize;
        (self.offsets[i + 1] - self.offsets[i]) as usize / self.m - 2
    }

    /// En benzer `k` düğüm, benzerliğe göre azalan.
    pub fn search(&self, v: Vectors<'_>, q: &[f32], k: usize, ef: usize) -> Vec<(u32, f32)> {
        if v.is_empty() {
            return vec![];
        }
        let mut ep = Cand(dot(q, v.row(self.entry)), self.entry);
        for layer in (1..=self.top).rev() {
            ep = greedy(self, v, q, ep, layer);
        }
        let mut found = search_layer(self, v, q, ep, ef.max(k), 0);
        found.truncate(k);
        found.into_iter().map(|c| (c.1, c.0)).collect()
    }
}

impl Links for Graph<'_> {
    fn neighbors(&self, node: u32, layer: usize) -> &[u32] {
        if layer > self.levels(node) {
            return &[];
        }
        let base = self.offsets[node as usize] as usize;
        let (start, width) = match layer {
            0 => (base, 2 * self.m),
            l => (base + (l + 1) * self.m, self.m),
        };
        let list = &self.links[start..start + width];
        let used = list.iter().position(|l| *l == NONE).unwrap_or(width);
        &list[..used]
    }
}

struct Building(Vec<Vec<Vec<u32>>>);

impl Links for Building {
    fn neighbors(&self, node: u32, layer: usize) -> &[u32] {
        self.0[node as usize].get(layer).map_or(&[], Vec::as_slice)
    }
}

fn greedy(g: &impl Links, v: Vectors<'_>, q: &[f32], mut ep: Cand, layer: usize) -> Cand {
    loop {
        let best = g
            .neighbors(ep.1, layer)
            .iter()
            .map(|n| Cand(dot(q, v.row(*n)), *n))
            .max();
        match best {
            Some(b) if b > ep => ep = b,
            _ => return ep,
        }
    }
}

/// Benzerliğe göre azalan en fazla `ef` aday.
fn search_layer(
    g: &impl Links,
    v: Vectors<'_>,
    q: &[f32],
    ep: Cand,
    ef: usize,
    layer: usize,
) -> Vec<Cand> {
    let mut seen = vec![0u64; v.len().div_ceil(64)];
    let mut visit = |n: u32| {
        let (w, b) = (n as usize / 64, 1u64 << (n % 64));
        let new = seen[w] & b == 0;
        seen[w] |= b;
        new
    };
    visit(ep.1);
    let mut open = BinaryHeap::from([ep]);
    let mut best = BinaryHeap::from([Reverse(ep)]);
    while let Some(c) = open.pop() {
        if best.len() >= ef && best.peek().is_some_and(|w| c < w.0) {
            break;
        }
        for n in g.neighbors(c.1, layer) {
            if !visit(*n) {
                continue;
            }
            let cand = Cand(dot(q, v.row(*n)), *n);
            if best.len() < ef || best.peek().is_some_and(|w| cand > w.0) {
                open.push(cand);
                best.push(Reverse(cand));
                if best.len() > ef {
                    best.pop();
                }
            }
        }
    }
    let mut out: Vec<Cand> = best.into_iter().map(|r| r.0).collect();
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

/// Çeşitlilik sezgiseli: aday, seçilmiş bir komşuya sorgudan daha yakınsa atlanır;
/// yer kalırsa atlananlarla doldurulur. `cands` azalan sıralıdır.
fn select(v: Vectors<'_>, cands: &[Cand], m: usize) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(m);
    let mut skipped = Vec::new();
    for c in cands {
        if out.len() == m {
            break;
        }
        if out.iter().all(|s| dot(v.row(c.1), v.row(*s)) < c.0) {
            out.push(c.1);
        } else {
            skipped.push(c.1);
        }
    }
    let room = m - out.len();
    out.extend(skipped.into_iter().take(room));
    out
}

/// Grafı kurar ve [`Graph::parse`] biçiminde düzleştirir.
pub fn build(v: Vectors<'_>, p: Params) -> Vec<u32> {
    assert!(p.m >= 2, "m en az 2 olmalı");
    let n = v.len();
    let mut rng = p.seed;
    let scale = 1.0 / (p.m as f64).ln();
    let mut g = Building(Vec::with_capacity(n));
    let (mut entry, mut top) = (0u32, 0usize);

    for i in 0..n as u32 {
        let level = ((-(1.0 - uniform(&mut rng)).ln() * scale) as usize).min(MAX_LEVEL);
        g.0.push(vec![Vec::new(); level + 1]);
        if i == 0 {
            top = level;
            continue;
        }
        let q = v.row(i);
        let mut ep = Cand(dot(q, v.row(entry)), entry);
        for layer in (level + 1..=top).rev() {
            ep = greedy(&g, v, q, ep, layer);
        }
        for layer in (0..=level.min(top)).rev() {
            let cap = if layer == 0 { 2 * p.m } else { p.m };
            let found = search_layer(&g, v, q, ep, p.ef_construction, layer);
            ep = found[0];
            let chosen = select(v, &found, p.m);
            for nb in &chosen {
                let list = &mut g.0[*nb as usize][layer];
                list.push(i);
                if list.len() > cap {
                    let base = v.row(*nb);
                    let mut c: Vec<Cand> = list
                        .iter()
                        .map(|x| Cand(dot(base, v.row(*x)), *x))
                        .collect();
                    c.sort_unstable_by(|a, b| b.cmp(a));
                    *list = select(v, &c, cap);
                }
            }
            g.0[i as usize][layer] = chosen;
        }
        if level > top {
            (entry, top) = (i, level);
        }
    }

    let mut out = vec![p.m as u32, entry, top as u32, n as u32, 0];
    let mut offset = 0;
    for node in &g.0 {
        offset += (node.len() + 1) * p.m;
        out.push(offset as u32);
    }
    for node in &g.0 {
        for (layer, list) in node.iter().enumerate() {
            let width = if layer == 0 { 2 * p.m } else { p.m };
            out.extend(list);
            out.extend(std::iter::repeat_n(NONE, width - list.len()));
        }
    }
    out
}

/// Kaba kuvvetle kesin sonuç; geri çağırma ölçümünün referansı.
pub fn exact(v: Vectors<'_>, q: &[f32], k: usize) -> Vec<(u32, f32)> {
    let mut all: Vec<_> = (0..v.len() as u32).map(|i| (i, dot(q, v.row(i)))).collect();
    crate::fusion::sort_hits(&mut all);
    all.truncate(k);
    all
}

/// Ölçüm için tohumlu, kümelenmiş birim vektörler.
pub fn clustered(n: usize, dim: usize, clusters: usize, seed: u64) -> Vec<f32> {
    let mut rng = seed;
    let mut gauss = move || {
        let (a, b) = (1.0 - uniform(&mut rng), uniform(&mut rng));
        ((-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()) as f32
    };
    let centers: Vec<f32> = (0..clusters * dim).map(|_| gauss()).collect();
    let mut data: Vec<f32> = (0..n * dim)
        .map(|i| centers[(i / dim % clusters) * dim + i % dim] + 0.7 * gauss())
        .collect();
    for row in data.chunks_exact_mut(dim) {
        crate::text::normalize(row);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_on_clustered_vectors() {
        let data = clustered(2100, 32, 20, 1);
        let (base, queries) = data.split_at(2000 * 32);
        let v = Vectors {
            data: base,
            dim: 32,
        };
        let raw = build(v, Params::default());
        let g = Graph::parse(&raw, 2000).unwrap();
        let mut hit = 0;
        for q in queries.as_chunks::<32>().0 {
            let truth: Vec<u32> = exact(v, q, 10).iter().map(|h| h.0).collect();
            let got = g.search(v, q, 10, 64);
            hit += got.iter().filter(|h| truth.contains(&h.0)).count();
        }
        assert!(hit >= 950, "recall@10 = {}", hit as f64 / 1000.0);
    }

    #[test]
    fn build_is_deterministic_and_handles_edge_sizes() {
        for n in [0, 1, 2, 50] {
            let data = clustered(n, 8, 3, 7);
            let v = Vectors {
                data: &data,
                dim: 8,
            };
            let raw = build(v, Params::default());
            assert_eq!(raw, build(v, Params::default()));
            let g = Graph::parse(&raw, n).expect("geçerli graf");
            assert_eq!(g.search(v, &[0.5; 8], 100, 100).len(), n);
        }
    }

    #[test]
    fn duplicates_do_not_break_search() {
        let data = [1.0, 0.0].repeat(100);
        let v = Vectors {
            data: &data,
            dim: 2,
        };
        let raw = build(v, Params::default());
        let hits = Graph::parse(&raw, 100)
            .unwrap()
            .search(v, &[1.0, 0.0], 5, 32);
        assert_eq!(hits.len(), 5);
    }

    #[test]
    fn parse_rejects_inconsistent_graphs() {
        let data = clustered(10, 4, 2, 1);
        let v = Vectors {
            data: &data,
            dim: 4,
        };
        let mut raw = build(v, Params::default());
        assert!(Graph::parse(&raw, 10).is_some());
        assert!(Graph::parse(&raw, 9).is_none());
        assert!(Graph::parse(&raw[..20], 10).is_none());
        assert!(Graph::parse(&[], 0).is_none());
        raw[HEAD + 11] = 10; // ilk komşu: olmayan düğüm
        assert!(Graph::parse(&raw, 10).is_none());
    }
}
