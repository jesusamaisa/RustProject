# drift-stream: Akan Veride Dağılım Kaymasını Algılamak

## 1. Amaç ve Problem Tanımı

Bir model eğitildiği veriye benzeyen girdide iyi çalışır. Girdi zamanla değişirse tahminler sessizce
kötüleşir; hata iletisi çıkmaz. Gerçek etiketler haftalar sonra geldiği için, girdinin dağılımını
izlemek çoğu zaman eldeki en erken uyarıdır.

İyi bir uyarı sistemi iki hatayı dengeler: kayma varken susmak ve kayma yokken alarm çalmak. Bu bölüm
üç ölçütü (PSI, KS/ki-kare, entropi) aynı koşullarda karşılaştırır ve şunları ölçer:

1. Kayma yokken pencerelerin ne kadarı alarm verir?
2. Kayma başladıktan kaç satır sonra fark edilir?
3. Yaygın "PSI > 0,2" kuralı ne kadarını yakalar?
4. Bir pencerenin işlem süresi nedir?

## 2. Mimari ve Veri Akışı

```text
 referans.csv ──fit──▶ profile.json
                       · onluk dilim sınırları, kutu sayıları
                       · KS için sıralı örnek
                       · pencere boyuna göre kalibre PSI ve entropi eşikleri
                              │
 akis.csv ──▶ satır denetimi ─┼─ bozuk ──▶ quarantine.csv (satır no, neden, alanlar)
 (ya da stdin)     │          │
                   ▼          ▼
              500 satırlık pencere ──▶ kolon başına PSI, test, entropi ──▶ report.md
                                                                          windows.jsonl
```

| Ölçüt | Sayısal kolon | Kategorik kolon | Alarm eşiği |
|:--|:--|:--|:--|
| PSI | 10 kutu | değer başına kutu + "görülmemiş" | Referanstan yeniden örnekleme |
| Test | İki örneklem KS | Ki-kare homojenlik | p değeri |
| Entropi farkı | 10 kutu | değer başına kutu | Referanstan yeniden örnekleme |

**Eşikler neden kalibre ediliyor?** PSI'nin kayma yokken aldığı değer pencere boyuna ve kutu sayısına
bağlıdır. `fit`, referanstan on binlerce rastgele pencere çeker ve eşiği bu değerlerin üst kuyruğuna
koyar. Hedeflenen pencere başına alarm olasılığı (varsayılan %1) kolon ve ölçüt sayısına bölünür
(Bonferroni düzeltmesi).

## 3. Repo ve Klasör Ağacı

