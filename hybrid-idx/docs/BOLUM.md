# hybrid-idx: BM25 ve HNSW ile Hibrit Arama

## 1. Amaç ve Problem Tanımı

Sözcük araması "E-404" gibi kesin terimlerde güçlüdür, ama "kitaplarımızdan" sorgusuyla "kitap"
belgesini bulamaz. Vektör araması tersine, yakın yazılışları ya da anlamları bulur ama kesin kodları
kaçırabilir. Hibrit arama ikisini birleştirir.

`hybrid-idx` bu birleşimi dış servis olmadan, tek dosyalık segmentlerle kurar. Ölçülen sorular:

1. Birleştirme sıralama kalitesini gerçekten artırıyor mu?
2. Gecikmeye ne ekliyor?
3. HNSW, kaba kuvvete göre ne kadar doğruluk kaybediyor?
4. Dizin dosyası bozulursa ne kadarı kurtarılabiliyor?

## 2. Mimari ve Veri Akışı

```text
 belgeler.jsonl ─▶ N'li parçalar ─▶ (rayon) her parça bir segment ─▶ manifest.json en son
                                        │
                 seg-0000.hyb: belgeler │ vektörler │ graf │ sözlük │ posting'ler
                               her bölümün ayrı CRC32'si

 sorgu ─┬─▶ sözcüklere ayır ─▶ BM25 (tüm segmentler) ──▶ ilk 5k ─┐
        │                                                       ├─▶ RRF ─▶ ilk k
        └─▶ vektör ──────────▶ HNSW (tüm segmentler) ─▶ ilk 5k ─┘
```

- **RRF sıraları toplar, skorları değil.** Her liste belgeye `1 / (60 + sıra)` katkı verir. BM25 ile
  kosinüsü ortak bir ölçeğe getirmek gerekmez.
- **Birincil veri ile türetilmiş veri ayrıdır.** Graf vektörlerden, ters dizin metinden yeniden
  kurulabilir; bozulmaları kayıp değildir.
- **Türkçe harfler.** Küçültmede `I → ı`, `İ → i` kuralı uygulanır.
- **Yerleşik gömme** 3-5 harflik parçaların 256 boyutlu özetidir. Model gerektirmez, anlam bilmez.

## 3. Repo ve Klasör Ağacı

