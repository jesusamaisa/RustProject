//! GGUF içindeki `tokenizer.ggml.model = "llama"` sözlüğü için SentencePiece
//! BPE kodlayıcısı: en yüksek skorlu komşu çifti birleştirir, sözlükte olmayan
//! parçalar için `<0xNN>` bayt token'larına düşer.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

const SPACE: &str = "\u{2581}"; // ▁
const TYPE_NORMAL: i64 = 1;
const TYPE_USER: i64 = 4;
const TYPE_BYTE: i64 = 6;

pub struct SpmTokenizer {
    /// Yalnızca normal/kullanıcı token'ları: kontrol token'ları (`</s>` vb.)
    /// istem metninden asla üretilemez.
    ids: HashMap<String, u32>,
    scores: Vec<f32>,
    bytes: Vec<Vec<u8>>,
    byte_ids: [Option<u32>; 256],
    unk: u32,
    bos: Option<u32>,
    eos: u32,
}

pub struct SpmVocab {
    pub tokens: Vec<String>,
    pub scores: Vec<f32>,
    pub types: Vec<i64>,
    pub bos: Option<u32>,
    pub eos: u32,
}

#[derive(PartialEq)]
struct Merge {
    score: f32,
    left: usize,
    right: usize,
    len: usize,
}
impl Eq for Merge {}
impl Ord for Merge {
    fn cmp(&self, o: &Self) -> Ordering {
        // Eşit skorda en soldaki çift kazanır.
        self.score
            .total_cmp(&o.score)
            .then_with(|| o.left.cmp(&self.left))
    }
}
impl PartialOrd for Merge {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

struct Symbol {
    start: usize,
    len: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

impl SpmTokenizer {
    pub fn new(v: SpmVocab) -> Result<Self, String> {
        let n = v.tokens.len();
        if n == 0 || v.scores.len() != n || v.types.len() != n {
            return Err(format!(
                "sözlük tutarsız: {n} token, {} skor, {} tür",
                v.scores.len(),
                v.types.len()
            ));
        }
        let mut ids = HashMap::with_capacity(n);
        let mut bytes = Vec::with_capacity(n);
        let mut byte_ids = [None; 256];
        for (i, (tok, ty)) in v.tokens.into_iter().zip(&v.types).enumerate() {
            match *ty {
                TYPE_BYTE => {
                    let b = tok
                        .strip_prefix("<0x")
                        .and_then(|s| s.strip_suffix('>'))
                        .and_then(|s| u8::from_str_radix(s, 16).ok())
                        .ok_or_else(|| format!("geçersiz bayt token'ı: {tok}"))?;
                    byte_ids[b as usize] = Some(i as u32);
                    bytes.push(vec![b]);
                }
                TYPE_NORMAL | TYPE_USER => {
                    bytes.push(tok.replace(SPACE, " ").into_bytes());
                    ids.insert(tok, i as u32);
                }
                // Kontrol / bilinmeyen / kullanılmayan: metne dökülmez.
                _ => bytes.push(Vec::new()),
            }
        }
        Ok(Self {
            ids,
            scores: v.scores,
            bytes,
            byte_ids,
            unk: 0,
            bos: v.bos,
            eos: v.eos,
        })
    }

    pub fn eos(&self) -> u32 {
        self.eos
    }

    pub fn decode(&self, id: u32) -> &[u8] {
        self.bytes.get(id as usize).map_or(&[], Vec::as_slice)
    }

    /// Metni kodlar; modelde tanımlıysa başa BOS ekler.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut out: Vec<u32> = self.bos.into_iter().collect();
        if text.is_empty() {
            return out;
        }
        let text = format!("{SPACE}{}", text.replace(' ', SPACE));
        let mut syms: Vec<Symbol> = text
            .char_indices()
            .enumerate()
            .map(|(i, (start, c))| Symbol {
                start,
                len: c.len_utf8(),
                prev: i.checked_sub(1),
                next: Some(i + 1),
            })
            .collect();
        if let Some(last) = syms.last_mut() {
            last.next = None;
        }

