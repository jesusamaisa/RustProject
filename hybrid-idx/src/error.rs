use std::path::PathBuf;

use crate::segment::Repair;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: geçersiz manifest: {source}")]
    Manifest {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("desteklenmeyen biçim sürümü {found} (beklenen {expected})")]
    Version { found: u32, expected: u32 },
    #[error("vektör boyutu {got}, dizin {expected} boyutlu")]
    Dimension { expected: usize, got: usize },
    #[error("belge `{id}`: {reason}")]
    BadDoc { id: String, reason: &'static str },
    #[error("`{what}` vektörü geçersiz: {reason}")]
    BadVector { what: String, reason: &'static str },
    #[error("dizin dış vektörlerle kuruldu; yoğun arama için sorgu vektörü verilmeli")]
    NeedsVector,
    #[error("{path}: segment bozuk, gereken onarım: {repairs:?}")]
    Corrupt { path: PathBuf, repairs: Vec<Repair> },
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
