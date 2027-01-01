# RustProject

Rust ile veri işleme ve yapay zekâ uygulamaları için geliştirdiğim araçları burada gün gün paylaşıyorum. Her projeyi kendi klasöründe bağımsız olarak çalıştırabilirsiniz. Proje adına tıklayarak kurulum adımlarına, kullanım örneklerine ve bilinen sınırlara ulaşabilirsiniz.

## Proje günlüğü

| Gün | Tarih | Proje | Ne yapıyor? |
| --- | --- | --- | --- |
| 01 | 24.12.2026 | [drift-stream](drift-stream/) | CSV akışındaki dağılım değişimlerini kolon bazında saptar ve bozuk satırları ayırır. |
| 02 | 24.12.2026 | [hybrid-idx](hybrid-idx/) | BM25 sözcük eşleşmelerini ve HNSW vektör aramasını RRF ile tek sonuç listesinde birleştirir. |
| 03 | 25.12.2026 | [llm-edge-rs](llm-edge-rs/) | Tek makinede LLM yanıtlarını akış halinde sunar, istek kuyruğunu sınırlar ve Prometheus metrikleri yayınlar. |
| 04 | 28.12.2026 | [mcp-guard-rs](mcp-guard-rs/) | Yapay zekâ ajanının araç çağrılarını izin, şema ve kota açısından denetler, her çağrıyı kaydeder. |
| 05 | 29.12.2026 | [quant-audit](quant-audit/) | Model ağırlıklarını INT8 ve INT4'e nicemlemenin getireceği hatayı modeli çalıştırmadan katman katman ölçer. |
| 06 | 02.01.2027 | [schema-gate](schema-gate/) | Dil modelinin yanıtından JSON'u ayıklar, şemaya göre denetler, uymuyorsa hataları söyleyip sınırlı sayıda yeniden sorar. |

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

### 03 · llm-edge-rs

Depo kökünden sunucuyu başlatın. Varsayılan deneme motoru aynı girdiye aynı yanıtı verir. Model dosyası veya API anahtarı gerekmez.

```sh
cd llm-edge-rs
cargo run --locked --release -p llm-edge -- serve
```

İkinci bir terminalden istek göndererek yanıtın parçalar halinde gelişini izleyin.

```sh
curl -N http://127.0.0.1:8080/v1/completions -H "Content-Type: application/json" -d '{"prompt":"Merhaba","max_tokens":16,"stream":true}'
```

[GGUF ile çalıştırma](llm-edge-rs/README.md) · [Sunucu tasarımı](llm-edge-rs/docs/BOLUM.md) · [Mistral 7B ölçümleri](llm-edge-rs/results/mistral-7b-q4.md)

### 04 · mcp-guard-rs

Depo kökünden etiketli 38 çağrıyı örnek politikaya karşı çalıştırın. API anahtarı gerekmez, sahte araç sunucusu projeyle gelir.

```sh
cd mcp-guard-rs
cargo run --locked --release -- eval
```

[Örnek sonuçta](mcp-guard-rs/results/eval.txt) 30 ihlalin tamamı engellenmiş, 8 meşru çağrının tamamına izin verilmiştir. Vekili `serve` komutuyla başlatıp kendi isteklerinizi de gönderebilirsiniz.

[Politika ve kullanım](mcp-guard-rs/README.md) · [Tasarım](mcp-guard-rs/docs/BOLUM.md) · [Gecikme ölçümleri](mcp-guard-rs/results/bench.md)

### 05 · quant-audit

Depo kökünden örnek modeli yedi nicemleme yöntemiyle denetleyin. Model dosyası projeyle gelir, ayrıca indirme gerekmez.

```sh
cd quant-audit
cargo run --locked --release -- audit data/synthetic.safetensors --summary
```

[Örnek sonuçta](quant-audit/results/synthetic.md) birkaç aykırı değer, tek ölçekli INT8'in SQNR değerini 21,8 dB'ye düşürmüş, satır başına ölçek bunu 39,1 dB'ye çıkarmıştır. Kendi `safetensors` dosyanızı da aynı komutla denetleyebilirsiniz.

[Kullanım](quant-audit/README.md) · [Tasarım](quant-audit/docs/BOLUM.md) · [YOLOv8 ölçümleri](quant-audit/results/yolov8.md) · [Hız ölçümleri](quant-audit/results/bench.md)

### 06 · schema-gate

Depo kökünden kapının aşamalarını sahte modelle deneyin. Model kurulumu veya API anahtarı gerekmez, tablo her çalıştırmada aynı çıkar.

```sh
cd schema-gate
cargo run --locked --release -- bench
```

Yerel `phi3.5` modeliyle yapılan [gerçek ölçümde](schema-gate/results/phi35-ornek.md) 20 yanıtın 11'i ilk seferde, 15'i en çok iki onarımdan sonra şemaya uymuştur. Bu 15 yanıtın yalnızca 5'inde dört alanın tümü doğrudur, yani şemaya uymak doğru olmak demek değildir.

[Kitaplık ve komutlar](schema-gate/README.md) · [Tasarım](schema-gate/docs/BOLUM.md) · [Sahte model ölçümleri](schema-gate/results/bench.md)

## Testler

Her projenin testlerini kendi klasöründe `cargo test --workspace --locked` ile çalıştırabilirsiniz.
