//! Karar zinciri: izin -> şema -> idempotency -> kota -> denetim -> çağrı.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use jsonschema::Validator;
use serde_json::{Value, json};

use crate::policy::{Agent, Policy, Rule, compile, token_hash};
use crate::store::{Claim, Store};
use crate::upstream::{CallError, Upstream};

/// Çağrının yapılmama ya da başarısız olma nedeni. `reason` kararlı bir kimliktir.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

struct Tool {
    definition: Value,
    schema: Validator,
}

/// Dakikalık kota: sürekli dolan jeton kovası. Süreç belleğinde tutulur.
struct Bucket {
    tokens: f64,
    at: Instant,
}

pub struct Guard {
    policy: Policy,
    store: Store,
    upstream: Upstream,
    tools: HashMap<String, Tool>,
    buckets: Mutex<HashMap<(String, String), Bucket>>,
}

impl Guard {
    /// Araç sunucusunu başlatıp şemalarını okur; şeması geçersiz araç sunulmaz.
    pub async fn start(policy: Policy, store: Store) -> Result<Arc<Self>, CallError> {
        let upstream = Upstream::new(policy.server.clone());
        let mut tools = HashMap::new();
        for definition in upstream.list_tools().await? {
            let Some(name) = definition["name"].as_str().map(String::from) else {
                continue;
            };
            match compile(&definition["inputSchema"]) {
                Ok(schema) => {
                    tools.insert(name, Tool { definition, schema });
                }
                Err(e) => tracing::warn!(tool = %name, error = %e, "araç atlandı: şema geçersiz"),
            }
        }
        Ok(Arc::new(Self {
            policy,
            store,
            upstream,
            tools,
            buckets: Mutex::default(),
        }))
    }

    pub fn authenticate(&self, token: &str) -> Option<&Arc<Agent>> {
        self.policy.authenticate(token)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn upstream(&self) -> &Upstream {
        &self.upstream
    }

    /// Yalnızca ajanın çağırabileceği araçlar.
    pub fn list_tools(&self, agent: &Agent) -> Vec<&Value> {
        let visible = agent.tools.keys().filter_map(|t| self.tools.get(t));
        visible.map(|t| &t.definition).collect()
    }

    /// Aracı politika altında çağırır. Karar ve çağrı ayrı bir görevde yürür:
    /// istemci bağlantıyı koparsa bile anahtar ve denetim kaydı yarım kalmaz.
    pub async fn call(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        tool: &str,
        args: Value,
        key: Option<String>,
    ) -> Result<Value, Refusal> {
        let (guard, agent, tool) = (self.clone(), agent.clone(), tool.to_owned());
        let task =
            tokio::spawn(async move { guard.decide(&agent, &tool, &args, key.as_deref()).await });
        task.await
            .unwrap_or_else(|e| Err(Refusal::new("internal", e.to_string())))
    }

    async fn decide(
        &self,
        agent: &Agent,
        tool: &str,
        args: &Value,
        key: Option<&str>,
    ) -> Result<Value, Refusal> {
        let shown = self.policy.redactor.value(args);
        let decision = match self.check(agent, tool, args, key) {
            Ok(()) => self.claim(agent, tool, args, key).await,
            Err(r) => Err(r),
        };
        match decision {
            Ok(None) => self.execute(&agent.name, tool, args, &shown, key).await,
            Ok(Some(saved)) => {
                let row = self
                    .store
                    .audit(&agent.name, tool, &shown, "replayed", None);
                row.await.map_err(|e| audit_down(&e))?;
                unpack(saved)
            }
            Err(r) => {
                // Ret kararı, kayıt yazılamasa da geçerlidir.
                let detail = format!("{}: {}", r.reason, self.policy.redactor.text(&r.message));
                let row = self
                    .store
                    .audit(&agent.name, tool, &shown, "denied", Some(&detail));
                if let Err(e) = row.await {
                    tracing::error!(error = %e, "ret kararı denetim kaydına yazılamadı");
                }
                Err(r)
            }
        }
    }

    fn check(
        &self,
        agent: &Agent,
        name: &str,
        args: &Value,
        key: Option<&str>,
    ) -> Result<(), Refusal> {
        // Var olmayan araç ile yasak araç aynı yanıtı alır: araç adları sızmaz.
        let (Some(rule), Some(tool)) = (agent.tools.get(name), self.tools.get(name)) else {
            return Err(Refusal::new("tool_denied", "bu araca izin yok"));
        };
        if let Err(e) = tool.schema.validate(args) {
            return Err(Refusal::new("invalid_arguments", e.to_string()));
        }
        if let Some(Err(e)) = rule.arguments.as_ref().map(|s| s.validate(args)) {
            return Err(Refusal::new("policy_violation", e.to_string()));
        }
        match key {
            None if rule.require_idempotency_key => Err(Refusal::new(
                "idempotency_key_required",
                "bu araç Idempotency-Key ister",
            )),
            Some(k) if k.is_empty() || k.len() > 128 => Err(Refusal::new(
                "invalid_idempotency_key",
                "anahtar 1-128 bayt olmalı",
            )),
            _ => Ok(()),
        }
    }

    /// Anahtarı ve kotayı ayırır. `Some`: önceden tamamlanmış yanıt (kota harcanmaz).
    async fn claim(
        &self,
        agent: &Agent,
        tool: &str,
        args: &Value,
        key: Option<&str>,
    ) -> Result<Option<Value>, Refusal> {
        if let Some(key) = key {
            // serde_json nesneleri sıralı anahtarla yazar: alan sırası özeti değiştirmez.
            let hash = token_hash(&json!([tool, args]).to_string());
            let claim = self.store.claim(&agent.name, key, &hash).await;
            let refusal = match claim.map_err(|e| audit_down(&e))? {
                Claim::Fresh => None,
                Claim::Done(v) => return Ok(Some(v)),
                Claim::Mismatch => Some((
                    "idempotency_mismatch",
                    "anahtar başka bir istekle kullanılmış",
                )),
                Claim::InProgress => Some(("in_progress", "aynı anahtarla bir çağrı sürüyor")),
                Claim::Unknown => Some((
                    "outcome_unknown",
                    "önceki deneme yarıda kesildi; araç çalışmış olabilir, elle denetleyin",
                )),
            };
            if let Some((reason, message)) = refusal {
                return Err(Refusal::new(reason, message));
            }
        }
        if !self.take_quota(agent, tool) {
            if let Some(k) = key
                && let Err(e) = self.store.release(&agent.name, k).await
            {
                tracing::error!(error = %e, "anahtar serbest bırakılamadı");
            }
            return Err(Refusal::new("quota_exceeded", "dakikalık kota doldu"));
        }
        Ok(None)
    }

    fn take_quota(&self, agent: &Agent, tool: &str) -> bool {
        let limit = f64::from(agent.tools.get(tool).map_or(0, |r: &Rule| r.per_minute));
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        let b = buckets
            .entry((agent.name.clone(), tool.to_owned()))
            .or_insert(Bucket {
                tokens: limit,
                at: now,
            });
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * limit / 60.0).min(limit);
        b.at = now;
        let ok = b.tokens >= 1.0;
        if ok {
            b.tokens -= 1.0;
        }
        ok
    }

