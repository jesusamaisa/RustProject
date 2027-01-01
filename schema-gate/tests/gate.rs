use schema_gate::extract::{Fix, Place};
use schema_gate::provider::Scripted;
use schema_gate::{Cause, Class, Gate, ProviderError};
use serde_json::{Value, json};

fn gate() -> Gate {
    Gate::new(serde_json::from_str(include_str!("../data/schema.json")).unwrap()).unwrap()
}

fn good() -> Value {
    json!({"kategori": "kargo", "siparis_no": "TR-123456", "tutar_tl": null,
           "iade_istiyor": false, "ozet": "Kargo gecikti"})
}

fn with(key: &str, value: Value) -> String {
    let mut v = good();
    v[key] = value;
    v.to_string()
}

fn without(key: &str) -> String {
    let mut v = good();
    v.as_object_mut().unwrap().remove(key);
    v.to_string()
}

#[test]
fn every_violation_gets_its_class() {
    let g = gate();
    let ok = good().to_string();
    let cases = [
        ("Üzgünüm, yardımcı olamam.".to_string(), Class::NoJson, ""),
        (ok.replace(':', " "), Class::Syntax, ""),
        (ok[..ok.len() - 5].to_string(), Class::Truncated, ""),
        (
            format!("{ok}\n{}", with("iade_istiyor", json!(true))),
            Class::Ambiguous,
            "",
        ),
        (" ".repeat(70_000), Class::TooLarge, ""),
        (without("ozet"), Class::MissingField, ""),
        (with("not", json!(1)), Class::UnexpectedField, ""),
        (
            with("iade_istiyor", json!("evet")),
            Class::WrongType,
            "/iade_istiyor",
        ),
        (
            with("kategori", json!("şikayet")),
            Class::NotAllowed,
            "/kategori",
        ),
        (with("tutar_tl", json!(-1)), Class::OutOfRange, "/tutar_tl"),
        (with("ozet", json!("kısa")), Class::OutOfRange, "/ozet"),
        (
            with("siparis_no", json!("123")),
            Class::Pattern,
            "/siparis_no",
        ),
    ];
    for (text, class, path) in cases {
        let (value, a) = g.check(&text);
        assert!(value.is_none(), "{text}");
        let got: Vec<_> = a
            .violations
            .iter()
            .map(|v| (v.class, v.path.as_str()))
            .collect();
        assert_eq!(got, [(class, path)], "{text}");
    }
}

#[test]
fn broken_markdown_is_recovered_without_asking_again() {
    let ok = good().to_string();
    for (text, place, fixes) in [
        (ok.clone(), Place::Whole, vec![]),
        (
            format!("Tabii!\n```json\n{ok}\n```\nBaşka?"),
            Place::Fence,
            vec![],
        ),
        (format!("```json\n{ok}"), Place::OpenFence, vec![]),
        (
            format!("Sonuç: {ok} Umarım yardımcı olur."),
            Place::Embedded,
            vec![],
        ),
        (
            ok.replace('}', ",}"),
            Place::Whole,
            vec![Fix::TrailingComma],
        ),
        (
            ok.replace("false", "False"),
            Place::Whole,
            vec![Fix::PythonLiteral],
        ),
        // Aynı yanıtın yinelenmesi belirsizlik değildir.
        (format!("{ok}\n\n{ok}"), Place::Embedded, vec![]),
    ] {
        let mut m = Scripted::new([text.clone()]);
        let a = gate()
            .run(&mut m, "x")
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(a.value, good());
        let first = &a.record.attempts[0];
        assert_eq!((first.place, &first.fixes), (Some(place), &fixes), "{text}");
        assert_eq!(a.record.extra_tokens(), 0);
    }
}

