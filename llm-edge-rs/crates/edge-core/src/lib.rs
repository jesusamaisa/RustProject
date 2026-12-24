//! `llm-edge` çekirdeği: HTTP'den habersiz motor soyutlaması ve zamanlayıcı.

pub mod engine;
#[cfg(feature = "candle")]
pub mod gguf;
pub mod mock;
pub mod scheduler;
pub mod spm;
#[cfg(feature = "candle")]
pub mod tiny;
pub mod utf8;

pub use engine::{Engine, EngineError, EngineInfo, GenParams, Session, Step};
pub use scheduler::{
    Event, JobReport, Observer, Outcome, Scheduler, SchedulerConfig, SubmitError, Summary,
};

/// SplitMix64: mock motoru ve test modeli için bağımlılıksız, platformdan bağımsız RNG.
pub(crate) fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