    async fn execute(
        &self,
        agent: &str,
        tool: &str,
        args: &Value,
        shown: &Value,
        key: Option<&str>,
    ) -> Result<Value, Refusal> {
        // Önce kayıt: yazılamıyorsa araç çağrılmaz.
        let row = match self.store.audit(agent, tool, shown, "pending", None).await {
            Ok(id) => id,
            Err(e) => {
                if let Some(k) = key {
                    let _ = self.store.release(agent, k).await;
                }
                return Err(audit_down(&e));
            }
        };
        let start = Instant::now();
        let result = self.upstream.call_tool(tool, args).await;
        let ms = start.elapsed().as_millis() as i64;

        let redact = |v: Value| match self.policy.redactor.responses {
            true => self.policy.redactor.value(&v),
            false => v,
        };
        // `saved`: kesin yanıt; tekrar denemede aynen döner.
        let (outcome, saved, reply) = match result {
            Ok(v) => {
                let v = redact(v);
                ("ok", Some(json!({"result": v})), Ok(v))
            }
            Err(CallError::Rpc(e)) => {
                let e = redact(e);
                let r = unpack(json!({"error": e}));
                ("tool_error", Some(json!({"error": e})), r)
            }
            Err(e @ CallError::Timeout) => {
                ("timeout", None, Err(Refusal::new("timeout", e.to_string())))
            }
            Err(e) => ("failed", None, {
                let reason = match e {
                    CallError::NotSent(_) => "unavailable",
                    _ => "tool_crashed",
                };
                Err(Refusal::new(reason, e.to_string()))
            }),
        };
        let detail = reply
            .as_ref()
            .err()
            .map(|r| self.policy.redactor.text(&r.message).into_owned());
        let audit = self.store.finish_audit(row, outcome, detail.as_deref(), ms);
        if let Err(e) = audit.await {
            tracing::error!(row, error = %e, "denetim satırı kapatılamadı; 'pending' kaldı");
        }
        if let Some(k) = key {
            let done = match (&saved, &reply) {
                (Some(v), _) => self.store.complete(agent, k, v).await,
                (None, Err(r)) if r.reason == "unavailable" => self.store.release(agent, k).await,
                _ => self.store.mark_unknown(agent, k).await,
            };
            if let Err(e) = done {
                // Satır 'running' kalır: tekrar denemeler aracı yeniden çalıştırmaz.
                tracing::error!(error = %e, "idempotency durumu yazılamadı");
            }
        }
        reply
    }
}

fn unpack(mut saved: Value) -> Result<Value, Refusal> {
    match saved.get_mut("error") {
        Some(e) => {
            let message = e["message"].as_str().unwrap_or("bilinmeyen araç hatası");
            Err(Refusal::new("tool_error", message))
        }
        None => Ok(saved["result"].take()),
    }
}

fn audit_down(e: &sqlx::Error) -> Refusal {
    tracing::error!(error = %e, "denetim deposu yazılamıyor, çağrı reddedildi");
    Refusal::new("audit_unavailable", "denetim deposu kullanılamıyor")
}
