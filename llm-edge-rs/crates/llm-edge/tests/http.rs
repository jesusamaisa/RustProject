//! Gerçek TCP soketi üzerinden uçtan uca testler.

use std::sync::Arc;
use std::time::{Duration, Instant};

use edge_core::mock::{MockConfig, MockEngine};
use edge_core::{Engine, SchedulerConfig};
use llm_edge::config::{ContextPolicy, Limits};
use llm_edge::{App, router};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};

struct Server {
    url: String,
    app: Arc<App>,
    http: Client,
}

async fn listen(limits: Limits) -> Server {
    let app = App::new(limits);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let r = router(app.clone());
    tokio::spawn(async move { axum::serve(l, r).await });
    Server {
        url,
        app,
        http: Client::new(),
    }
}

fn mock(decode_ms: u64) -> Arc<dyn Engine> {
    Arc::new(MockEngine::new(MockConfig {
        context_len: 64,
        prefill_per_token: Duration::ZERO,
        decode_per_token: Duration::from_millis(decode_ms),
    }))
}

/// 1 slot, 1 kişilik kuyruk.
async fn tight(decode_ms: u64, limits: Limits) -> Server {
    let s = listen(limits).await;
    let cfg = SchedulerConfig {
        slots: 1,
        queue_capacity: 1,
        ..Default::default()
    };
    s.app.attach(mock(decode_ms), cfg).unwrap();
    s
}