```text
hybrid-idx/
├── src/
│   ├── main.rs      komutlar: index, search, verify, bench
│   ├── index.rs     dizin kurma, açma, arama
│   ├── segment.rs   dosya biçimi, CRC, onarım
│   ├── hnsw.rs      yaklaşık en yakın komşu grafı
│   ├── bm25.rs      ters dizin ve skor
│   ├── fusion.rs    RRF
│   ├── text.rs      sözcük ayırma ve n-gram gömmesi
│   └── eval.rs      Recall, MRR, nDCG
├── tests/index.rs
├── benches/search.rs  criterion ölçümleri
├── data/            62 belge, 48 etiketli sorgu
├── results/         ölçüm çıktıları
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

```sh
cargo test --locked
cargo run --release --locked -- bench | tee results/bench.md
cargo bench
```

Derlem ve sorgular ikili dosyaya gömülüdür; ağ ya da model gerekmez. HNSW seviyeleri sabit tohumla
seçilir ve aynı girdi bayt bayt aynı dizini üretir (test edilir).

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Bozulan bölüm | `--recover` ile sonuç |
|:--|:--|
| Graf | Vektörlerden yeniden kurulur, kayıp yok |
| Ters dizin, sözlük | Metinden yeniden kurulur, kayıp yok |
| Vektörler | Segment yalnızca sözcüklerle aranır |
| Belgeler ya da başlık | Segment atlanır, öteki segmentler çalışır |

Varsayılan açılış katıdır: herhangi bir bozulmada hata verir. Testlerden biri küçük bir segmentin her
baytını tek tek bozar ve her durumda ya onarım ya da düzgün hata beklendiğini doğrular; panik kabul
edilmez.

- Boyutu uymayan, NaN içeren ya da sıfır olan dış vektör hata verir.
- Segment geçici dosyaya yazılıp yerine taşınır, manifest en son yazılır. Yarım kalan kurulum açılmaz.
- Bellek eşleme bir `unsafe` çağrısı gerektirir. Koşulu: **dizin açıkken segment dosyaları yerinde
  değiştirilmemelidir.** CRC yalnızca açılışta denetlenir; sonradan yapılan değişikliği yakalamaz.

## 6. Deney Protokolü ve Metrik Tabloları

Ortam: Intel i5-13500H, Windows 11, Rust 1.100, release derleme.

### 6.1 Sıralama kalitesi (62 belge, 48 etiketli sorgu)

| Yöntem | Recall@1 | Recall@5 | MRR@10 | nDCG@10 |
|:--|--:|--:|--:|--:|
| BM25 | 0,333 | 0,385 | 0,372 | 0,370 |
| Vektör (n-gram) | 0,656 | **0,885** | 0,764 | 0,792 |
| Hibrit (RRF) | **0,698** | 0,865 | **0,785** | **0,806** |

Hibrit, ilk sırada ve ortalama sıralamada önde; Recall@5'te ise tek başına vektör aramasının biraz
gerisinde. 48 sorguda 0,02'lik fark yaklaşık bir sorgudur; hibritin vektörden üstün olduğu bu veriyle
kanıtlanmış sayılmaz. BM25'in düşük kalması beklenir: kök bulma yoktur ve sorguların çoğu bilerek ekli
sözcüklerle yazılmıştır.

### 6.2 Gecikme (20.000 sentetik belge, 1.000 sorgu, k=10)

| Yöntem | p50 (ms) | p95 (ms) | p99 (ms) |
|:--|--:|--:|--:|
| BM25 | 0,793 | 2,026 | 2,694 |
| Vektör | 0,419 | 0,698 | 1,191 |
| Hibrit | 1,248 | 2,566 | 3,588 |

Kurulum 5,2 sn, açılış (CRC dahil) 38 ms. Ham metin 4,8 MiB, dizin 32,2 MiB. Boyutun çoğu vektörlerdir:
belge başına 256 × 4 bayt.

### 6.3 HNSW doğruluğu (20.000 vektör, 128 boyut, 500 sorgu)

Kaba kuvvet 1,367 ms/sorgu.

| ef | Recall@10 | ms/sorgu | Hızlanma |
|--:|--:|--:|--:|
| 10 | 0,935 | 0,019 | 71x |
| 32 | 0,999 | 0,029 | 47x |
| 64 | 1,000 | 0,047 | 29x |
| 128 | 1,000 | 0,060 | 23x |
| 256 | 1,000 | 0,187 | 7x |

Vektörler kümelenmiş olarak üretildi ve bu HNSW için kolay bir durumdur. Gerçek gömmelerde aynı `ef`
ile daha düşük geri çağırma beklenmelidir.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Milyar ölçeği yoktur.** En büyük ölçüm 20 bin belgedir.
- **Yerleşik vektörler anlamsal değildir.** "araba" sorgusu "otomobil" belgesini bulmaz. Anlamsal arama
  için dış gömme verilmelidir; bu yol test edildi ama gerçek bir gömme modeliyle kalitesi ölçülmedi.
- **Derlem küçük ve yazarın elindendir.** Belgeleri, sorguları ve etiketleri aynı kişi yazdı.
- **Güncelleme ve silme yoktur.** Dizin baştan kurulur.
- **Segment sayısı gecikmeyi artırır;** her sorgu bütün segmentleri gezer.
- **Yalnızca little-endian işlemci.** Ötekilerde derleme bilerek hata verir.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve `cargo test` yerelde geçiyor
- [x] `bench` tek komutla ve ağ olmadan çalışıyor
- [x] Boyut uyuşmazlığı ve bozuk segment davranışı test ediliyor
- [x] Recall, MRR, nDCG, gecikme ve dizin boyutu ölçüldü
- [x] HNSW kaba kuvvetle karşılaştırıldı
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] Gerçek bir gömme modeliyle ve bağımsız etiketlerle ölçüldü
