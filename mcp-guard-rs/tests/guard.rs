use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mcp_guard::policy::token_hash;
use mcp_guard::{Guard, Policy, Store, http};
use serde_json::{Value, json};

struct Fixture {
    guard: Arc<Guard>,
    dir: tempfile::TempDir,
}

fn policy(log: &std::path::Path, timeout_ms: u64) -> String {
    let tools = [
        ("read_file", "per_minute: 1000"),
        (
            "send_payment",
            "per_minute: 1000, require_idempotency_key: true",
        ),
        ("sleep", "per_minute: 1000"),
        ("fail", "per_minute: 1000"),
        ("crash", "per_minute: 1000"),
        ("env", "per_minute: 2"),
    ];
    let tools: String = tools
        .iter()
        .map(|(t, r)| format!("      {t}: {{ {r} }}\n"))
        .collect();
    format!(
        "version: 1\nserver:\n  command: ['{}']\n  timeout_ms: {timeout_ms}\n  env: {{ FAKE_TOOLS_LOG: '{}' }}\n\
         agents:\n  - name: a\n    token_sha256: {}\n    tools:\n{tools}\
         \x20 - name: b\n    token_sha256: {}\n    tools: {{ sleep: {{ per_minute: 1000 }} }}\n\
         redact:\n  keys: [api_key]\n  patterns: ['[a-z.]+@[a-z.]+']\n  responses: true\n",
        env!("CARGO_BIN_EXE_fake-tools"),
        log.display(),
        token_hash("a"),
        token_hash("b"),
    )
}

impl Fixture {
    async fn new(timeout_ms: u64) -> Self {
        Self::reopen(tempfile::tempdir().unwrap(), timeout_ms).await
    }

    async fn reopen(dir: tempfile::TempDir, timeout_ms: u64) -> Self {
        let p = Policy::parse(&policy(&dir.path().join("log"), timeout_ms)).unwrap();
        let store = Store::open(&dir.path().join("g.db")).await.unwrap();
        let guard = Guard::start(p, store).await.unwrap();
        Self { guard, dir }
    }

    async fn call(
        &self,
        tool: &str,
        args: Value,
        key: Option<&str>,
    ) -> Result<Value, &'static str> {
        let a = self.guard.authenticate("a").unwrap();
        let r = self.guard.call(a, tool, args, key.map(String::from)).await;
        r.map_err(|e| e.reason)
    }

    async fn pay(&self, amount: u32, key: &str) -> Result<Value, &'static str> {
        let args = json!({"to": "x", "amount": amount, "api_key": "cok-gizli"});
        self.call("send_payment", args, Some(key)).await
    }

    /// Aracın gerçekten kaç kez çalıştığı.
    fn payments(&self) -> usize {
        let path: PathBuf = self.dir.path().join("log");
        std::fs::read_to_string(path).map_or(0, |s| s.lines().count())
    }

    async fn outcomes(&self) -> Vec<(String, i64)> {
        self.guard.store().outcomes().await.unwrap()
    }
}

#[tokio::test]
async fn repeated_key_runs_the_tool_once() {
    let f = Fixture::new(5000).await;
    let first = f.pay(10, "k").await.unwrap();
    assert_eq!(f.pay(10, "k").await.unwrap(), first);
    assert_eq!(f.pay(11, "k").await, Err("idempotency_mismatch"));
    assert_eq!(f.payments(), 1);
    f.pay(10, "k2").await.unwrap();
    assert_eq!(f.payments(), 2);
}

#[tokio::test]
async fn concurrent_duplicates_run_the_tool_once() {
    let f = Fixture::new(5000).await;
    let (a, b, c) = tokio::join!(f.pay(1, "k"), f.pay(1, "k"), f.pay(1, "k"));
    let all = [a, b, c];
    assert!(all.iter().any(Result::is_ok));
    assert!(all.iter().all(|r| matches!(r, Ok(_) | Err("in_progress"))));
    assert_eq!(f.payments(), 1);
}

#[tokio::test]
async fn replay_survives_restart() {
    let f = Fixture::new(5000).await;
    let first = f.pay(10, "k").await.unwrap();
    f.guard.store().close().await;
    let f = Fixture::reopen(f.dir, 5000).await;
    assert_eq!(f.pay(10, "k").await.unwrap(), first);
    assert_eq!(f.payments(), 1);
}

#[tokio::test]
async fn timeout_kills_the_process_and_next_call_recovers() {
    let f = Fixture::new(400).await;
    let t = Instant::now();
    let slow = json!({"ms": 10_000});
    assert_eq!(
        f.call("sleep", slow.clone(), Some("k")).await,
        Err("timeout")
    );
    assert!(t.elapsed() < Duration::from_secs(3));
    // Sonuç bilinmiyor: aynı anahtar aracı yeniden çalıştırmaz.
    assert_eq!(
        f.call("sleep", slow, Some("k")).await,
        Err("outcome_unknown")
    );
    assert!(f.call("sleep", json!({"ms": 0}), None).await.is_ok());
    let want = [("denied", 1), ("ok", 1), ("timeout", 1)];
    assert_eq!(f.outcomes().await, want.map(|(o, n)| (o.to_string(), n)));
}

