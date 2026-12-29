# quant-audit: Nicemleme Hatasının Katman Katman Denetimi

## 1. Amaç ve Problem Tanımı

Nicemleme, ağırlıkları daha az bitle saklayarak modeli küçültür. Hata her katmana eşit dağılmaz: tek
bir aykırı değer, bütün katmanın çözünürlüğünü tüketebilir. Yalnızca son başarı ölçütüne bakan ekip,
sorunun hangi katmandan geldiğini göremez.

`quant-audit` bu hatayı modeli çalıştırmadan ölçer. Cevaplanan sorular:

1. Hangi katman, hangi yöntemle ne kadar bozulur?
2. Dosya gerçekte kaç kat küçülür (ölçek ve sıfır noktaları dahil)?
3. Yeni sürümün ağırlıkları önceki sürüme göre nicemlemeye daha mı duyarlı?
4. İki dosyanın tensörleri gerçekten aynı tensörler mi?

## 2. Mimari ve Veri Akışı

```text
 model.safetensors ─▶ model.rs: F32 / F16 / BF16 oku
                          │
                          ├─ tam sayı tensör ───────▶ "atlandı" listesi
                          ├─ NaN, tek boyut, boş ───▶ "nicemlenmedi" ve nedeni
                          ▼
              quant.rs (katmanlar rayon ile paralel)
        gruplara böl ─▶ ölçek bul ─▶ yuvarla, kırp ─▶ geri çevir ─▶ farkı ölç
              │            │
       tensor / channel    └─ sıfır ya da temsil edilemeyen ölçek ─▶ sayılır, grup 0 olur
       / N'li grup
                          ▼
              report.rs: tablo, JSON, taban çizgisi karşılaştırması
```

**Yöntemler**

| Ad parçası | Anlamı |
|:--|:--|
| `tensor` | Tüm katmana tek ölçek |
| `channel` | İlk boyutun her dilimine bir ölçek |
| `gN` | Her satırda ardışık N değere bir ölçek |
| `asym` | Aralık sıfır etrafında bakışık değil; sıfır noktası saklanır |
| `mse` | Aralık, karesel hata en küçük olacak biçimde daraltılır; uçlar kırpılır |

**Ölçütler.** SQNR = 10·log₁₀(Σx² / Σ(x−x̂)²); yüksek olması iyidir ve her 6 dB yaklaşık 1 bitlik
çözünürlüktür. Yanında kosinüs benzerliği, en büyük mutlak hata, kırpılan eleman sayısı ve boyut
verilir. Boyut; paketlenmiş değerleri, grup başına 4 baytlık ölçeği ve varsa 1 baytlık sıfır noktasını
kapsar.

## 3. Repo ve Klasör Ağacı

