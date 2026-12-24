use criterion::{Criterion, criterion_group, criterion_main};
use hybrid_idx::hnsw::{self, Graph, Params, Vectors};
use hybrid_idx::text::embed;

const DIM: usize = 128;
const N: usize = 5_000;

fn vectors(c: &mut Criterion) {
    let data = hnsw::clustered(N + 1, DIM, 50, 3);
    let (base, q) = data.split_at(N * DIM);
    let v = Vectors {
        data: base,
        dim: DIM,
    };
    let raw = hnsw::build(v, Params::default());
    let g = Graph::parse(&raw, N).unwrap();
    c.bench_function("hnsw/5k/ef64", |b| b.iter(|| g.search(v, q, 10, 64)));
    c.bench_function("exact/5k", |b| b.iter(|| hnsw::exact(v, q, 10)));
    c.bench_function("dot/128", |b| b.iter(|| hnsw::dot(q, v.row(0))));
}

fn text(c: &mut Criterion) {
    let s = "Sınırlı bir istek kuyruğu belleğin tükenmesini önler";
    c.bench_function("embed/7 sözcük", |b| b.iter(|| embed(s)));
}

criterion_group!(benches, vectors, text);
criterion_main!(benches);
