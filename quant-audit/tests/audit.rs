use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};

use quant_audit::model::{self, Tensor};
use quant_audit::synth;

type Tensors = BTreeMap<String, Tensor>;

fn cli(dir: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quant-audit"));
    c.current_dir(dir).args(args).output().unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn write(dir: &Path, name: &str, t: &Tensors) {
    std::fs::write(dir.join(name), model::encode(t).unwrap()).unwrap();
}

fn data(name: &str) -> String {
    format!("{}/data/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn committed_model_matches_its_baseline() {
    // Üreteç, depodaki dosyayla birebir aynı baytları vermeli.
    let file = std::fs::read(data("synthetic.safetensors")).unwrap();
    assert_eq!(file, model::encode(&synth::model(42, 128)).unwrap());
    let (m, b) = (data("synthetic.safetensors"), data("baseline.json"));
    let args = [
        "audit",
        &m,
        "--baseline",
        &b,
        "--max-drop-db",
        "0.001",
        "--summary",
    ];
    let o = cli(Path::new("."), &args);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
}

#[test]
fn worse_weights_fail_the_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = synth::model(42, 128);
    // Tek bir aykırı değer, katmanın ölçeğini bozar.
    t.get_mut("normal.weight").unwrap().data[5] = 10.0;
    t.remove("conv.weight");
    write(dir.path(), "m", &t);
    let o = cli(
        dir.path(),
        &["audit", "m", "--baseline", &data("baseline.json")],
    );
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("`normal.weight` int8-tensor: SQNR"), "{out}");
    assert!(out.contains("`conv.weight`: katman artık yok"), "{out}");
    assert!(!out.contains("- `outlier.weight`"), "{out}");
}

#[test]
fn finer_scales_fix_what_they_should() {
    let m = model::parse(&model::encode(&synth::model(7, 128)).unwrap()).unwrap();
    let names = [
        "int8-tensor",
        "int8-channel",
        "int8-channel-asym",
        "int4-g32",
    ];
    let r = quant_audit::report::audit(&m, &names.map(|n| n.parse().unwrap()));
    let db = |layer: &str, scheme: &str| {
        let l = r.layers.iter().find(|l| l.name == layer).unwrap();
        l.results[scheme].sqnr_db.unwrap()
    };
    assert!(db("outlier.weight", "int8-channel") > db("outlier.weight", "int8-tensor") + 10.0);
    assert!(db("one_sided.weight", "int8-channel-asym") > db("one_sided.weight", "int8-channel"));
    let pruned = r.layers.iter().find(|l| l.name == "pruned.weight").unwrap();
    assert_eq!(pruned.results["int8-channel"].zero_scale, 64);
    assert_eq!(pruned.results["int4-g32"].zero_scale, 64 * 4);
    let bias = r.layers.iter().find(|l| l.name == "norm.bias").unwrap();
    assert!(bias.results.is_empty() && bias.kept.is_some());
}

#[test]
fn name_and_shape_mismatches_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let a = synth::model(1, 16);
    let mut b: Tensors = a.clone();
    let renamed = b.remove("normal.weight").unwrap();
    b.insert("model.normal.weight".into(), renamed);
    b.get_mut("conv.weight").unwrap().shape = vec![16, 32, 3, 3];
    b.get_mut("pruned.weight").unwrap().data[0] = f32::NAN;
    write(dir.path(), "a", &a);
    write(dir.path(), "b", &b);
    let o = cli(dir.path(), &["compare", "a", "b"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1));
    for want in [
        "`normal.weight` ikinci dosyada yok; `model.normal.weight` olabilir mi?",
        "`model.normal.weight` yalnızca ikinci dosyada",
        "`conv.weight` biçimi farklı: [32, 16, 3, 3] / [16, 32, 3, 3]",
        "`pruned.weight` NaN ya da sonsuz içeriyor",
        "| outlier.weight | hatasız | 1.000000 | 0.00e0 |",
    ] {
        assert!(out.contains(want), "{want}\n{out}");
    }
    assert_eq!(
        cli(dir.path(), &["compare", "a", "a"]).status.code(),
        Some(0)
    );
}

#[test]
fn non_finite_layers_are_reported_not_quantized() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = synth::model(1, 16);
    t.get_mut("normal.weight").unwrap().data[3] = f32::INFINITY;
    write(dir.path(), "m", &t);
    let o = cli(dir.path(), &["audit", "m"]);
    let out = text(&o);
    assert!(
        out.contains("`normal.weight`: 1 NaN/sonsuz değer var"),
        "{out}"
    );
    assert!(!out.contains("| normal.weight"), "{out}");
}

#[test]
fn broken_files_give_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let good = model::encode(&synth::model(1, 16)).unwrap();
    for (name, bytes) in [
        ("bos", vec![]),
        ("yarim", good[..good.len() / 2].to_vec()),
        ("dev-baslik", vec![0xFF; 64]),
    ] {
        std::fs::write(dir.path().join(name), bytes).unwrap();
        let o = cli(dir.path(), &["audit", name]);
        assert_eq!(o.status.code(), Some(2), "{name}");
        assert!(
            text(&o).contains("safetensors dosyası okunamadı"),
            "{}",
            text(&o)
        );
    }
}

#[test]
fn half_precision_is_read() {
    use safetensors::tensor::{Dtype, TensorView};
    let half: Vec<u8> = [1.0_f32, -0.5, 0.25, 2.0]
        .iter()
        .flat_map(|x| half::f16::from_f32(*x).to_le_bytes())
        .collect();
    let ints = [0_u8; 8];
    let file = safetensors::serialize(
        [
            ("w", TensorView::new(Dtype::F16, vec![2, 2], &half).unwrap()),
            ("ids", TensorView::new(Dtype::I64, vec![1], &ints).unwrap()),
        ],
        None,
    );
    let m = model::parse(&file.unwrap()).unwrap();
    assert_eq!(m.tensors["w"].data, [1.0, -0.5, 0.25, 2.0]);
    assert_eq!(
        (m.tensors["w"].bytes, m.skipped),
        (8, vec!["ids".to_string()])
    );
}