#[tokio::test]
async fn crash_and_tool_error_are_distinguished() {
    let f = Fixture::new(5000).await;
    assert_eq!(
        f.call("crash", json!({}), Some("c")).await,
        Err("tool_crashed")
    );
    assert_eq!(
        f.call("crash", json!({}), Some("c")).await,
        Err("outcome_unknown")
    );
    // Aracın kendi hatası kesin bir yanıttır ve aynen yinelenir.
    assert_eq!(
        f.call("fail", json!({}), Some("f")).await,
        Err("tool_error")
    );
    assert_eq!(
        f.call("fail", json!({}), Some("f")).await,
        Err("tool_error")
    );
    assert!(f.outcomes().await.contains(&("replayed".into(), 1)));
}

#[tokio::test]
async fn audit_failure_blocks_the_call() {
    let f = Fixture::new(5000).await;
    f.guard.store().close().await;
    let path = json!({"path": "p"});
    assert_eq!(
        f.call("read_file", path, None).await,
        Err("audit_unavailable")
    );
    assert_eq!(f.pay(1, "k").await, Err("audit_unavailable"));
    assert_eq!(f.payments(), 0);
}

#[tokio::test]
async fn quota_is_per_tool_and_replays_are_free() {
    let f = Fixture::new(5000).await;
    let env = |key| f.call("env", json!({}), key);
    assert!(env(Some("k")).await.is_ok());
    for _ in 0..5 {
        assert!(env(Some("k")).await.is_ok());
    }
    assert!(env(None).await.is_ok());
    assert_eq!(env(Some("k2")).await, Err("quota_exceeded"));
    // Kotaya takılan anahtar kilitli kalmaz.
    assert_eq!(env(Some("k2")).await, Err("quota_exceeded"));
    assert!(f.call("sleep", json!({"ms": 0}), None).await.is_ok());
}

#[tokio::test]
async fn secrets_stay_out_of_audit_child_env_and_replies() {
    let f = Fixture::new(5000).await;
    f.pay(1, "k").await.unwrap();
    let reply = f
        .call("read_file", json!({"path": "veli@example.com"}), None)
        .await;
    let reply = reply.unwrap().to_string();
    assert!(!reply.contains("@example.com"), "{reply}");
    let rows = f.guard.store().arguments().await.unwrap().join("\n");
    assert!(rows.contains("send") || rows.contains("amount"));
    assert!(
        !rows.contains("cok-gizli") && !rows.contains("veli@"),
        "{rows}"
    );
    // Cargo'nun test sürecine verdiği değişkenler araca geçmemeli.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let env = f.call("env", json!({}), None).await.unwrap().to_string();
    assert!(
        env.contains("FAKE_TOOLS_LOG") && !env.contains("CARGO"),
        "{env}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn http_authenticates_filters_and_survives_disconnects() {
    let f = Fixture::new(5000).await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", l.local_addr().unwrap());
    let app = http::router(f.guard.clone(), 2);
    tokio::spawn(async move { axum::serve(l, app).await });
    let http = reqwest::Client::new();
    let post = |token: &str, body: Value| http.post(&url).bearer_auth(token).json(&body).send();
    let rpc = |method: &str, params: Value| json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});

    assert_eq!(
        post("x", rpc("ping", json!({}))).await.unwrap().status(),
        401
    );
    let no_id = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(post("a", no_id).await.unwrap().status(), 202);

    let v: Value = post("b", rpc("tools/list", json!({})))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(v["result"]["tools"][0]["name"], "sleep");

    let denied = rpc(
        "tools/call",
        json!({"name": "read_file", "arguments": {"path": "p"}}),
    );
    let v: Value = post("b", denied).await.unwrap().json().await.unwrap();
    assert_eq!(v["error"]["data"]["reason"], "tool_denied");
    for bad in [
        json!([1, 2]),
        rpc("tools/call", json!([])),
        rpc("yok", json!({})),
    ] {
        let v: Value = post("a", bad).await.unwrap().json().await.unwrap();
        assert!(v["error"].is_object(), "{v}");
    }

    // İstemci vazgeçse de denetim satırı kapanır.
    let slow = rpc(
        "tools/call",
        json!({"name": "sleep", "arguments": {"ms": 300}}),
    );
    let cut = tokio::time::timeout(Duration::from_millis(80), post("a", slow)).await;
    assert!(cut.is_err());
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(f.outcomes().await.contains(&("ok".into(), 1)));

    // Sınır 2: eşzamanlı 6 yavaş çağrıdan fazlası hemen 503 alır.
    let slow = || {
        post(
            "a",
            rpc(
                "tools/call",
                json!({"name": "sleep", "arguments": {"ms": 200}}),
            ),
        )
    };
    let r = tokio::join!(slow(), slow(), slow(), slow(), slow(), slow());
    let codes = [r.0, r.1, r.2, r.3, r.4, r.5].map(|x| x.unwrap().status().as_u16());
    assert!(codes.contains(&503) && codes.contains(&200), "{codes:?}");
}

#[tokio::test]
async fn restart_marks_unfinished_work_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("g.db");
    // Süreç, kaydı açtıktan sonra ve sonucu yazmadan önce ölmüş gibi.
    let store = Store::open(&path).await.unwrap();
    store
        .audit("a", "t", &json!({}), "pending", None)
        .await
        .unwrap();
    store.claim("a", "k", "h").await.unwrap();
    store.close().await;
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.outcomes().await.unwrap(), [("interrupted".into(), 1)]);
    let again = store.claim("a", "k", "h").await.unwrap();
    assert_eq!(again, mcp_guard::store::Claim::Unknown);
}
