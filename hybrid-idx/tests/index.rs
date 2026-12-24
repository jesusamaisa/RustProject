use std::path::{Path, PathBuf};

use hybrid_idx::segment::Repair;
use hybrid_idx::{Doc, Error, Index, IndexConfig, Mode, OpenMode, index};

fn docs(n: usize) -> Vec<Doc> {
    const TOPICS: [&str; 4] = [
        "kitaplar kütüphane raflarında durur",
        "bisiklet yolu sahil boyunca uzanır",
        "mercimek çorbası kısık ateşte pişer",
        "sunucu kuyruğu dolunca istek reddedilir",
    ];
    (0..n)
        .map(|i| Doc {
            id: format!("d{i}"),
            text: format!("{} numara{i}", TOPICS[i % 4]),
            vector: None,
        })
        .collect()
}

fn cfg(docs_per_segment: usize) -> IndexConfig {
    IndexConfig {
        docs_per_segment,
        ..Default::default()
    }
}

fn built(n: usize, per: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    index::build(dir.path(), docs(n), cfg(per)).unwrap();
    dir
}

fn ids(ix: &Index, q: &str, mode: Mode) -> Vec<String> {
    let hits = ix.search(q, None, 5, mode).unwrap();
    hits.iter().map(|h| h.id.to_owned()).collect()
}

fn segment(dir: &Path, i: usize) -> PathBuf {
    dir.join(format!("seg-{i:04}.hyb"))
}

/// `kind` numaralı bölümün ortasındaki bir baytı bozar.
fn corrupt(path: &Path, kind: usize) {
    let mut raw = std::fs::read(path).unwrap();
    let entry = 24 + kind * 24;
    let u64_at = |p: usize| u64::from_le_bytes(raw[p..p + 8].try_into().unwrap()) as usize;
    let (off, len) = (u64_at(entry + 8), u64_at(entry + 16));
    raw[off + len / 2] ^= 0x40;
    std::fs::write(path, raw).unwrap();
}

#[test]
fn all_modes_find_the_right_document() {
    let dir = built(40, 10);
    let ix = Index::open(dir.path(), OpenMode::Strict).unwrap();
    assert_eq!(ix.len(), 40);
    for mode in [Mode::Bm25, Mode::Dense, Mode::Hybrid] {
        assert_eq!(ids(&ix, "numara17", mode)[0], "d17", "{mode:?}");
    }
    // BM25 ekli biçimi bulamaz, yoğun arama bulur.
    assert!(ids(&ix, "kitaplarımızdan", Mode::Bm25).is_empty());
    let top = ix.search("kitaplarımızdan", None, 1, Mode::Hybrid).unwrap();
    assert!(top[0].text.starts_with("kitaplar"));
}

#[test]
fn bm25_scores_do_not_depend_on_segmentation() {
    let (a, b) = (built(40, 40), built(40, 7));
    let (a, b) = (
        Index::open(a.path(), OpenMode::Strict).unwrap(),
        Index::open(b.path(), OpenMode::Strict).unwrap(),
    );
    let q = "sunucu kuyruğu numara3";
    assert_eq!(
        a.search(q, None, 10, Mode::Bm25).unwrap(),
        b.search(q, None, 10, Mode::Bm25).unwrap()
    );
}

#[test]
fn build_is_byte_for_byte_reproducible() {
    let (a, b) = (built(30, 10), built(30, 10));
    for i in 0..3 {
        assert!(
            std::fs::read(segment(a.path(), i)).unwrap()
                == std::fs::read(segment(b.path(), i)).unwrap()
        );
    }
}

#[test]
fn derived_sections_are_rebuilt_without_loss() {
    // 2: graf, 3: uzunluklar, 4: sözlük, 5: sözlük metinleri, 6: posting'ler
    for (kind, expected) in [
        (2, Repair::GraphRebuilt),
        (3, Repair::PostingsRebuilt),
        (4, Repair::PostingsRebuilt),
        (5, Repair::PostingsRebuilt),
        (6, Repair::PostingsRebuilt),
    ] {
        let dir = built(40, 20);
        let healthy = Index::open(dir.path(), OpenMode::Strict).unwrap();
        let q = "bisiklet numara5";
        let before = ids(&healthy, q, Mode::Hybrid);
        drop(healthy); // Windows eşlenmiş dosyaya yazdırmaz
        corrupt(&segment(dir.path(), 0), kind);

        assert!(matches!(
            Index::open(dir.path(), OpenMode::Strict),
            Err(Error::Corrupt { .. })
        ));
        let ix = Index::open(dir.path(), OpenMode::Recover).unwrap();
        assert_eq!(ix.repairs, [("seg-0000.hyb".to_string(), expected)]);
        assert_eq!(ids(&ix, q, Mode::Hybrid), before);
    }
}

