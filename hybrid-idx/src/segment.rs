//! Değişmez segment dosyası.
//!
//! ```text
//! sihirli(8) sürüm(u32) belge(u32) boyut(u32) bölüm(u32)
//! bölüm x { tür(u32) crc32(u32) ofset(u64) uzunluk(u64) }
//! başlık crc32(u32)   ...64 bayta hizalı bölümler...
//! ```
//!
//! Belgeler birincil veridir. Graf vektörlerden, ters dizin metinden türetilir;
//! bu yüzden bozulduklarında yeniden kurulabilirler.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::Path;

use memmap2::Mmap;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::{bm25, hnsw};

const MAGIC: &[u8; 8] = b"HYBRIDX\0";
pub const VERSION: u32 = 1;
const ALIGN: usize = 64;
/// Bölümler bu sırayla yazılır: belgeler, vektörler, graf, uzunluklar,
/// sözlük, sözlük metinleri, posting'ler.
const SECTIONS: usize = 7;
const TABLE: usize = 24;
const ENTRY: usize = 24;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredDoc {
    pub id: String,
    pub text: String,
}

/// Bozuk bir segmentte ne yapıldığı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// Graf vektörlerden yeniden kuruldu; kayıp yok.
    GraphRebuilt,
    /// Ters dizin metinlerden yeniden kuruldu; kayıp yok.
    PostingsRebuilt,
    /// Vektörler okunamadı: segment yalnızca sözcüksel aranır.
    VectorsLost,
    /// Belgeler ya da başlık okunamadı: segment tümüyle atlandı.
    SegmentLost,
}

/// Dosyadan eşlenen ya da onarımda bellekte kurulan dizi.
enum Store<T> {
    Map(Range<usize>),
    Own(Vec<T>),
}

impl<T: bytemuck::Pod> Store<T> {
    fn get<'a>(&'a self, map: &'a Mmap) -> &'a [T] {
        match self {
            Self::Map(r) => bytemuck::cast_slice(&map[r.clone()]),
            Self::Own(v) => v,
        }
    }
}

struct Lexical {
    lens: Store<u32>,
    terms: Store<u32>,
    strings: Store<u8>,
    postings: Store<u32>,
}

impl Lexical {
    fn view<'a>(&'a self, map: &'a Mmap) -> bm25::View<'a> {
        bm25::View {
            lens: self.lens.get(map),
            terms: self.terms.get(map),
            strings: self.strings.get(map),
            postings: self.postings.get(map),
        }
    }
}

pub struct Segment {
    map: Mmap,
    pub docs: Vec<StoredDoc>,
    dim: usize,
    /// (vektörler, graf); `None` ise vektörler kayıp.
    dense: Option<(Store<f32>, Store<u32>)>,
    lexical: Lexical,
}

/// Segmenti geçici dosyaya yazıp yerine taşır; yarım dosya görünmez.
pub fn write(
    path: &Path,
    docs: &[StoredDoc],
    vectors: &[f32],
    dim: usize,
    params: hnsw::Params,
) -> Result<()> {
    let json = serde_json::to_vec(docs).expect("belgeler JSON'a çevrilebilir");
    let graph = hnsw::build(hnsw::Vectors { data: vectors, dim }, params);
    let p = bm25::build(docs.iter().map(|d| d.text.as_str()));
    let sections: [&[u8]; SECTIONS] = [
        &json,
        bytemuck::cast_slice(vectors),
        bytemuck::cast_slice(&graph),
        bytemuck::cast_slice(&p.lens),
        bytemuck::cast_slice(&p.terms),
        &p.strings,
        bytemuck::cast_slice(&p.postings),
    ];

    let mut head = MAGIC.to_vec();
    for v in [VERSION, docs.len() as u32, dim as u32, SECTIONS as u32] {
        head.extend(v.to_le_bytes());
    }
    let mut pos = (TABLE + SECTIONS * ENTRY + 4).next_multiple_of(ALIGN);
    for (kind, data) in sections.iter().enumerate() {
        head.extend((kind as u32).to_le_bytes());
        head.extend(crc32fast::hash(data).to_le_bytes());
        head.extend((pos as u64).to_le_bytes());
        head.extend((data.len() as u64).to_le_bytes());
        pos = (pos + data.len()).next_multiple_of(ALIGN);
    }
    head.extend(crc32fast::hash(&head).to_le_bytes());

    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(dir).map_err(Error::io(dir))?;
    let mut w = BufWriter::new(tmp);
    for data in [head.as_slice()].into_iter().chain(sections) {
        let pad = data.len().next_multiple_of(ALIGN) - data.len();
        w.write_all(data)
            .and_then(|()| w.write_all(&[0; ALIGN][..pad]))
            .map_err(Error::io(path))?;
    }
    let tmp = w
        .into_inner()
        .map_err(|e| Error::io(path)(e.into_error()))?;
    tmp.as_file().sync_all().map_err(Error::io(path))?;
    tmp.persist(path).map_err(|e| Error::io(path)(e.error))?;
    Ok(())
}

struct Header {
    docs: usize,
    dim: usize,
    /// CRC'si tutmayan bölüm `None`.
    sections: [Option<Range<usize>>; SECTIONS],
}

