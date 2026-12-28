//! Stdio MCP sunucusuyla konuşan istemci.
//!
//! Tek alt süreç, sıralı çağrılar. Zaman aşımında süreç öldürülür; sonraki
//! çağrı yenisini başlatır. Böylece takılan bir araç sonrakileri kilitlemez.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::policy::ServerConfig;

const MAX_RESPONSE: usize = 4 << 20;
/// Bunlar olmadan çoğu program başlamaz; gizli değer taşımazlar.
const INHERITED_ENV: [&str; 5] = ["PATH", "SystemRoot", "TEMP", "TMP", "HOME"];

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// İstek araca ulaşmadı; yeniden denemek güvenlidir.
    #[error("araç sunucusuna ulaşılamadı: {0}")]
    NotSent(String),
    /// Araç çalışmış olabilir de olmayabilir de.
    #[error("araç zaman aşımına uğradı, süreç sonlandırıldı")]
    Timeout,
    #[error("araç sunucusu yanıt vermeden kapandı: {0}")]
    Broken(String),
    /// Sunucunun kendi JSON-RPC hatası: kesin bir yanıt.
    #[error("araç hatası: {0}")]
    Rpc(Value),
}

struct Conn {
    /// `kill_on_drop` ile başlatılır.
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

pub struct Upstream {
    cfg: ServerConfig,
    conn: Mutex<Option<Conn>>,
}

impl Upstream {
    pub fn new(cfg: ServerConfig) -> Self {
        Self {
            cfg,
            conn: Mutex::new(None),
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<Value>, CallError> {
        let mut r = self.request("tools/list", json!({})).await?;
        match r.get_mut("tools").map(Value::take) {
            Some(Value::Array(a)) => Ok(a),
            _ => Err(CallError::Broken("`tools` listesi yok".into())),
        }
    }

    pub async fn call_tool(&self, name: &str, args: &Value) -> Result<Value, CallError> {
        let params = json!({"name": name, "arguments": args});
        self.request("tools/call", params).await
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, CallError> {
        let limit = self.cfg.timeout();
        let mut slot = timeout(limit, self.conn.lock())
            .await
            .map_err(|_| CallError::NotSent("araç meşgul".into()))?;
        // Boştayken ölen süreç: istek hiç gönderilmeden yenilenir.
        if slot
            .as_mut()
            .is_some_and(|c| !matches!(c.child.try_wait(), Ok(None)))
        {
            *slot = None;
        }
        if slot.is_none() {
            *slot = Some(self.connect(limit).await?);
        }
        let conn = slot.as_mut().expect("bağlantı az önce kuruldu");
        let result = match timeout(limit, conn.request(method, params)).await {
            Ok(r) => r,
            Err(_) => Err(CallError::Timeout),
        };
        if matches!(result, Err(CallError::Timeout | CallError::Broken(_)))
            && let Some(mut dead) = slot.take()
        {
            // Öldürüp bitmesini bekle: dönen "zaman aşımı" yanıtı, sürecin
            // artık iş yapmadığı anlamına gelsin.
            if let Err(e) = dead.child.kill().await {
                tracing::error!(error = %e, "araç süreci sonlandırılamadı");
            }
        }
        result
    }

    async fn connect(&self, limit: Duration) -> Result<Conn, CallError> {
        let not_sent = |e: &dyn std::fmt::Display| CallError::NotSent(e.to_string());
        let inherited = INHERITED_ENV
            .iter()
            .filter_map(|k| Some((*k, std::env::var_os(k)?)));
        let mut child = Command::new(&self.cfg.command[0])
            .args(&self.cfg.command[1..])
            .env_clear()
            .envs(inherited)
            .envs(&self.cfg.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| not_sent(&e))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(CallError::NotSent("alt süreç boruları açılamadı".into()));
        };
        let mut conn = Conn {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
        };
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "mcp-guard", "version": env!("CARGO_PKG_VERSION")},
        });
        timeout(limit, async {
            conn.request("initialize", hello).await?;
            let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            conn.send(&note).await
        })
        .await
        .map_err(|e| not_sent(&e))?
        .map_err(|e| not_sent(&e))?;
        Ok(conn)
    }
}

impl Conn {
    async fn send(&mut self, v: &Value) -> Result<(), CallError> {
        let broken = |e: std::io::Error| CallError::Broken(e.to_string());
        let line = format!("{v}\n");
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(broken)?;
        self.stdin.flush().await.map_err(broken)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        loop {
            let line = self.read_line().await?;
            let mut v: Value = serde_json::from_slice(&line)
                .map_err(|e| CallError::Broken(format!("geçersiz JSON: {e}")))?;
            // Bildirimler ve sunucudan gelen istekler atlanır.
            if v["id"] != id || v.get("method").is_some() {
                continue;
            }
            if let Some(e) = v.get_mut("error") {
                return Err(CallError::Rpc(e.take()));
            }
            return Ok(v["result"].take());
        }
    }

    async fn read_line(&mut self) -> Result<Vec<u8>, CallError> {
        let mut out = Vec::new();
        loop {
            let buf = self
                .stdout
                .fill_buf()
                .await
                .map_err(|e| CallError::Broken(e.to_string()))?;
            if buf.is_empty() {
                return Err(CallError::Broken("çıkış kapandı".into()));
            }
            let nl = buf.iter().position(|b| *b == b'\n');
            let n = nl.unwrap_or(buf.len());
            if out.len() + n > MAX_RESPONSE {
                return Err(CallError::Broken("yanıt boyut sınırını aştı".into()));
            }
            out.extend_from_slice(&buf[..n]);
            self.stdout.consume(n + usize::from(nl.is_some()));
            if nl.is_some() {
                return Ok(out);
            }
        }
    }
}