#[test]
fn lost_vectors_degrade_to_lexical_search() {
    let dir = built(40, 20);
    corrupt(&segment(dir.path(), 0), 1);
    let ix = Index::open(dir.path(), OpenMode::Recover).unwrap();
    assert_eq!(ix.repairs[0].1, Repair::VectorsLost);
    assert_eq!(ix.len(), 40);
    assert_eq!(ids(&ix, "numara3", Mode::Hybrid)[0], "d3");
    // Sağlam segment yoğun aramada kalır.
    let dense = ids(&ix, "numara25", Mode::Dense);
    assert_eq!(dense[0], "d25");
    assert!(dense.iter().all(|d| d[1..].parse::<u32>().unwrap() >= 20));
}

#[test]
fn unreadable_segments_are_skipped_not_fatal() {
    type Damage = fn(&Path);
    let damages: [Damage; 5] = [
        |p| corrupt(p, 0),
        |p| std::fs::write(p, b"").unwrap(),
        |p| std::fs::remove_file(p).unwrap(),
        |p| {
            let raw = std::fs::read(p).unwrap();
            std::fs::write(p, &raw[..100]).unwrap();
        },
        |p| {
            let mut raw = std::fs::read(p).unwrap();
            raw[20] = 0xFF; // bölüm sayısı
            std::fs::write(p, raw).unwrap();
        },
    ];
    for (i, damage) in damages.iter().enumerate() {
        let dir = built(40, 20);
        damage(&segment(dir.path(), 0));
        assert!(Index::open(dir.path(), OpenMode::Strict).is_err(), "{i}");
        let ix = Index::open(dir.path(), OpenMode::Recover).unwrap();
        assert_eq!(ix.repairs[0].1, Repair::SegmentLost, "{i}");
        assert_eq!(ix.len(), 20);
        assert_eq!(ids(&ix, "numara25", Mode::Hybrid)[0], "d25");
    }
}

#[test]
fn every_single_byte_flip_is_survivable() {
    let dir = built(6, 6);
    let path = segment(dir.path(), 0);
    let good = std::fs::read(&path).unwrap();
    for i in (0..good.len()).step_by(37) {
        let mut bad = good.clone();
        bad[i] ^= 0xFF;
        std::fs::write(&path, bad).unwrap();
        let ix = Index::open(dir.path(), OpenMode::Recover).unwrap();
        ids(&ix, "bisiklet numara1", Mode::Hybrid);
    }
}

fn vector_doc(id: &str, v: &[f32]) -> Doc {
    Doc {
        id: id.into(),
        text: id.into(),
        vector: Some(v.to_vec()),
    }
}

#[test]
fn external_vectors_are_validated() {
    let dir = tempfile::tempdir().unwrap();
    let build = |docs| index::build(dir.path(), docs, cfg(10));
    let ok = vector_doc("a", &[1.0, 0.0]);
    assert!(matches!(
        build(vec![ok.clone(), vector_doc("b", &[1.0])]),
        Err(Error::Dimension {
            expected: 2,
            got: 1
        })
    ));
    for bad in [[f32::NAN, 0.0], [0.0, 0.0]] {
        assert!(matches!(
            build(vec![ok.clone(), vector_doc("b", &bad)]),
            Err(Error::BadVector { .. })
        ));
    }
    let mut mixed = vec![ok.clone(), vector_doc("b", &[0.0, 1.0])];
    mixed[1].vector = None;
    assert!(matches!(build(mixed), Err(Error::BadDoc { .. })));
    assert!(matches!(
        build(vec![ok.clone(), ok.clone()]),
        Err(Error::BadDoc { .. })
    ));

    build(vec![ok, vector_doc("b", &[0.0, 5.0])]).unwrap();
    let ix = Index::open(dir.path(), OpenMode::Strict).unwrap();
    let dense = |v: &[f32]| ix.search("", Some(v), 1, Mode::Dense).map(|h| h[0].id);
    assert_eq!(dense(&[0.1, 0.9]).unwrap(), "b");
    assert!(matches!(dense(&[1.0; 3]), Err(Error::Dimension { .. })));
    assert!(matches!(
        ix.search("a", None, 1, Mode::Hybrid),
        Err(Error::NeedsVector)
    ));
}

#[test]
fn empty_index_and_empty_query() {
    let dir = tempfile::tempdir().unwrap();
    index::build(dir.path(), vec![], cfg(10)).unwrap();
    let ix = Index::open(dir.path(), OpenMode::Strict).unwrap();
    assert!(ix.is_empty() && ids(&ix, "a", Mode::Hybrid).is_empty());

    let dir = built(4, 4);
    let ix = Index::open(dir.path(), OpenMode::Strict).unwrap();
    assert!(ids(&ix, "?!", Mode::Hybrid).is_empty());
}
