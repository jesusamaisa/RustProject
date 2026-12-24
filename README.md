# RustProject

Rust ile veri işleme ve yapay zekâ uygulamaları için geliştirdiğim araçları burada gün gün paylaşıyorum. Her proje bağımsız bir Cargo paketi. Proje adına tıklayarak kurulum adımlarına, kullanım örneklerine ve bilinen sınırlara ulaşabilirsiniz.

## Proje günlüğü

| Gün | Tarih | Proje | Ne yapıyor? |
| --- | --- | --- | --- |
| 01 | 24.12.2026 | [drift-stream](drift-stream/) | CSV akışındaki dağılım değişimlerini kolon bazında saptar ve bozuk satırları ayırır. |
| 02 | 24.12.2026 | [hybrid-idx](hybrid-idx/) | BM25 sözcük eşleşmelerini ve HNSW vektör aramasını RRF ile tek sonuç listesinde birleştirir. |

## Hızlı başlangıç

### 01 · drift-stream

Rust 1.100 veya üzeri ve Cargo ile depo kökünden çalıştırın.

```sh
cd drift-stream
cargo run --locked --release -- demo
```

Demo kendi verisini üretir. 5.000. satırdan sonra dağılım kademeli olarak değişir. Hangi pencerelerde alarm verildiğini `demo/report.md` dosyasında görebilirsiniz. [Örnek raporda](drift-stream/results/demo-report.md) 12.000 satırdan 6’sı karantinaya alınmış, 23 tam pencerenin 10’unda kayma saptanmıştır.

[Algılama yöntemi](drift-stream/docs/BOLUM.md) · [Performans ölçümleri](drift-stream/results/bench.md)

### 02 · hybrid-idx

Depo kökünden başlayarak örnek belgeleri dizine ekleyin, bir arama yapın ve dizin bütünlüğünü kontrol edin.

```sh
cd hybrid-idx
cargo run --locked --release -- index data/corpus.jsonl --out dizin
cargo run --locked --release -- search --index dizin "kütüphane kaçta kapanıyor" -k 3
cargo run --locked --release -- verify dizin
```

Yerleşik vektörler yazım benzerliğini ölçer. Anlamsal arama için kendi belge ve sorgu vektörlerinizi kullanabilirsiniz.

[Tasarım](hybrid-idx/docs/BOLUM.md) · [Performans ölçümleri](hybrid-idx/results/bench.md)

## Testler

Her projenin testlerini kendi klasöründe `cargo test --locked` ile çalıştırabilirsiniz.
