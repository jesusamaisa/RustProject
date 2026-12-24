//! Türkçe'ye duyarlı sözcük ayırma ve model gerektirmeyen n-gram gömmesi.

pub const HASH_DIM: usize = 256;

/// Küçük harfe çevirip harf/rakam dizilerine ayırır. `I -> ı`, `İ -> i`.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            match c {
                'I' => cur.push('ı'),
                'İ' => cur.push('i'),
                _ => cur.extend(c.to_lowercase()),
            }
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn fnv1a(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// Karakter 3-5 gram'larının işaretli özetlenmiş (feature hashing) torbası.
///
/// Anlamsal bir model DEĞİLDİR: yalnızca yazılışı benzeyen sözcükleri (ör.
/// "kitap" / "kitaplarımızdan") yaklaştırır. Gerçek gömmeler için belgelere
/// `vector` alanı verilebilir. Hiç n-gram yoksa sıfır vektör döner.
pub fn embed(text: &str) -> Vec<f32> {
    let mut v = vec![0.0_f32; HASH_DIM];
    for word in tokenize(text) {
        let chars: Vec<char> = format!("<{word}>").chars().collect();
        for n in 3..=5 {
            for gram in chars.windows(n) {
                let mut buf = [0; 4];
                let h = fnv1a(
                    gram.iter()
                        .flat_map(|c| c.encode_utf8(&mut buf).as_bytes().to_vec()),
                );
                let sign = if h >> 63 == 0 { 1.0 } else { -1.0 };
                v[h as usize % HASH_DIM] += sign;
            }
        }
    }
    normalize(&mut v);
    v
}

/// L2 normalizasyonu. Sıfır vektörde `false` döner ve dokunmaz.
pub fn normalize(v: &mut [f32]) -> bool {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return false;
    }
    v.iter_mut().for_each(|x| *x /= norm);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_casing() {
        assert_eq!(
            tokenize("IĞDIR'ın İZİ, TLS-1.3"),
            ["ığdır", "ın", "izi", "tls", "1", "3"]
        );
    }

    #[test]
    fn inflections_are_closer_than_unrelated_words() {
        let dot =
            |a: &str, b: &str| -> f32 { embed(a).iter().zip(embed(b)).map(|(x, y)| x * y).sum() };
        assert!(dot("kitap", "kitaplarımızdan") > dot("kitap", "bisiklet") + 0.2);
    }
}