/// `Ok(None)`: başlık bozuk.
fn read_header(map: &[u8]) -> Result<Option<Header>> {
    let u32_at = |p: usize| Some(u32::from_le_bytes(map.get(p..p + 4)?.try_into().ok()?));
    let u64_at = |p: usize| Some(u64::from_le_bytes(map.get(p..p + 8)?.try_into().ok()?));
    let parse = || -> Option<(u32, usize, usize)> {
        let count = u32_at(20)? as usize;
        let end = TABLE + count.checked_mul(ENTRY)?;
        let intact = map.starts_with(MAGIC) && crc32fast::hash(map.get(..end)?) == u32_at(end)?;
        intact.then_some((u32_at(8)?, u32_at(12)? as usize, u32_at(16)? as usize))
    };
    let Some((version, docs, dim)) = parse() else {
        return Ok(None);
    };
    if version != VERSION {
        return Err(Error::Version {
            found: version,
            expected: VERSION,
        });
    }
    let section = |i: usize| {
        let p = TABLE + i * ENTRY;
        let start = usize::try_from(u64_at(p + 8)?).ok()?;
        let end = start.checked_add(usize::try_from(u64_at(p + 16)?).ok()?)?;
        let ok =
            start.is_multiple_of(ALIGN) && crc32fast::hash(map.get(start..end)?) == u32_at(p + 4)?;
        ok.then_some(start..end)
    };
    Ok(Some(Header {
        docs,
        dim,
        sections: std::array::from_fn(section),
    }))
}

impl Segment {
    /// Segmenti açar. Bozulmaları onarır ve yapılanları listeler;
    /// kurtarılamıyorsa segment yerine `None` döner.
    pub fn open(path: &Path, params: hnsw::Params) -> Result<(Option<Self>, Vec<Repair>)> {
        let file = File::open(path).map_err(Error::io(path))?;
        if file.metadata().map_err(Error::io(path))?.len() == 0 {
            return Ok((None, vec![Repair::SegmentLost])); // boş dosya eşlenemez
        }
        // SAFETY: Segmentler yayımlandıktan sonra değişmez (atomik yeniden
        // adlandırma). Başka bir süreç dosyayı yerinde değiştirir ya da kırparsa
        // davranış tanımsızdır; bu README'de belgelenen bir kullanım koşuludur.
        let map = unsafe { Mmap::map(&file) }.map_err(Error::io(path))?;
        let Some(h) = read_header(&map)? else {
            return Ok((None, vec![Repair::SegmentLost]));
        };
        let [docs, vectors, graph, lens, terms, strings, postings] = h.sections;
        let docs = docs.and_then(|r| serde_json::from_slice::<Vec<StoredDoc>>(&map[r]).ok());
        let Some(docs) = docs.filter(|d| d.len() == h.docs && h.dim > 0) else {
            return Ok((None, vec![Repair::SegmentLost]));
        };

        let mut repairs = Vec::new();
        let words = |r: &Range<usize>| r.len().is_multiple_of(4);

        let dense = vectors.filter(|r| r.len() == h.docs * h.dim * 4).map(|r| {
            let intact = graph.filter(|g| {
                words(g)
                    && hnsw::Graph::parse(bytemuck::cast_slice(&map[g.clone()]), h.docs).is_some()
            });
            let graph = intact.map(Store::Map).unwrap_or_else(|| {
                repairs.push(Repair::GraphRebuilt);
                let data = bytemuck::cast_slice(&map[r.clone()]);
                Store::Own(hnsw::build(hnsw::Vectors { data, dim: h.dim }, params))
            });
            (Store::Map(r), graph)
        });
        if dense.is_none() {
            repairs.push(Repair::VectorsLost);
        }

        let mapped = match (lens, terms, strings, postings) {
            (Some(l), Some(t), Some(s), Some(p)) if words(&l) && words(&t) && words(&p) => {
                Some(Lexical {
                    lens: Store::Map(l),
                    terms: Store::Map(t),
                    strings: Store::Map(s),
                    postings: Store::Map(p),
                })
            }
            _ => None,
        };
        let lexical = mapped
            .filter(|l| l.view(&map).is_valid(docs.len()))
            .unwrap_or_else(|| {
                repairs.push(Repair::PostingsRebuilt);
                let p = bm25::build(docs.iter().map(|d| d.text.as_str()));
                Lexical {
                    lens: Store::Own(p.lens),
                    terms: Store::Own(p.terms),
                    strings: Store::Own(p.strings),
                    postings: Store::Own(p.postings),
                }
            });
        let segment = Self {
            map,
            docs,
            dim: h.dim,
            dense,
            lexical,
        };
        Ok((Some(segment), repairs))
    }

    pub fn lexical(&self) -> bm25::View<'_> {
        self.lexical.view(&self.map)
    }

    /// `q` birim uzunlukta olmalıdır. Vektörler kayıpsa boş döner.
    pub fn search_dense(&self, q: &[f32], k: usize, ef: usize) -> Vec<(u32, f32)> {
        let Some((vectors, graph)) = &self.dense else {
            return vec![];
        };
        let v = hnsw::Vectors {
            data: vectors.get(&self.map),
            dim: self.dim,
        };
        hnsw::Graph::parse_trusted(graph.get(&self.map), self.docs.len()).search(v, q, k, ef)
    }
}
