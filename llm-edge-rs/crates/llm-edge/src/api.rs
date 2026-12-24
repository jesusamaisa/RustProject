//! `/v1/completions` ve işletim uç noktaları.
//!
//! İstek/yanıt biçimi OpenAI "completions" şemasının küçük bir alt kümesidir.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{self, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use edge_core::{Event, GenParams, SubmitError, Summary};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc::Receiver;

use crate::App;
use crate::config::ContextPolicy;

/// `seed` verilmezse de çıktı tekrarlanabilir olsun diye sabit varsayılan.
const DEFAULT_SEED: u64 = 42;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionRequest {
    /// Kabul edilir ama yok sayılır: süreç tek model sunar.
    #[serde(default, rename = "model")]
    _model: Option<String>,
    prompt: String,
    #[serde(default = "default_max_tokens")]
    max_tokens: usize,
    #[serde(default = "default_temperature")]
    temperature: f64,
    top_p: Option<f64>,
    seed: Option<u64>,
    #[serde(default)]
    stream: bool,
}

fn default_max_tokens() -> usize {
    128
}
fn default_temperature() -> f64 {
    0.8
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }
    fn unavailable(code: &'static str, message: &str) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({"error": {"code": self.code, "message": self.message}}));
        let mut res = (self.status, body).into_response();
        if matches!(
            self.status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        res
    }
}

#[derive(Debug, Clone, Serialize)]
struct Usage {
    prompt_tokens: usize,
    completion_tokens: usize,
    /// Bağlama sığmadığı için istemin başından atılan token sayısı.
    truncated_prompt_tokens: usize,
}

/// Yanıtın tüm parçalarında aynı kalan alanlar.
struct Meta {
    id: String,
    model: String,
    seed: u64,
    truncated: usize,
}

impl Meta {
    fn body(&self, text: &str, done: Option<&Summary>) -> serde_json::Value {
        let mut v = json!({
            "id": self.id,
            "object": "text_completion",
            "model": self.model,
            "choices": [{
                "index": 0,
                "text": text,
                "finish_reason": done.map(|s| s.outcome.as_str()),
            }],
        });
        if let Some(s) = done {
            v["seed"] = json!(self.seed);
            v["usage"] = json!(Usage {
                prompt_tokens: s.prompt_tokens,
                completion_tokens: s.completion_tokens,
                truncated_prompt_tokens: self.truncated,
            });
        }
        v
    }
}

pub async fn completions(
    State(app): State<Arc<App>>,
    body: Result<Json<CompletionRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    accept(&app, body).await.inspect_err(|e| {
        app.metrics.rejected.with_label_values(&[e.code]).inc();
    })
}

async fn accept(
    app: &Arc<App>,
    body: Result<Json<CompletionRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(req) =
        body.map_err(|e| ApiError::new(e.status(), "invalid_request", e.body_text()))?;
    validate(&req, app.limits.max_tokens)?;

    let draining = || ApiError::unavailable("draining", "sunucu kapanıyor");
    if app.draining() {
        return Err(draining());
    }
    let scheduler = app
        .scheduler()
        .ok_or_else(|| ApiError::unavailable("not_ready", "model henüz yükleniyor"))?;

    // Uzun istemlerde tokenizasyon async iş parçacığını tutmasın.
    let engine = scheduler.engine().clone();
    let prompt = req.prompt;
    let (engine, tokens) = tokio::task::spawn_blocking(move || {
        let tokens = engine.tokenize(&prompt);
        (engine, tokens)
    })
    .await
    .map_err(|_| internal("tokenizer beklenmedik biçimde durdu"))?;
    if tokens.is_empty() {
        return Err(ApiError::bad_request("`prompt` boş"));
    }
    let (tokens, truncated) = fit_context(
        tokens,
        req.max_tokens,
        engine.info().context_len,
        app.limits.context_policy,
    )?;

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let meta = Meta {
        id: format!("cmpl-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)),
        model: engine.info().name.clone(),
        seed: req.seed.unwrap_or(DEFAULT_SEED),
        truncated,
    };
    let params = GenParams {
        seed: meta.seed,
        temperature: req.temperature,
        top_p: req.top_p,
        max_tokens: req.max_tokens,
    };
    let mut rx = scheduler.submit(tokens, params).map_err(|e| match e {
        SubmitError::QueueFull => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "queue_full",
            "istek kuyruğu dolu",
        ),
        SubmitError::ShuttingDown => draining(),
    })?;

    // Durum kodu ancak slot alınınca belli olur; 200'ü erken göndermeyiz.
    // Zaman aşımında `rx` düşer ve iş kuyruktan çıkarılır.
    match tokio::time::timeout(app.limits.queue_timeout, rx.recv()).await {
        Ok(Some(Event::Started)) => {}
        Ok(_) => return Err(internal("üretim başlatılamadı")),
        Err(_) => {
            return Err(ApiError::unavailable(
                "queue_timeout",
                "kuyrukta bekleme süresi doldu",
            ));
        }
    }

    if req.stream {
        Ok(stream_response(rx, meta))
    } else {
        collect_response(rx, &meta).await
    }
}

fn internal(message: &str) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "engine_error", message)
}

