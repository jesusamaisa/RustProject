//! YAML politika. Varsayılan ret: listelenmeyen ajan, araç ya da alan kabul edilmez.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::redact::Redactor;

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("politika okunamadı: {0}")]
    Yaml(String),
    #[error("desteklenmeyen politika sürümü: {0}")]
    Version(u32),
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    version: u32,
    server: ServerConfig,
    agents: Vec<RawAgent>,
    #[serde(default)]
    redact: RedactConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Stdio MCP sunucusu: program ve argümanları.
    pub command: Vec<String>,
    /// Alt sürece verilecek ek ortam değişkenleri. Vekilin ortamı aktarılmaz.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
}

fn default_timeout() -> u64 {
    10_000
}

impl ServerConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedactConfig {
    /// Adı bunlardan birini içeren alanların değeri maskelenir (büyük/küçük harf duyarsız).
    #[serde(default)]
    pub keys: Vec<String>,
    /// Metin değerlerinde maskelenecek düzenli ifadeler.
    #[serde(default)]
    pub patterns: Vec<String>,
    /// Araç yanıtlarını da ajana dönmeden önce maskeler.
    #[serde(default)]
    pub responses: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    name: String,
    /// Taşıyıcı belirtecin SHA-256 özeti (onaltılık). Belirtecin kendisi dosyaya yazılmaz.
    token_sha256: String,
    tools: BTreeMap<String, RawRule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    per_minute: u32,
    #[serde(default)]
    require_idempotency_key: bool,
    /// Sunucunun şemasına EK olarak sağlanması gereken JSON Schema.
    arguments: Option<Value>,
}

#[derive(Debug)]
pub struct Rule {
    pub per_minute: u32,
    pub require_idempotency_key: bool,
    pub arguments: Option<Validator>,
}

#[derive(Debug)]
pub struct Agent {
    pub name: String,
    pub tools: BTreeMap<String, Rule>,
}

#[derive(Debug)]
pub struct Policy {
    pub server: ServerConfig,
    pub redactor: Redactor,
    /// Belirteç özeti -> ajan.
    agents: HashMap<String, Arc<Agent>>,
}

pub fn token_hash(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Şemayı derler. Uzak `$ref` çözümü derleme özelliğiyle kapalıdır (SSRF).
pub fn compile(schema: &Value) -> Result<Validator, String> {
    jsonschema::validator_for(schema).map_err(|e| e.to_string())
}

impl Policy {
    pub fn parse(yaml: &str) -> Result<Self, PolicyError> {
        let raw: RawPolicy =
            serde_saphyr::from_str(yaml).map_err(|e| PolicyError::Yaml(e.to_string()))?;
        if raw.version != 1 {
            return Err(PolicyError::Version(raw.version));
        }
        let invalid = |m: String| Err(PolicyError::Invalid(m));
        if raw.server.command.is_empty() || raw.server.timeout_ms == 0 {
            return invalid("`server.command` boş, `timeout_ms` sıfır olamaz".into());
        }
        let mut agents = HashMap::new();
        for a in raw.agents {
            let hash = a.token_sha256.to_ascii_lowercase();
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return invalid(format!(
                    "{}: `token_sha256` 64 onaltılık basamak olmalı",
                    a.name
                ));
            }
            let mut tools = BTreeMap::new();
            for (tool, r) in a.tools {
                let arguments = match r.arguments.as_ref().map(compile).transpose() {
                    Ok(v) => v,
                    Err(e) => return invalid(format!("{}/{tool}: geçersiz şema: {e}", a.name)),
                };
                let rule = Rule {
                    per_minute: r.per_minute,
                    require_idempotency_key: r.require_idempotency_key,
                    arguments,
                };
                tools.insert(tool, rule);
            }
            let name = a.name.clone();
            let agent = Arc::new(Agent {
                name: a.name,
                tools,
            });
            if agents.insert(hash, agent).is_some() {
                return invalid(format!("{name}: belirteç başka bir ajanla aynı"));
            }
        }
        Ok(Self {
            server: raw.server,
            redactor: Redactor::new(&raw.redact).map_err(PolicyError::Invalid)?,
            agents,
        })
    }

    /// Tüm kotaları değiştirir; yalnızca ölçüm aracı kullanır.
    pub fn override_quotas(&mut self, per_minute: u32) {
        for agent in self.agents.values_mut() {
            let agent = Arc::get_mut(agent).expect("politika henüz paylaşılmadı");
            agent
                .tools
                .values_mut()
                .for_each(|r| r.per_minute = per_minute);
        }
    }

    pub fn authenticate(&self, token: &str) -> Option<&Arc<Agent>> {
        self.agents.get(&token_hash(token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "version: 1\nserver: { command: [x] }\n";

    fn agent(extra: &str) -> String {
        let hash = token_hash("t");
        format!("{BASE}agents:\n  - name: a\n    token_sha256: {hash}\n    tools: {{ {extra} }}\n")
    }

    #[test]
    fn typos_and_bad_schemas_refuse_to_load() {
        assert!(Policy::parse(&agent("r: { per_minute: 1 }")).is_ok());
        for bad in [
            agent("r: { per_minut: 1 }"),
            agent("r: { per_minute: 1, argumnets: {} }"),
            agent("r: { per_minute: 1, arguments: { type: yok } }"),
            agent("r: { per_minute: -1 }"),
            format!("{BASE}agents: []\nredakt: {{}}"),
            format!("{BASE}agents: []\nredact: {{ patterns: ['('] }}"),
            "version: 2\nserver: { command: [x] }\nagents: []".into(),
            "version: 1\nserver: { command: [] }\nagents: []".into(),
        ] {
            assert!(Policy::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn remote_schema_references_are_not_fetched() {
        let s = r##"r: { per_minute: 1, arguments: { $ref: "http://127.0.0.1:1/s.json" } }"##;
        assert!(Policy::parse(&agent(s)).is_err());
    }

    #[test]
    fn tokens_are_matched_by_hash() {
        let p = Policy::parse(&agent("")).unwrap();
        assert_eq!(p.authenticate("t").unwrap().name, "a");
        assert!(p.authenticate("T").is_none() && p.authenticate("").is_none());
    }
}
