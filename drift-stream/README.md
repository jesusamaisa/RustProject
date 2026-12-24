# drift-stream

CSV akışını pencerelere böler ve her pencereyi referans veriyle karşılaştırır. Dağılım değiştiyse
hangi kolonda ve hangi ölçütle fark edildiğini raporlar. Bozuk satırlar istatistiğe karışmaz,
nedenleriyle birlikte karantina dosyasına yazılır.

## Çalıştırma

```sh
cargo run --release -- demo
```

Komut sentetik veri üretir, 5000. satırdan sonra kademeli bir kayma ve altı bozuk satır ekler,
sonra tüm hattı çalıştırır. Rapor ekrana ve `demo/report.md` dosyasına yazılır.

Kendi verinizle:

```sh
cargo run --release -- fit referans.csv --window 500 --categorical posta_kodu
cargo run --release -- run akis.csv --jsonl pencereler.jsonl
uretici | cargo run --release -- run - --fail-on-drift   # alarm varsa çıkış kodu 3
```

Testler ve ölçümler:

```sh
cargo test
cargo run --release -- bench    # yanlış alarm oranı, algılama gecikmesi, süre
```

## Sınırlar

- Model yeniden eğitilmez ve kaymanın nedeni açıklanmaz; araç yalnızca haber verir.
- Kolonlar tek tek incelenir. Kolonlar arası ilişki değişir ama tekil dağılımlar aynı kalırsa
  alarm çalmaz.
- Referans temiz olmalıdır. Mevsimsellik bilinmez; hafta sonu verisi, hafta içi referansına göre
  kaymış görünebilir.

Yöntem ve ölçümler: [docs/BOLUM.md](docs/BOLUM.md)