fn validate(req: &CompletionRequest, max_tokens: usize) -> Result<(), ApiError> {
    if req.max_tokens == 0 || req.max_tokens > max_tokens {
        return Err(ApiError::bad_request(format!(
            "`max_tokens` 1..={max_tokens} aralığında olmalı"
        )));
    }
    if !(0.0..=2.0).contains(&req.temperature) {
        return Err(ApiError::bad_request(
            "`temperature` 0..=2 aralığında olmalı",
        ));
    }
    if req.top_p.is_some_and(|p| !(p > 0.0 && p <= 1.0)) {
        return Err(ApiError::bad_request("`top_p` (0, 1] aralığında olmalı"));
    }
    Ok(())
}

/// İstemi bağlama sığdırır; (token'lar, atılan sayı) döner.
///
/// Kesme, ilk token'ı (BOS) ve istemin sonunu korur. Üretime `max_tokens`
/// kadar, ama pencerenin en fazla yarısı kadar yer ayrılır.
fn fit_context(
    mut tokens: Vec<u32>,
    max_tokens: usize,
    context_len: usize,
    policy: ContextPolicy,
) -> Result<(Vec<u32>, usize), ApiError> {
    if tokens.len() < context_len {
        return Ok((tokens, 0));
    }
    if policy == ContextPolicy::Reject {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "context_length_exceeded",
            format!("istem {} token, bağlam {context_len}", tokens.len()),
        ));
    }
    let keep = context_len - max_tokens.min(context_len / 2);
    let dropped = tokens.len() - keep;
    tokens.drain(1..=dropped);
    Ok((tokens, dropped))
}

fn stream_response(rx: Receiver<Event>, meta: Meta) -> Response {
    // None: akış bitti, `[DONE]` da gönderildi.
    let state = Some((rx, meta, false));
    let events = stream::unfold(state, |state| async move {
        let (mut rx, meta, finished) = state?;
        if finished {
            return Some((sse::Event::default().data("[DONE]"), None));
        }
        let (ev, finished) = match rx.recv().await {
            Some(Event::Text(t)) => (data(&meta.body(&t, None)), false),
            Some(Event::Done(s)) => (data(&meta.body("", Some(&s))), true),
            Some(Event::Started) => (sse::Event::default().comment("started"), false),
            Some(Event::Error(message)) => (error_event(&message), true),
            // İşçi haber vermeden kapandı (ör. yavaş istemci kesildi).
            None => (error_event("akış yarıda kesildi"), true),
        };
        Some((ev, Some((rx, meta, finished))))
    });
    let events = futures_util::StreamExt::map(events, Ok::<_, Infallible>);
    Sse::new(events)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response()
}

fn data(v: &serde_json::Value) -> sse::Event {
    // serde_json çıktısı ham satır sonu içermez; `data` panik üretmez.
    sse::Event::default().data(v.to_string())
}

fn error_event(message: &str) -> sse::Event {
    let body = json!({"error": {"code": "engine_error", "message": message}});
    sse::Event::default().event("error").data(body.to_string())
}

async fn collect_response(mut rx: Receiver<Event>, meta: &Meta) -> Result<Response, ApiError> {
    let mut text = String::new();
    loop {
        match rx.recv().await {
            Some(Event::Text(t)) => text.push_str(&t),
            Some(Event::Started) => {}
            Some(Event::Done(s)) => return Ok(Json(meta.body(&text, Some(&s))).into_response()),
            Some(Event::Error(m)) => return Err(internal(&m)),
            None => return Err(internal("üretim yarıda kesildi")),
        }
    }
}

pub async fn readyz(State(app): State<Arc<App>>) -> Response {
    match app.scheduler() {
        _ if app.draining() => (StatusCode::SERVICE_UNAVAILABLE, "draining").into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "loading").into_response(),
        Some(_) => "ready".into_response(),
    }
}

pub async fn metrics(State(app): State<Arc<App>>) -> Response {
    let m = &app.metrics;
    if let Some(s) = app.scheduler() {
        m.queue_depth.set(s.queued() as i64);
        m.active.set(s.active() as i64);
    }
    if let Some(mem) = memory_stats::memory_stats() {
        m.resident_bytes.set(mem.physical_mem as i64);
    }
    match m.render() {
        Ok(body) => ([(header::CONTENT_TYPE, prometheus::TEXT_FORMAT)], body).into_response(),
        Err(e) => internal(&e.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_keeps_bos_and_tail() {
        let (t, dropped) = fit_context((0..100).collect(), 4, 10, ContextPolicy::Truncate).unwrap();
        assert_eq!(t, [0, 95, 96, 97, 98, 99]); // 10 - 4 = 6 token
        assert_eq!(dropped, 94);
    }

    #[test]
    fn truncation_never_starves_the_prompt() {
        let (t, _) = fit_context((0..100).collect(), 1000, 10, ContextPolicy::Truncate).unwrap();
        assert_eq!(t.len(), 5);
    }

    #[test]
    fn fitting_prompt_is_untouched() {
        let (t, dropped) = fit_context((0..9).collect(), 50, 10, ContextPolicy::Reject).unwrap();
        assert_eq!((t.len(), dropped), (9, 0));
        assert!(fit_context((0..10).collect(), 1, 10, ContextPolicy::Reject).is_err());
    }
}
