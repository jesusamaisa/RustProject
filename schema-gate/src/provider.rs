//! Model sağlayıcıları.

use std::collections::VecDeque;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
}

impl Message {
    pub fn new(role: &'static str, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub text: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct ProviderError(pub String);

/// Tek bir sohbet tamamlaması. Ağ hatalarında yeniden deneme sağlayıcının işidir;
/// kapı yalnızca geçersiz çıktı için yeniden sorar.
pub trait Provider {
    fn complete(&mut self, messages: &[Message]) -> Result<Completion, ProviderError>;
}

/// Önceden yazılmış yanıtları sırayla veren sahte model. Token sayısı, sözcük sayısıdır.
#[derive(Debug, Default)]
pub struct Scripted {
    replies: VecDeque<String>,
    /// Modele gönderilen istekler.
    pub seen: Vec<Vec<Message>>,
}

impl Scripted {
    pub fn new<S: Into<String>>(replies: impl IntoIterator<Item = S>) -> Self {
        Self {
            replies: replies.into_iter().map(Into::into).collect(),
            seen: Vec::new(),
        }
    }
}

pub fn words(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

impl Provider for Scripted {
    fn complete(&mut self, messages: &[Message]) -> Result<Completion, ProviderError> {
        self.seen.push(messages.to_vec());
        let text = self.replies.pop_front();
        let text = text.ok_or_else(|| ProviderError("yanıt kalmadı".into()))?;
        Ok(Completion {
            prompt_tokens: messages.iter().map(|m| words(&m.content)).sum(),
            completion_tokens: words(&text),
            text,
        })
    }
}

/// OpenAI uyumlu `/v1/chat/completions` ucu.
#[cfg(feature = "http")]
pub struct OpenAi {
    agent: ureq::Agent,
    pub url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub max_tokens: u32,
    pub seed: u64,
}

#[cfg(feature = "http")]
impl OpenAi {
    pub fn new(url: String, model: String, timeout: std::time::Duration) -> Self {
        let config = ureq::Agent::config_builder().timeout_global(Some(timeout));
        Self {
            agent: config.build().into(),
            url,
            model,
            api_key: None,
            max_tokens: 400,
            seed: 42,
        }
    }
}

#[cfg(feature = "http")]
impl Provider for OpenAi {
    fn complete(&mut self, messages: &[Message]) -> Result<Completion, ProviderError> {
        let fail = |e: ureq::Error| ProviderError(e.to_string());
        let mut req = self.agent.post(&self.url);
        if let Some(k) = &self.api_key {
            req = req.header("authorization", format!("Bearer {k}"));
        }
        let body = serde_json::json!({
            "model": self.model,
            "messages": messages,
            "temperature": 0,
            "seed": self.seed,
            "max_tokens": self.max_tokens,
        });
        let mut resp = req.send_json(body).map_err(fail)?;
        let v: serde_json::Value = resp.body_mut().read_json().map_err(fail)?;
        let text = v["choices"][0]["message"]["content"].as_str();
        Ok(Completion {
            text: text
                .ok_or_else(|| ProviderError("yanıtta `message.content` yok".into()))?
                .into(),
            prompt_tokens: v["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            completion_tokens: v["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        })
    }
}