```text
drift-stream/
├── src/
│   ├── main.rs      komutlar: fit, run, demo, bench
│   ├── stats.rs     PSI, entropi, KS, ki-kare
│   ├── profile.rs   referans özeti, eşik kalibrasyonu, biçim denetimi
│   ├── monitor.rs   satır denetimi, pencereleme, puanlama
│   └── synth.rs     kayma enjekte edilebilen sentetik veri
├── tests/cli.rs     uçtan uca testler
├── results/         ölçüm çıktıları
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

```sh
cargo test --locked
cargo run --release --locked -- demo
cargo run --release --locked -- bench | tee results/bench.md
```

Veri üretimi ve eşik kalibrasyonu tohumlu bir üreteç kullanır; aynı tohum aynı tabloyu verir. Yalnızca
süre ölçümleri makineye bağlıdır. Dış veri indirilmez.

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Durum | Davranış | Neden kodu |
|:--|:--|:--|
| Satırda alan eksik ya da fazla | Karantina | `field_count` |
| Boş değer | Karantina | `empty` |
| Sayısal kolonda metin | Karantina | `not_a_number` |
| `NaN`, `inf` | Karantina | `not_finite` |
| `schema_version` kolonu profille uyuşmuyor | Karantina | `schema_version` |
| Geçersiz UTF-8 | Karantina | `invalid_utf8` |
| Başlıkta beklenen kolon yok | Çalışma durur, eksik kolonlar yazılır | – |
| Profil dosyası başka biçimde | Çalışma durur, yeniden üretim istenir | – |
| Karantina payı %5'i aştı | Pencere "karantina" alarmı verir | – |
| Akışın tamamı bozuk | Bir pencere boyu rette bir uyarı çıkar | – |
| Referansta `NaN` ya da karışık tür | `fit` durur | – |

Bir satırın tüm alanları denetlenmeden hiçbir sayaç değişmez. Yarısı geçerli bir satır bu yüzden
istatistiğe iz bırakmaz. Görülmemiş kategori değeri hata değildir, kayma belirtisidir: ayrı bir kutuda
sayılır.

## 6. Deney Protokolü ve Metrik Tabloları

Ortam: Intel i5-13500H, Windows 11, Rust 1.100, release derleme. Referans 20.000 satır, 5 kolon
(3 sayısal, 2 kategorik), pencere 500 satır. 10 farklı referans kullanıldı.

### 6.1 Yanlış alarm

Kayma içermeyen 5000 pencere:

| Kural | Alarm veren pencere | Oran |
|:--|--:|--:|
| PSI (kalibre eşik) | 18 | %0,36 |
| KS / ki-kare | 15 | %0,30 |
| Entropi (kalibre eşik) | 21 | %0,42 |
| Üçü birlikte | 39 | %0,78 |
| Sabit PSI > 0,1 | 0 | %0,00 |
| Sabit PSI > 0,2 | 0 | %0,00 |

Birleşik oran hedeflenen %1'in altındadır.

### 6.2 Algılama gecikmesi

Her satır 100 denemedir. Kayma, pencere sınırına denk gelmeyen bir satırda başlar ve sonrasında
20.000 satır izlenir. Gecikme, kaymanın başladığı satırdan ilk alarm penceresinin sonuna kadardır.

| Kayma | Tür | Algılanan | Ortanca (satır) | p95 (satır) | Sabit PSI > 0,2 |
|:--|:--|--:|--:|--:|--:|
| Ortalama +0,1σ | ani | 94/100 | 3482 | 17871 | 0/100 |
| Ortalama +0,25σ | ani | 100/100 | 631 | 966 | 0/100 |
| Ortalama +0,5σ | ani | 100/100 | 447 | 686 | 100/100 |
| Ortalama +1σ | ani | 100/100 | 355 | 576 | 100/100 |
| Ortalama +1σ | kademeli | 100/100 | 2003 | 2854 | 100/100 |
| Yayılım ×1,3 | ani | 100/100 | 558 | 852 | 4/100 |
| Kanal payı 10 puan | ani | 100/100 | 631 | 1114 | 0/100 |
| Kanal payı 10 puan | kademeli | 100/100 | 6464 | 8575 | 0/100 |
| Yeni kanal, pay %2 | ani | 100/100 | 318 | 540 | 100/100 |

"Kademeli" kayma tam gücüne 10.000 satırda ulaşır.

- Sabit 0,2 eşiği yanlış alarm vermez, ama kanal payındaki 10 puanlık değişimi 200 denemenin
  hiçbirinde görmez. Sessizliği duyarsızlığından gelir.
- Hiçbir ölçüt tek başına yetmez. Yayılım değiştiğinde ilk alarmda KS 100 denemenin 27'sinde, PSI
  99'unda çaldı. Küçük ortalama kaymasında (+0,1σ) ise sıra tersine döndü: KS 83, PSI 29.
- +0,1σ satırındaki başarı biraz şişkindir. Uzun bekleyişte tek kolonun yanlış alarm verme olasılığı
  da birikir; 94 algılamanın birkaçı rastlantı olabilir.

### 6.3 İşlem süresi

5 kolon, tek iş parçacığı, 200.000 satır, satırlar bellekte (CSV okuma hariç):

| Pencere | Pencere başına (ms) | Satır/s |
|--:|--:|--:|
| 500 | 0,428 | 1.167.741 |
| 2.000 | 1,337 | 1.495.962 |
| 10.000 | 10,032 | 996.825 |

Süre duvar saatidir; tek iş parçacıklı çalışmada CPU süresine yakındır, ama ayrıca ölçülmedi.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Otomatik yeniden eğitim yoktur.** Araç alarm üretir; ne yapılacağına insan karar verir.
- **Kayma, hata demek değildir.** Dağılım değişip model başarısı aynı kalabilir. Tersi de olur: girdi
  aynı görünürken girdi-çıktı ilişkisi değişebilir. Bu araç ikincisini göremez.
- **Veri sentetiktir.** Satırlar birbirinden bağımsız üretildi. Gerçek akışta ardışık satırlar
  benzerdir; bu durumda yanlış alarm oranı tablodakinden yüksek çıkar.
- **Kolonlar arası ilişki izlenmez.**
- **Kayma alarmı yinelenir.** Kayma sürdükçe her pencere alarm verir; bastırma ya da gruplama yoktur.
- **Son eksik pencere değerlendirilmez.** Raporda kaç satırın dışarıda kaldığı yazar.
- **Karantina dosyası ham veriyi içerir.** Kişisel veri taşıyan akışlarda erişimi sınırlanmalıdır.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve `cargo test` yerelde geçiyor
- [x] `demo` tek komutla veri, profil, karantina ve rapor üretiyor
- [x] Enjekte edilen altı bozuk satırın altısı doğru nedenle ayrılıyor (test)
- [x] Yanlış alarm oranı kaymasız veride ölçüldü ve test ile sınırlandı
- [x] Ani ve kademeli kaymanın gecikmesi ayrı ayrı raporlandı
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] Gerçek bir üretim akışıyla denendi
