//! Metinden JSON adaylarını bulma ve anlamı değiştirmeyen söz dizimi onarımı.

use std::fmt;

use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Number, Value};

/// JSON'un metinde nasıl bulunduğu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// Metnin tamamı JSON.
    Whole,
    /// Markdown kod bloğu.
    Fence,
    /// Kapanışı unutulmuş kod bloğu.
    OpenFence,
    /// Düz yazının içinde.
    Embedded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fix {
    TrailingComma,
    LineComment,
    /// `True`, `False`, `None`.
    PythonLiteral,
}

#[derive(Debug, PartialEq)]
pub struct Candidate<'a> {
    pub place: Place,
    pub text: &'a str,
    /// Açılan ayraç metin bitene kadar kapanmadı.
    pub truncated: bool,
}

/// Adayları metindeki sırayla döndürür. Kod bloğu varsa düz yazıya bakılmaz.
pub fn candidates(text: &str) -> Vec<Candidate<'_>> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if parse(text).is_ok() {
        return vec![Candidate {
            place: Place::Whole,
            text,
            truncated: false,
        }];
    }
    // Baştaki ayraç JSON'un kendisidir; içindeki dizgide ``` geçebilir.
    if !text.starts_with(['{', '[']) {
        let mut out = Vec::new();
        for (body, place) in fences(text) {
            objects(body, place, &mut out);
        }
        if !out.is_empty() {
            return out;
        }
    }
    let mut out = Vec::new();
    objects(text, Place::Embedded, &mut out);
    if let [only] = out.as_mut_slice()
        && only.text.len() == text.len()
    {
        only.place = Place::Whole;
    }
    out
}

fn fences(text: &str) -> Vec<(&str, Place)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("```") {
        let body = rest[i + 3..].trim_start_matches(|c: char| c.is_alphanumeric());
        // Satır başındaki kapanış önceliklidir: dizgi içinde de ``` olabilir.
        let end = body.find("\n```").map(|e| (e, e + 4));
        match end.or_else(|| body.find("```").map(|e| (e, e + 3))) {
            Some((end, next)) => {
                out.push((&body[..end], Place::Fence));
                rest = &body[next..];
            }
            None => {
                out.push((body, Place::OpenFence));
                break;
            }
        }
    }
    out
}

/// Ayraçları dengeli en dıştaki nesne ve dizileri toplar.
fn objects<'a>(text: &'a str, place: Place, out: &mut Vec<Candidate<'a>>) {
    let mut at = 0;
    while let Some(i) = text[at..].find(['{', '[']) {
        let start = at + i;
        let len = balanced(&text[start..]);
        out.push(Candidate {
            place,
            text: &text[start..start + len.unwrap_or(text.len() - start)],
            truncated: len.is_none(),
        });
        // Yarım kalan nesnenin içindeki alt nesne, yanıtın kendisi sanılmamalı.
        let Some(len) = len else { return };
        at = start + len;
    }
}

fn balanced(text: &str) -> Option<usize> {
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    for (i, b) in text.bytes().enumerate() {
        if in_string {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Dizgilerin dışındaki yaygın hataları düzeltir. Eksik veri tamamlanmaz.
pub fn fix(text: &str) -> (String, Vec<Fix>) {
    const LITERALS: [(&str, &str); 3] = [("True", "true"), ("False", "false"), ("None", "null")];
    let mut out = String::with_capacity(text.len());
    let mut fixes = Vec::new();
    let mut add = |f: Fix| {
        if !fixes.contains(&f) {
            fixes.push(f);
        }
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let end = string_end(rest);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        if rest.starts_with("//") {
            add(Fix::LineComment);
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        }
        if matches!(c, '}' | ']') && out.trim_end().ends_with(',') {
            out.truncate(out.trim_end().len() - 1);
            add(Fix::TrailingComma);
        }
        if let Some((from, to)) = LITERALS.iter().find(|(f, _)| rest.starts_with(f)) {
            add(Fix::PythonLiteral);
            out.push_str(to);
            rest = &rest[from.len()..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    (out, fixes)
}

/// Tırnakla başlayan metinde dizginin bittiği yer.
fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (i, b) in text.bytes().enumerate().skip(1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

/// `serde_json::from_str` gibi, ama yinelenen anahtarı hata sayar: serde_json
/// sessizce sonuncuyu alır ve modelin çelişkisi görünmez olurdu.
pub fn parse(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str::<Strict>(text).map(|s| s.0)
}

struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(Self)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON değeri")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(Strict(v)) = seq.next_element()? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some((k, Strict(v))) = map.next_entry::<String, Strict>()? {
            if out.contains_key(&k) {
                return Err(A::Error::custom(format!("yinelenen anahtar `{k}`")));
            }
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(Place, &str, bool)> {
        let c = candidates(text);
        c.iter().map(|c| (c.place, c.text, c.truncated)).collect()
    }

    #[test]
    fn finds_json_wherever_the_model_put_it() {
        use Place::*;
        for (text, want) in [
            (r#" {"a":1} "#, (Whole, r#"{"a":1}"#, false)),
            (r#"{"a":1,}"#, (Whole, r#"{"a":1,}"#, false)),
            (
                "Tabii:\n```json\n{\"a\":1}\n```\nİyi günler",
                (Fence, "{\"a\":1}", false),
            ),
            ("```{\"a\":1}```", (Fence, "{\"a\":1}", false)),
            ("```json\n{\"a\":1}", (OpenFence, "{\"a\":1}", false)),
            (
                "Sonuç {\"a\":{\"b\":2}} oldu.",
                (Embedded, "{\"a\":{\"b\":2}}", false),
            ),
            (
                "Sonuç {\"a\":{\"b\":2}, \"c",
                (Embedded, "{\"a\":{\"b\":2}, \"c", true),
            ),
        ] {
            assert_eq!(found(text), [want], "{text}");
        }
        assert!(found("Üzgünüm, yapamam.").is_empty());
    }

    #[test]
    fn braces_and_fences_inside_strings_are_ignored() {
        let t = r#"{"kod":"```\n}{","k":"\"}"} ve devamı"#;
        assert_eq!(found(t)[0].1, r#"{"kod":"```\n}{","k":"\"}"}"#);
    }

    #[test]
    fn fixes_do_not_touch_strings() {
        let (out, fixes) =
            fix("{\"a\": True, // not\n \"b\": \"None, // x,]\", \"c\": [1, 2, ], }");
        let v = parse(&out).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"a": true, "b": "None, // x,]", "c": [1, 2]})
        );
        assert_eq!(
            fixes,
            [Fix::PythonLiteral, Fix::LineComment, Fix::TrailingComma]
        );
    }

    #[test]
    fn duplicate_keys_are_an_error() {
        assert!(
            parse(r#"{"a":1,"a":2}"#)
                .unwrap_err()
                .to_string()
                .contains("`a`")
        );
        assert_eq!(
            parse("[1,-2,0.5,null]").unwrap(),
            serde_json::json!([1, -2, 0.5, null])
        );
    }
}
