//! Farklı sorunları temsil eden katmanlardan oluşan küçük sentetik model.

use std::collections::BTreeMap;

use crate::model::Tensor;

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let r = (-2.0 * (1.0 - self.unit()).ln()).sqrt();
        r * (std::f64::consts::TAU * self.unit()).cos()
    }
}

/// Katman adları, içerdikleri zorluğu anlatır. `side`: matrislerin kenarı.
pub fn model(seed: u64, side: usize) -> BTreeMap<String, Tensor> {
    let mut rng = Rng(seed);
    let mut out = BTreeMap::new();
    let mut add = |name: &str, shape: Vec<usize>, f: &mut dyn FnMut(usize, usize) -> f64| {
        let cols = shape[1..].iter().product::<usize>();
        let data = (0..shape[0] * cols).map(|i| f(i / cols, i % cols) as f32);
        out.insert(name.to_string(), Tensor::new(shape, data.collect()));
    };
    let square = vec![side, side];
    add("normal.weight", square.clone(), &mut |_, _| {
        0.02 * rng.normal()
    });
    // Birkaç değer ötekilerin 50 katı: tek ölçek tüm çözünürlüğü onlara harcar.
    add("outlier.weight", square.clone(), &mut |r, c| {
        let k = if r % 61 == 0 && c == r % 7 { 50.0 } else { 1.0 };
        0.02 * k * rng.normal()
    });
    // Satırların büyüklüğü 1000 kat değişir.
    add("uneven_rows.weight", square.clone(), &mut |r, _| {
        10_f64.powf(-3.0 * r as f64 / side as f64) * rng.normal()
    });
    // Hep pozitif: bakışık aralığın yarısı boşa gider.
    add("one_sided.weight", square.clone(), &mut |_, _| {
        0.5 + 0.1 * rng.normal()
    });
    // Budanmış: satırların yarısı tümüyle sıfır.
    add("pruned.weight", square, &mut |r, _| {
        if r % 2 == 0 { 0.0 } else { 0.02 * rng.normal() }
    });
    add("conv.weight", vec![32, 16, 3, 3], &mut |_, _| {
        0.1 * rng.normal()
    });
    add("norm.bias", vec![side], &mut |_, _| rng.normal());
    out
}
