//! Sıralama ölçütleri (ikili ilgililik).

pub fn recall_at(ranked: &[&str], relevant: &[String], k: usize) -> f64 {
    let hits = ranked.iter().take(k).filter(|id| contains(relevant, id));
    hits.count() as f64 / relevant.len() as f64
}

pub fn mrr_at(ranked: &[&str], relevant: &[String], k: usize) -> f64 {
    ranked
        .iter()
        .take(k)
        .position(|id| contains(relevant, id))
        .map_or(0.0, |i| 1.0 / (i + 1) as f64)
}

pub fn ndcg_at(ranked: &[&str], relevant: &[String], k: usize) -> f64 {
    let gain = |i: usize| 1.0 / ((i + 2) as f64).log2();
    let dcg: f64 = ranked
        .iter()
        .take(k)
        .enumerate()
        .filter(|(_, id)| contains(relevant, id))
        .map(|(i, _)| gain(i))
        .sum();
    let ideal: f64 = (0..relevant.len().min(k)).map(gain).sum();
    dcg / ideal
}

fn contains(set: &[String], id: &str) -> bool {
    set.iter().any(|r| r == id)
}

/// En yakın sıra yüzdeliği; girdi sıralı olmalıdır.
pub fn percentile(sorted: &[f64], p: usize) -> f64 {
    let rank = (sorted.len() * p).div_ceil(100).max(1);
    sorted.get(rank - 1).copied().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_computed_values() {
        let rel = ["a".to_string(), "b".to_string()];
        let ranked = ["x", "a", "y", "b"];
        assert_eq!(recall_at(&ranked, &rel, 2), 0.5);
        assert_eq!(mrr_at(&ranked, &rel, 10), 0.5);
        // (1/log2(3) + 1/log2(5)) / (1 + 1/log2(3))
        assert!((ndcg_at(&ranked, &rel, 10) - 0.650_921).abs() < 1e-5);
        assert_eq!(ndcg_at(&["a", "b"], &rel, 10), 1.0);
    }
}
