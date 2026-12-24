//! Dağılım karşılaştırma ölçütleri.

use statrs::distribution::{ChiSquared, ContinuousCDF};

/// Population Stability Index. Boş kutu sonsuza gitmesin diye her kutuya 0,5 eklenir.
pub fn psi(reference: &[u64], window: &[u64]) -> f64 {
    let share = |c: &[u64]| -> Vec<f64> {
        let total = c.iter().sum::<u64>() as f64 + 0.5 * c.len() as f64;
        c.iter().map(|&n| (n as f64 + 0.5) / total).collect()
    };
    let (r, w) = (share(reference), share(window));
    r.iter().zip(w).map(|(r, w)| (w - r) * (w / r).ln()).sum()
}

/// Shannon entropisi (bit).
pub fn entropy(counts: &[u64]) -> f64 {
    let total = counts.iter().sum::<u64>() as f64;
    let used = counts.iter().filter(|&&n| n > 0);
    used.map(|&n| n as f64 / total).map(|p| -p * p.log2()).sum()
}

/// İki örneklem Kolmogorov-Smirnov istatistiği. Diziler sıralı ve dolu olmalıdır.
pub fn ks(a: &[f64], b: &[f64]) -> f64 {
    let (mut i, mut j, mut d) = (0, 0, 0.0_f64);
    while i < a.len() && j < b.len() {
        // Eşit değerlerin tamamı birlikte atlanır; yoksa bağlarda fark şişer.
        let x = a[i].min(b[j]);
        i += a[i..].iter().take_while(|v| **v <= x).count();
        j += b[j..].iter().take_while(|v| **v <= x).count();
        d = d.max((i as f64 / a.len() as f64 - j as f64 / b.len() as f64).abs());
    }
    d
}

/// KS istatistiğinin asimptotik p değeri (Stephens düzeltmeli).
pub fn ks_p(d: f64, n: usize, m: usize) -> f64 {
    let e = (n as f64 * m as f64 / (n + m) as f64).sqrt();
    let l = (e + 0.12 + 0.11 / e) * d;
    // Küçük değerlerde seri yavaş yakınsar; sonuç zaten 1'dir.
    if l < 0.2 {
        return 1.0;
    }
    let mut sum = 0.0;
    for k in 1..=100_i32 {
        let sign = if k % 2 == 1 { 1.0 } else { -1.0 };
        let term = (-2.0 * f64::from(k * k) * l * l).exp();
        sum += sign * term;
        if term < 1e-12 {
            break;
        }
    }
    (2.0 * sum).clamp(0.0, 1.0)
}

/// İki sayım dizisinin aynı dağılımdan gelme olasılığı (ki-kare homojenlik testi).
pub fn chi2_p(a: &[u64], b: &[u64]) -> f64 {
    let (na, nb) = (a.iter().sum::<u64>() as f64, b.iter().sum::<u64>() as f64);
    let mut stat = 0.0;
    let mut used = 0;
    for (&x, &y) in a.iter().zip(b) {
        let both = (x + y) as f64;
        if both > 0.0 {
            used += 1;
            let (ea, eb) = (both * na / (na + nb), both * nb / (na + nb));
            stat += (x as f64 - ea).powi(2) / ea + (y as f64 - eb).powi(2) / eb;
        }
    }
    if used < 2 {
        return 1.0;
    }
    ChiSquared::new(f64::from(used - 1)).map_or(1.0, |c| c.sf(stat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_distributions_score_zero() {
        let c = [10, 20, 30];
        assert_eq!(psi(&c, &c), 0.0);
        assert_eq!(ks(&[1.0, 2.0, 2.0, 3.0], &[1.0, 2.0, 2.0, 3.0]), 0.0);
        assert!((entropy(&[5, 5, 5, 5]) - 2.0).abs() < 1e-12);
        assert!((chi2_p(&c, &c) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn known_values() {
        // Ayrık örneklemler: D = 1.
        assert_eq!(ks(&[1.0, 2.0], &[3.0, 4.0]), 1.0);
        // Kolmogorov dağılımının %5 kritik değeri 1,358'dir.
        let n = 1_000_000;
        assert!((ks_p(1.358 / (n as f64 / 2.0).sqrt(), n, n) - 0.05).abs() < 1e-3);
        // 2x2 tablo: ki-kare = 8, sd = 1.
        assert!((chi2_p(&[40, 60], &[60, 40]) - 0.004_677).abs() < 1e-5);
        assert!(psi(&[50, 50], &[100, 0]).is_finite());
    }

    #[test]
    fn empty_bins_do_not_break_chi2() {
        assert_eq!(chi2_p(&[5, 0], &[9, 0]), 1.0);
        assert!(chi2_p(&[100, 0], &[0, 100]) < 1e-9);
    }
}
