//! safetensors dosyalarını okuma ve yazma.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use half::{bf16, f16};
use safetensors::tensor::{Dtype, SafeTensors, TensorView};

#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    /// Dosyadaki tür ve kapladığı yer.
    pub dtype: String,
    pub bytes: usize,
    pub data: Vec<f32>,
}

impl Tensor {
    pub fn new(shape: Vec<usize>, data: Vec<f32>) -> Self {
        assert_eq!(shape.iter().product::<usize>(), data.len());
        Self {
            shape,
            dtype: "F32".into(),
            bytes: data.len() * 4,
            data,
        }
    }

    pub fn non_finite(&self) -> usize {
        self.data.iter().filter(|x| !x.is_finite()).count()
    }
}

/// Ada göre sıralı kayan noktalı tensörler ve atlanan ötekilerin adları.
pub struct Model {
    pub tensors: BTreeMap<String, Tensor>,
    pub skipped: Vec<String>,
}

fn decode(view: &TensorView) -> Option<Vec<f32>> {
    let d = view.data();
    Some(match view.dtype() {
        Dtype::F32 => d
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect(),
        Dtype::F16 => {
            let halves = d.as_chunks::<2>().0.iter();
            halves.map(|b| f16::from_le_bytes(*b).to_f32()).collect()
        }
        Dtype::BF16 => {
            let halves = d.as_chunks::<2>().0.iter();
            halves.map(|b| bf16::from_le_bytes(*b).to_f32()).collect()
        }
        _ => return None,
    })
}

pub fn parse(bytes: &[u8]) -> Result<Model> {
    let file = SafeTensors::deserialize(bytes).context("safetensors dosyası okunamadı")?;
    let mut model = Model {
        tensors: BTreeMap::new(),
        skipped: Vec::new(),
    };
    for (name, view) in file.tensors() {
        match decode(&view) {
            Some(data) => {
                let t = Tensor {
                    shape: view.shape().to_vec(),
                    dtype: format!("{:?}", view.dtype()),
                    bytes: view.data().len(),
                    data,
                };
                model.tensors.insert(name, t);
            }
            None => model.skipped.push(name),
        }
    }
    model.skipped.sort();
    if model.tensors.is_empty() {
        bail!("dosyada F32, F16 ya da BF16 tensör yok");
    }
    Ok(model)
}

pub fn load(path: &Path) -> Result<Model> {
    let bytes = std::fs::read(path).with_context(|| format!("{} okunamadı", path.display()))?;
    parse(&bytes).with_context(|| path.display().to_string())
}

pub fn encode(tensors: &BTreeMap<String, Tensor>) -> Result<Vec<u8>> {
    let raw: Vec<(&String, &Tensor, Vec<u8>)> = tensors
        .iter()
        .map(|(n, t)| (n, t, t.data.iter().flat_map(|x| x.to_le_bytes()).collect()))
        .collect();
    let views = raw
        .iter()
        .map(|(n, t, b)| Ok((*n, TensorView::new(Dtype::F32, t.shape.clone(), b)?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(safetensors::serialize(views, None)?)
}