#[test]
fn inner_object_of_truncated_output_is_not_mistaken_for_the_answer() {
    let g = Gate::new(json!({"type": "object"})).unwrap();
    let (value, a) = g.check(r#"Yanıt: {"talep": {"no": 1}, "ozet": "yar"#);
    assert!(value.is_none());
    assert_eq!(a.violations[0].class, Class::Truncated);
}

#[test]
fn repair_prompt_names_the_errors_and_does_not_grow() {
    let bad = [with("kategori", json!("a")), with("kategori", json!("b"))];
    let mut m = Scripted::new([bad[0].clone(), bad[1].clone(), good().to_string()]);
    let a = gate().run(&mut m, "Kargom gelmedi").unwrap();
    assert_eq!(a.record.attempts.len(), 3);
    let first = &a.record.attempts[0];
    let first = first.prompt_tokens + first.completion_tokens;
    assert_eq!(a.record.extra_tokens() + first, a.record.total_tokens());
    assert_eq!(m.seen[0].len(), 2);
    for (i, seen) in m.seen[1..].iter().enumerate() {
        assert_eq!(seen.len(), 3);
        let repair = &seen[2].content;
        assert!(
            repair.contains("- /kategori: ") && repair.contains(&bad[i]),
            "{repair}"
        );
        assert!(!repair.contains(&bad[1 - i]));
    }
}

#[test]
fn retries_are_bounded() {
    let mut g = gate();
    let bad = |i: i32| with("tutar_tl", json!(-i));
    let mut m = Scripted::new((1..10).map(bad));
    let e = g.run(&mut m, "x").unwrap_err();
    assert_eq!((e.cause, e.record.attempts.len()), (Cause::Exhausted(3), 3));
    g.max_retries = 0;
    let e = g
        .run(&mut Scripted::new((1..10).map(bad)), "x")
        .unwrap_err();
    assert_eq!(e.record.attempts.len(), 1);
    g.max_retries = 5;
    let e = g.run(&mut Scripted::new(vec![bad(1); 6]), "x").unwrap_err();
    assert_eq!((e.cause, e.record.attempts.len()), (Cause::Stalled, 2));
}

#[test]
fn provider_errors_keep_the_record() {
    let mut m = Scripted::new([without("ozet")]);
    let e = gate().run(&mut m, "x").unwrap_err();
    assert_eq!(
        e.cause,
        Cause::Provider(ProviderError("yanıt kalmadı".into()))
    );
    assert_eq!(e.record.attempts.len(), 1);
}

#[test]
fn long_invalid_output_is_clipped_in_the_repair_prompt() {
    let noise = "ğ".repeat(30_000);
    let mut m = Scripted::new([noise, good().to_string()]);
    gate().run(&mut m, "x").unwrap();
    assert!(m.seen[1][2].content.chars().count() < 5000);
}

#[test]
fn bad_schema_is_rejected_up_front() {
    assert!(Gate::new(json!({"type": "nesne"})).is_err());
    assert!(Gate::new(json!({"$ref": "https://example.com/s.json"})).is_err());
}

#[cfg(feature = "schemars")]
#[test]
fn schema_can_come_from_a_rust_type() {
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Person {
        name: String,
        age: u8,
    }
    let g = Gate::for_type::<Person>().unwrap();
    assert!(g.check(r#"{"name": "Ada", "age": 36}"#).0.is_some());
    let missing = g.check(r#"{"name": "Ada"}"#).1;
    assert_eq!(missing.violations[0].class, Class::MissingField);
}

#[test]
fn echoed_schema_is_named_and_not_shown_again() {
    let schema = include_str!("../data/schema.json");
    let mut m = Scripted::new([schema.to_string(), good().to_string()]);
    let a = gate().run(&mut m, "x").unwrap();
    let v = &a.record.attempts[0].violations;
    assert_eq!((v.len(), v[0].class), (1, Class::SchemaEcho));
    assert!(!m.seen[1][2].content.contains("additionalProperties"));
    // `properties` adlı alanı olan şemada bu bir kopya değildir.
    let g =
        Gate::new(json!({"properties": {"properties": {"type": "object"}, "x": {"type": "null"}}}));
    let a = g.unwrap().check(r#"{"properties": {}, "x": 1}"#).1;
    assert_eq!(a.violations[0].class, Class::WrongType);
}

#[test]
fn example_must_match_the_schema_and_reaches_the_prompt() {
    assert!(gate().with_example(json!({})).is_err());
    let mut m = Scripted::new([good().to_string()]);
    gate()
        .with_example(good())
        .unwrap()
        .run(&mut m, "x")
        .unwrap();
    assert!(m.seen[0][0].content.contains("TR-123456"));
}
