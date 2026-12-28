//! Denetim kaydına yazılmadan önce hassas değerlerin maskelenmesi.

use std::borrow::Cow;

use regex::Regex;
use serde_json::Value;

use crate::policy::RedactConfig;

const MASK: &str = "[MASKELENDI]";

#[derive(Debug)]
pub struct Redactor {
    keys: Vec<String>,
    patterns: Vec<Regex>,
    pub responses: bool,
}

impl Redactor {
    pub fn new(cfg: &RedactConfig) -> Result<Self, String> {
        let patterns = cfg
            .patterns
            .iter()
            .map(|p| Regex::new(p).map_err(|e| format!("maskeleme deseni: {e}")))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            keys: cfg.keys.iter().map(|k| k.to_lowercase()).collect(),
            patterns,
            responses: cfg.responses,
        })
    }

    pub fn text<'a>(&self, s: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(s);
        for p in &self.patterns {
            if let Cow::Owned(s) = p.replace_all(&out, MASK) {
                out = Cow::Owned(s);
            }
        }
        out
    }

    pub fn value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(s).into_owned()),
            Value::Array(a) => a.iter().map(|x| self.value(x)).collect(),
            Value::Object(o) => o
                .iter()
                .map(|(k, x)| {
                    let lower = k.to_lowercase();
                    let hidden = self.keys.iter().any(|s| lower.contains(s));
                    // Anahtarın kendisi de saldırganın denetimindedir.
                    let key = self.text(k).into_owned();
                    (key, if hidden { MASK.into() } else { self.value(x) })
                })
                .collect(),
            other => other.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_nested_keys_and_patterns() {
        let r = Redactor::new(&RedactConfig {
            keys: vec!["password".into()],
            patterns: vec![r"\S+@\S+".into()],
            responses: false,
        })
        .unwrap();
        let v = json!({"a": [{"DB_Password": {"x": 1}}, "yaz a@b.c hemen"], "n": 5, "k@x.y": 1});
        assert_eq!(
            r.value(&v),
            json!({"a": [{"DB_Password": MASK}, format!("yaz {MASK} hemen")], "n": 5, MASK: 1})
        );
    }
}