        let mut heap = BinaryHeap::new();
        for i in 1..syms.len() {
            self.try_merge(&text, &syms, i - 1, i, &mut heap);
        }
        while let Some(m) = heap.pop() {
            // Uçlardan biri bu arada birleştiyse kayıt bayattır.
            if syms[m.left].len == 0
                || syms[m.right].len == 0
                || syms[m.left].len + syms[m.right].len != m.len
            {
                continue;
            }
            syms[m.left].len = m.len;
            syms[m.right].len = 0;
            let next = syms[m.right].next;
            syms[m.left].next = next;
            if let Some(n) = next {
                syms[n].prev = Some(m.left);
                self.try_merge(&text, &syms, m.left, n, &mut heap);
            }
            if let Some(p) = syms[m.left].prev {
                self.try_merge(&text, &syms, p, m.left, &mut heap);
            }
        }

        let mut cur = Some(0);
        while let Some(i) = cur {
            let piece = &text[syms[i].start..syms[i].start + syms[i].len];
            match self.ids.get(piece) {
                Some(id) => out.push(*id),
                None => out.extend(
                    piece
                        .bytes()
                        .map(|b| self.byte_ids[b as usize].unwrap_or(self.unk)),
                ),
            }
            cur = syms[i].next;
        }
        out
    }

    fn try_merge(
        &self,
        text: &str,
        syms: &[Symbol],
        left: usize,
        right: usize,
        heap: &mut BinaryHeap<Merge>,
    ) {
        let start = syms[left].start;
        let len = syms[left].len + syms[right].len;
        if let Some(id) = self.ids.get(&text[start..start + len]) {
            heap.push(Merge {
                score: self.scores[*id as usize],
                left,
                right,
                len,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok() -> SpmTokenizer {
        let mut tokens: Vec<String> = ["<unk>", "<s>", "</s>"].map(String::from).to_vec();
        let mut types = vec![2, 3, 3];
        for b in 0..=255u8 {
            tokens.push(format!("<0x{b:02X}>"));
            types.push(TYPE_BYTE);
        }
        let mut scores = vec![0.0; tokens.len()];
        for (t, s) in [
            ("\u{2581}", -10.0),
            ("a", -10.0),
            ("b", -10.0),
            ("c", -10.0),
            ("ab", -2.0),
            ("bc", -1.0),
            ("\u{2581}a", -3.0),
        ] {
            tokens.push(t.into());
            types.push(TYPE_NORMAL);
            scores.push(s);
        }
        SpmTokenizer::new(SpmVocab {
            tokens,
            scores,
            types,
            bos: Some(1),
            eos: 2,
        })
        .unwrap()
    }

    fn text(t: &SpmTokenizer, ids: &[u32]) -> String {
        String::from_utf8(ids.iter().flat_map(|i| t.decode(*i).to_vec()).collect()).unwrap()
    }

    #[test]
    fn merges_by_score_not_left_to_right() {
        let t = tok();
        let pieces: Vec<_> = t.encode("abc")[1..]
            .iter()
            .map(|i| String::from_utf8(t.decode(*i).to_vec()).unwrap())
            .collect();
        assert_eq!(pieces, [" a", "bc"]);
    }

    #[test]
    fn unknown_characters_round_trip_through_bytes() {
        let t = tok();
        assert_eq!(text(&t, &t.encode("ağ 🌧 b")), " ağ 🌧 b");
    }

    #[test]
    fn control_tokens_cannot_be_injected_from_text() {
        let t = tok();
        let ids = t.encode("a</s>b");
        assert!(!ids.contains(&t.eos()));
        assert_eq!(text(&t, &ids), " a</s>b");
    }

    #[test]
    fn rejects_inconsistent_vocab() {
        let v = SpmVocab {
            tokens: vec!["a".into()],
            scores: vec![],
            types: vec![1],
            bos: None,
            eos: 0,
        };
        assert!(SpmTokenizer::new(v).is_err());
    }
}
