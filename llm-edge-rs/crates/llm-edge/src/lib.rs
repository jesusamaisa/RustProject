//! HTTP katmanı: uç noktalar, hata eşlemesi ve metrikler.

pub mod api;
pub mod config;
pub mod metrics;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use edge_core::{Engine, Scheduler, SchedulerConfig};

use crate::config::Limits;
use crate::metrics::Metrics;

/// Uç noktaların paylaştığı durum. Model yüklenene kadar `scheduler` boştur.
pub struct App {
    pub limits: Limits,
    pub metrics: Arc<Metrics>,
    scheduler: OnceLock<Scheduler>,
    draining: AtomicBool,
}

impl App {
    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            metrics: Arc::new(Metrics::new()),
            scheduler: OnceLock::new(),
            draining: AtomicBool::new(false),
        })
    }

    /// Motoru bağlar ve servisi "hazır" yapar. En fazla bir kez çağrılmalıdır.
    pub fn attach(&self, engine: Arc<dyn Engine>, cfg: SchedulerConfig) -> std::io::Result<()> {
        self.metrics
            .kv_bytes_per_token
            .set(engine.info().kv_bytes_per_token as i64);
        let scheduler = Scheduler::new(engine, cfg, self.metrics.clone())?;
        if self.draining() {
            scheduler.shutdown();
        }
        assert!(
            self.scheduler.set(scheduler).is_ok(),
            "motor zaten bağlandı"
        );
        Ok(())
    }

    /// Yeni istekleri reddetmeye başlar; kabul edilmiş işler tamamlanır.
    pub fn begin_drain(&self) {
        self.draining.store(true, Ordering::Release);
        if let Some(s) = self.scheduler.get() {
            s.shutdown();
        }
    }

    pub fn draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub fn scheduler(&self) -> Option<&Scheduler> {
        self.scheduler.get()
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/v1/completions", post(api::completions))
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(api::readyz))
        .route("/metrics", get(api::metrics))
        .layer(DefaultBodyLimit::max(app.limits.max_body_bytes))
        .with_state(app)
}
