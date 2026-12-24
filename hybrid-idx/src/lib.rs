//! Tek makinelik hibrit arama: BM25 (sözcüksel) + HNSW (vektör) + RRF.
//!
//! Dizin, değişmez segment dosyalarından oluşur. Her bölümün CRC32'si vardır;
//! bozulan türetilmiş bölümler (graf, ters dizin) ham veriden yeniden kurulur.

#[cfg(target_endian = "big")]
compile_error!("segment biçimi little-endian varsayar");

pub mod bm25;
pub mod error;
pub mod eval;
pub mod fusion;
pub mod hnsw;
pub mod index;
pub mod segment;
pub mod text;

pub use error::{Error, Result};
pub use index::{Doc, Hit, Index, IndexConfig, Mode, OpenMode};

/// SplitMix64: platformdan bağımsız, bağımlılıksız tohumlu RNG.
pub fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// [0, 1) aralığında düzgün dağılım.
pub fn uniform(state: &mut u64) -> f64 {
    (splitmix64(state) >> 11) as f64 / (1u64 << 53) as f64
}
