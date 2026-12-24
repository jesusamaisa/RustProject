//! Token sınırında bölünen çok baytlı karakterleri birleştiren artımlı çözücü.
//!
//! "ğ" gibi bir karakter iki ayrı bayt token'ı olarak üretilebilir. Her token'ı
//! tek başına `from_utf8_lossy` ile çevirmek akışta `��` gösterir.

#[derive(Debug, Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    /// Baytları ekler ve güvenle gösterilebilecek metni döndürür.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    return out;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.pending[..valid]));
                    match e.error_len() {
                        // Kesin bozuk dizi: yerine U+FFFD koy, devam et.
                        Some(n) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            self.pending.drain(..valid + n);
                        }
                        // Henüz tamamlanmamış karakter: sonraki token'ı bekle.
                        None => {
                            self.pending.drain(..valid);
                            return out;
                        }
                    }
                }
            }
        }
    }

    /// Akış biterken elde kalan yarım diziyi boşaltır.
    pub fn finish(&mut self) -> String {
        let rest = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_characters_split_across_tokens() {
        let mut s = Utf8Stream::default();
        let out: String = "yağmur 🌧".bytes().map(|b| s.push(&[b])).collect();
        assert_eq!(out, "yağmur 🌧");
        assert_eq!(s.finish(), "");
    }

    #[test]
    fn replaces_invalid_bytes_without_stalling() {
        let mut s = Utf8Stream::default();
        assert_eq!(s.push(&[b'a', 0xFF, b'b']), "a\u{FFFD}b");
    }

    #[test]
    fn flushes_incomplete_tail() {
        let mut s = Utf8Stream::default();
        assert_eq!(s.push(&[0xC4]), "");
        assert_eq!(s.finish(), "\u{FFFD}");
    }
}