impl Server {
    async fn post(&self, body: Value) -> Response {
        self.http
            .post(format!("{}/v1/completions", self.url))
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn text(&self, body: Value) -> String {
        let r = self.post(body).await;
        assert_eq!(r.status(), StatusCode::OK);
        let v: Value = r.json().await.unwrap();
        v["choices"][0]["text"].as_str().unwrap().to_owned()
    }

    async fn get(&self, path: &str) -> (StatusCode, String) {
        let url = format!("{}{path}", self.url);
        let r = self.http.get(url).send().await.unwrap();
        (r.status(), r.text().await.unwrap())
    }

    /// `line` metriklerde görünene kadar bekler.
    async fn wait_metric(&self, line: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let m = self.get("/metrics").await.1;
            if m.lines().any(|l| l == line) {
                return;
            }
            assert!(Instant::now() < end, "`{line}` görünmedi:\n{m}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

async fn error_code(r: Response) -> String {
    let v: Value = r.json().await.unwrap();
    v["error"]["code"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_and_json_responses_agree() {
    let s = tight(0, Limits::default()).await;
    let req = json!({"prompt": "bir iki", "max_tokens": 8, "seed": 5});
    let whole = s.text(req.clone()).await;

    let mut streaming = req;
    streaming["stream"] = json!(true);
    let r = s.post(streaming).await;
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    let body = r.text().await.unwrap();
    let data: Vec<&str> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .collect();
    assert_eq!(data.last(), Some(&"[DONE]"));
    let chunks: Vec<Value> = data[..data.len() - 1]
        .iter()
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let joined: String = chunks
        .iter()
        .map(|c| c["choices"][0]["text"].as_str().unwrap())
        .collect();
    assert_eq!(joined, whole);
    let last = chunks.last().unwrap();
    assert_eq!(last["choices"][0]["finish_reason"], "length");
    assert_eq!(last["usage"]["completion_tokens"], 8);
    assert_eq!(last["seed"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn full_queue_is_429_with_retry_after() {
    let s = tight(20, Limits::default()).await;
    let long = json!({"prompt": "a", "max_tokens": 50, "stream": true});
    let _running = s.post(long.clone()).await; // başlıklar geldi: slot dolu
    let waiting = tokio::spawn({
        let (http, url) = (s.http.clone(), format!("{}/v1/completions", s.url));
        async move { http.post(url).json(&long).send().await }
    });
    s.wait_metric("edge_queue_depth 1").await;

    let r = s.post(json!({"prompt": "c"})).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.headers()["retry-after"], "1");
    assert_eq!(error_code(r).await, "queue_full");
    s.wait_metric(r#"edge_rejected_total{reason="queue_full"} 1"#)
        .await;
    waiting.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_too_long_for_a_slot_is_503() {
    let limits = Limits {
        queue_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let s = tight(20, limits).await;
    let _running = s
        .post(json!({"prompt": "a", "max_tokens": 50, "stream": true}))
        .await;
    let r = s.post(json!({"prompt": "b"})).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(r).await, "queue_timeout");
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnect_cancels_work_and_frees_the_slot() {
    let s = tight(20, Limits::default()).await;
    let mut r = s
        .post(json!({"prompt": "a", "max_tokens": 60, "stream": true}))
        .await;
    r.chunk().await.unwrap();
    drop(r); // bağlantı kapanır; 60 token ~1,2 sn sürerdi
    let t = Instant::now();
    s.wait_metric(r#"edge_jobs_total{outcome="cancelled"} 1"#)
        .await;
    assert!(
        t.elapsed() < Duration::from_millis(900),
        "{:?}",
        t.elapsed()
    );
    s.wait_metric("edge_active_requests 0").await;
    assert_eq!(
        s.post(json!({"prompt": "b", "max_tokens": 1}))
            .await
            .status(),
        StatusCode::OK
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn long_prompt_is_truncated_or_rejected_by_policy() {
    let prompt = "kelime ".repeat(100); // bağlam 64
    let req = json!({"prompt": prompt, "max_tokens": 10});

    let s = tight(0, Limits::default()).await;
    let v: Value = s.post(req.clone()).await.json().await.unwrap();
    assert_eq!(v["usage"]["prompt_tokens"], 54);
    assert_eq!(v["usage"]["truncated_prompt_tokens"], 46);
    assert_eq!(v["usage"]["completion_tokens"], 10);

    let limits = Limits {
        context_policy: ContextPolicy::Reject,
        ..Default::default()
    };
    let s = tight(0, limits).await;
    let r = s.post(req).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "context_length_exceeded");
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_requests_are_4xx_json() {
    let s = tight(0, Limits::default()).await;
    for body in [
        json!({}),
        json!({"prompt": ""}),
        json!({"prompt": "a", "max_tokens": 0}),
        json!({"prompt": "a", "max_tokens": 1_000_000}),
        json!({"prompt": "a", "temperature": -1}),
        json!({"prompt": "a", "top_p": 0}),
        json!({"prompt": "a", "bilinmeyen": 1}),
    ] {
        let r = s.post(body.clone()).await;
        assert!(r.status().is_client_error(), "{body} -> {}", r.status());
        assert_eq!(error_code(r).await, "invalid_request", "{body}");
    }
    let r = s.post(json!({"prompt": "x".repeat(2 << 20)})).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test(flavor = "multi_thread")]
async fn readiness_follows_the_lifecycle() {
    let s = listen(Limits::default()).await;
    assert_eq!(s.get("/healthz").await.0, StatusCode::OK);
    assert_eq!(s.get("/readyz").await.1, "loading");
    let r = s.post(json!({"prompt": "a"})).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(r).await, "not_ready");

    s.app.attach(mock(0), SchedulerConfig::default()).unwrap();
    assert_eq!(s.get("/readyz").await, (StatusCode::OK, "ready".into()));

    s.app.begin_drain();
    assert_eq!(s.get("/readyz").await.1, "draining");
    let r = s.post(json!({"prompt": "a"})).await;
    assert_eq!(error_code(r).await, "draining");
}

/// Gerçek candle çıkarımı, HTTP üzerinden, eşzamanlı yük altında.
#[cfg(feature = "candle")]
#[tokio::test(flavor = "multi_thread")]
async fn gguf_output_is_reproducible_under_concurrency() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("http.gguf");
    edge_core::tiny::write_tiny_gguf(&path, 42).unwrap();
    let engine = edge_core::gguf::GgufEngine::load(&path, None).unwrap();
    let s = listen(Limits::default()).await;
    let cfg = SchedulerConfig {
        slots: 4,
        ..Default::default()
    };
    s.app.attach(Arc::new(engine), cfg).unwrap();

    let req = |i: usize| json!({"prompt": "abc ".repeat(i + 1), "max_tokens": 16, "seed": 9});
    let mut alone = Vec::new();
    for i in 0..4 {
        alone.push(s.text(req(i)).await);
    }
    let together = tokio::join!(
        s.text(req(0)),
        s.text(req(1)),
        s.text(req(2)),
        s.text(req(3))
    );
    assert_eq!(alone, [together.0, together.1, together.2, together.3]);
}
