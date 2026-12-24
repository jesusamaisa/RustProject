# RustProject

Rust ile veri işleme ve yapay zekâ uygulamaları için geliştirdiğim araçları burada gün gün paylaşıyorum. Her proje bağımsız bir Cargo paketi. Proje adına tıklayarak kurulum adımlarına, kullanım örneklerine ve bilinen sınırlara ulaşabilirsiniz.

## Proje günlüğü

| Gün | Tarih | Proje | Ne yapıyor? |
| --- | --- | --- | --- |
| 01 | 24.12.2026 | [drift-stream](drift-stream/) | CSV akışındaki dağılım değişimlerini kolon bazında saptar ve bozuk satırları ayırır. |

## İlk deneme

Rust 1.100 veya üzeri ve Cargo ile depo kökünden çalıştırın.

```sh
cd drift-stream
cargo run --locked --release -- demo
```

Demo kendi verisini üretir. 5.000. satırdan sonra dağılım kademeli olarak değişir. Hangi pencerelerde alarm verildiğini `demo/report.md` dosyasında görebilirsiniz. [Örnek raporda](drift-stream/results/demo-report.md) 12.000 satırdan 6’sı karantinaya alınmış, 23 tam pencerenin 10’unda kayma saptanmıştır.

[Algılama yöntemi](drift-stream/docs/BOLUM.md) · [Performans ölçümleri](drift-stream/results/bench.md)

## Testler

Her projenin testlerini kendi klasöründe `cargo test --locked` ile çalıştırabilirsiniz.
