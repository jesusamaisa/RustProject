//! Reciprocal Rank Fusion (Cormack ve ark., 2009).

use std::collections::HashMap;

/// Her listedeki 1 tabanlı sıra `r` için `1 / (k + r)` toplar.
///
/// Skorları değil sıraları kullandığı için BM25 ile kosinüsü ortak bir ölçeğe
/// getirmek gerekmez. Eşitlikte küçük kimlik öne geçer (belirlenimcilik).
pub fn rrf(lists: &[&[(u32, f32)]], k: f32, top: usize) -> Vec<(u32, f32)> {
    let mut acc: HashMap<u32, f32> = HashMap::new();
    for list in lists {
        for (rank, (id, _)) in list.iter().enumerate() {
            *acc.entry(*id).or_default() += 1.0 / (k + rank as f32 + 1.0);
        }
    }
    let mut v: Vec<_> = acc.into_iter().collect();
    sort_hits(&mut v);
    v.truncate(top);
    v
}

/// Skora göre azalan, eşitlikte kimliğe göre artan.
pub fn sort_hits(v: &mut [(u32, f32)]) {
    v.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agreement_beats_a_single_first_place() {
        let a = [(1, 9.0), (2, 8.0)];
        let b = [(3, 0.9), (2, 0.8)];
        let out = rrf(&[&a, &b], 60.0, 10);
        assert_eq!(out.iter().map(|h| h.0).collect::<Vec<_>>(), [2, 1, 3]);
        assert!((out[0].1 - 2.0 / 62.0).abs() < 1e-7);
    }
}
