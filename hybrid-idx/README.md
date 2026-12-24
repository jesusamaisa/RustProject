# hybrid-idx

Sözcük eşleşmesini (BM25) ve vektör benzerliğini (HNSW) birleştiren, diske yazılan küçük bir arama
motoru. İki sıralama, Reciprocal Rank Fusion (RRF) ile tek listeye dönüşür. Bozulan dizini kısmen
kurtarabilir.

## Çalıştırma

```sh
cargo run --release -- index data/corpus.jsonl --out dizin
cargo run --release -- search --index dizin "kütüphane kaçta kapanıyor" -k 3
cargo run --release -- verify dizin
cargo run --release -- bench
```

Girdi, satır başına bir JSON nesnesidir: `{"id": "...", "text": "..."}`. Kendi gömmelerinizi
kullanmak için her belgeye aynı boyutta bir `vector` alanı ekleyin ve aramada `--vector` verin.

Bozuk bir dizin varsayılan olarak açılmaz. `search --recover` kurtarılabileni kurtarır ve yaptığını
yazar.

## Bilinmesi gerekenler

- **Yerleşik vektörler anlamsal değildir.** Karakter parçalarından hesaplanır; yazılışı benzeyen
  sözcükleri yaklaştırır, eş anlamlıları bulmaz.
- **Segment dosyalarını yerinde değiştirmeyin.** Dosyalar belleğe eşlenir. Dizin açıkken başka bir
  süreç dosyayı değiştirir ya da kırparsa davranış tanımsızdır. Güncelleme için yeni bir klasöre dizin
  kurun.
- Milyar ölçeği hedeflemez; 20 bin belgeyle ölçüldü.

Tasarım ve ölçümler: [docs/BOLUM.md](docs/BOLUM.md)