```text
quant-audit/
├── src/
│   ├── main.rs     komutlar: audit, compare, gen, bench
│   ├── quant.rs    nicemleme ve hata ölçütleri
│   ├── model.rs    safetensors okuma ve yazma
│   ├── report.rs   denetim raporu, taban çizgisi, ad eşleştirme
│   └── synth.rs    sentetik örnek model
├── tests/audit.rs
├── python/pt2safetensors.py   .pt dosyasını torch kurmadan çevirir
├── data/           sentetik model ve taban çizgisi
├── results/        ölçüm çıktıları
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

```sh
cargo test --locked
cargo run --release --locked -- audit data/synthetic.safetensors --baseline data/baseline.json
cargo run --release --locked -- bench | tee results/bench.md
```

Sentetik model 42 tohumuyla üretilir; test, üretecin depodaki dosyayla birebir aynı baytları
verdiğini ve sonuçların taban çizgisinden 0,001 dB'den fazla düşmediğini doğrular. CI aynı
karşılaştırmayı komut satırından da yapar.

Nicemleme kodunun doğruluğu ayrıca kurama göre sınanır: düzgün dağılan veride SQNR 20·log₁₀(adım
sayısı) olmalıdır. INT8 ve INT4 için ölçülen değer bu değerden 0,1 dB'den az sapar.

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Durum | Davranış |
|:--|:--|
| Ölçek sıfır ya da temsil edilemeyecek kadar küçük | Sıfıra bölünmez; grup 0 sayılır ve "sıfır ölçekli grup" sütununda görünür |
| `f32` uçlarında taşma | Sonuç sonlu değere sınırlanır |
| Kırpılan değerler | Sayılır ve raporlanır |
| NaN ya da sonsuz içeren katman | Nicemlenmez; değer sayısıyla listelenir |
| Ad uyuşmazlığı | İki yönde listelenir; aynı biçimli tek aday varsa önerilir |
| Biçim farkı | İki biçim yan yana yazılır |
| Bozuk ya da yarım dosya | Çıkış kodu 2 ve açık ileti |
| Regresyon ya da eşleşmeyen tensör | Çıkış kodu 1 |

Taşma satırı bir testin bulduğu gerçek bir hatadan geldi. İlk sürümde en büyük `f32` değeri geri
çarpılırken yuvarlama yüzünden sonsuza dönüşüyordu.

`.pt` dosyaları pickle içerir ve normal yükleme dosyadaki kodu çalıştırabilir. Çevirici bütün
sınıfları etkisiz yer tutucularla değiştirir.

## 6. Deney Protokolü ve Metrik Tabloları

Ortam: Intel i5-13500H, Windows 11, Rust 1.100, release derleme.

### 6.1 Sentetik model: her katman bir sorunu temsil ediyor

SQNR, dB:

| Katman | int8-tensor | int8-channel | int8-channel-asym | int4-channel | int4-g32 | int4-g32-asym |
|:--|--:|--:|--:|--:|--:|--:|
| normal | 40,4 | 43,9 | 44,8 | 18,8 | 20,4 | 22,0 |
| outlier (az sayıda 50 kat büyük değer) | **21,8** | 39,1 | 42,8 | 16,0 | 19,3 | 21,4 |
| uneven_rows (satırlar arası 1000 kat fark) | 32,4 | 43,9 | 44,8 | 18,8 | 20,3 | 22,0 |
| one_sided (hep pozitif) | 47,8 | 49,4 | **55,5** | 24,2 | 24,9 | 31,6 |
| pruned (satırların yarısı sıfır) | 40,7 | 43,5 | 44,3 | 18,4 | 20,2 | 21,7 |
| conv | 41,5 | 43,8 | 44,6 | 18,7 | 20,5 | 22,1 |

- Birkaç aykırı değer, tek ölçekli INT8'i yaklaşık 19 dB (3 bit) kötüleştiriyor. Satır başına ölçek
  bunun büyük kısmını geri alıyor.
- Budanmış katmanda 128 satırın 64'ü sıfır ölçekli olarak raporlandı.
- `uneven_rows` satırında tek ölçek 32,4 dB verir, ancak bu toplam enerjiye bakan bir sayıdır. Küçük
  satırlar çok daha fazla bozulur; SQNR bunu gizler.

### 6.2 Gerçek ağırlıklar: iki YOLOv8 denetim noktası

Yazarın kendi verisiyle eğittiği iki modelin F16 denetim noktaları `pt2safetensors.py` ile
çevrilip denetlendi. Ağırlıklar depoda yoktur.

| Yöntem | YOLOv8n ortanca | YOLOv8n en kötü | Küçülme | YOLOv8s ortanca | YOLOv8s en kötü | Küçülme |
|:--|--:|--:|--:|--:|--:|--:|
| int8-tensor | 34,4 | 27,5 | 1,98x | 31,9 | 24,7 | 1,99x |
| int8-channel | 39,8 | 32,7 | 1,97x | 39,0 | 31,7 | 1,98x |
| int8-channel-asym | 41,0 | 34,0 | 1,96x | 40,0 | 33,2 | 1,98x |
| int4-channel | 14,8 | **8,0** | 3,83x | 13,8 | **7,5** | 3,91x |
| int4-g32 | 19,0 | 16,6 | 3,14x | 19,2 | 16,5 | 3,17x |
| int4-g32-asym | 21,2 | 18,8 | 2,99x | 21,4 | 19,6 | 3,02x |
| int4-g32-mse | 19,4 | 16,9 | 3,14x | 19,7 | 16,8 | 3,17x |

- **INT8 kazancı 4 değil 2 kattır,** çünkü dosya zaten F16'dır. "4 kat küçülür" sözü F32'ye göredir.
- **En kötü katmanların çoğu algılama başlığında** (`model.22.cv2`), yani kutu koordinatlarını üreten
  bölümde. Karışık duyarlıkta yüksek bitte bırakılacak ilk aday burasıdır.
- **INT4'te süzgeç başına tek ölçek yetmiyor.** 32'li gruplar en kötü katmanı 8-9 dB iyileştiriyor;
  bedeli daha az küçülme.
- **Aralık daraltma (`mse`) az kazandırdı:** ortancada 0,4-0,5 dB. Sıfır noktası eklemek aynı grupta
  yaklaşık 2,2 dB kazandırdı.

### 6.3 Hız

21,0 milyon parametreli sentetik model, 16 mantıksal çekirdek, beş çalışmanın en iyisi:

| Yöntem | Süre (ms) | Milyon parametre/s |
|:--|--:|--:|
| int8-tensor | 56,4 | 372 |
| int8-channel | 36,9 | 568 |
| int4-g32 | 58,2 | 360 |
| int4-g32-mse | 1232,5 | 17 |

Paralellik katman düzeyindedir. Tek bir dev katman tek çekirdekte işlenir.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Donanım çekirdeği yoktur.** Nicemlenmiş çıkarımın hızı ölçülmedi; küçülme hızlanma demek değildir.
- **SQNR başarı ölçütü değildir.** YOLOv8 modellerinin nicemleme sonrası mAP değeri ölçülmedi. Araç
  hangi katmana bakılacağını söyler, modelin kullanılabilir kalıp kalmadığını söylemez.
- **Aktivasyonlar kapsam dışı.** Tam INT8 çıkarımda hatanın önemli bir bölümü aktivasyonlardan gelir.
- **GPTQ, AWQ ya da GGUF biçimlerinin birebir karşılığı değildir.** Düzgün adımlı, katmandan bağımsız
  nicemlemenin hatasını verir.
- **Tek boyutlu tensörler nicemlenmez** ve toplam boyuta özgün hâliyle eklenir.
- **Dosya belleğe bütünüyle okunur** ve F32'ye açılır. F16 bir model için gereken bellek dosya
  boyutunun yaklaşık üç katıdır.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve `cargo test` yerelde geçiyor
- [x] Katman başına hata ve bellek raporu tek komutla üretiliyor
- [x] Sıfır ölçek, taşma, NaN ve ad uyuşmazlığı test ediliyor
- [x] Taban çizgisi kötüleşmede çıkış kodu 1 veriyor
- [x] Nicemleme kodu kuramsal değerle karşılaştırıldı
- [x] Gerçek ağırlıklarla denendi
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] SQNR ile gerçek başarı kaybı arasındaki ilişki ölçüldü
