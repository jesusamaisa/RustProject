# schema-gate: Model Çıktısını Şemaya Uydurmak

## 1. Amaç ve Problem Tanımı

Bir programın dil modelini kullanabilmesi için yanıtın yapısı bilinmelidir. Model ise JSON'un önüne
"Tabii, işte sonuç:" yazar, kod bloğunu kapatmayı unutur, alan adını değiştirir ya da sayı yerine
"10,5 TL" döndürür. Her uygulama bu hataları kendi düzenli ifadeleriyle yakalamaya çalışır.

`schema-gate` bu işi tek yerde toplar ve dört soruyu ölçer:

1. Yanıtların ne kadarı ilk seferde geçerlidir?
2. Onarımla birlikte ne kadarı geçerli hale gelir?
3. Onarım kaç ek token harcar?
4. Geçerli yanıtların ne kadarı gerçekten doğrudur?

## 2. Mimari ve Veri Akışı

```text
 istem + şema (+ örnek) ──▶ model ──▶ metin
        ▲                              │
        │                              ▼
        │                   1. ayıkla: tüm metin / kod bloğu / düz yazı içi
        │                              │
        │                   2. söz dizimini düzelt: sondaki virgül, // yorum, True/None
        │                              │
        │                   3. şemaya göre denetle, ihlali sınıflandır
        │                              │
        │   hata listesi +             ├─ geçerli ──▶ değer + kayıt
        └── son çıktı ◀── hak var ─────┤
                                       └─ hak yok / aynı çıktı yinelendi ──▶ hata + kayıt
```

Üç ilke:

- **Önce ucuz yol.** Ayıklama ve söz dizimi düzeltme yereldir, token harcamaz. Modele ancak bunlar
  yetmezse yeniden sorulur.
- **Veri uydurulmaz.** Düzeltme yalnızca anlamı değiştirmeyen hatalara dokunur. Yarıda kesilmiş JSON
  tamamlanmaz; içindeki bitmiş bir alt nesne de yanıt sayılmaz.
- **Onarım istemi sınırlıdır.** Yalnızca son çıktıyı (en çok 4000 karakter) ve en çok 10 hatayı
  içerir. Deneme sayısı arttıkça büyümez.

### İhlal sınıfları

| Sınıf | Anlamı |
|:--|:--|
| `no_json`, `syntax`, `truncated`, `too_large` | JSON yok, bozuk, yarım ya da sınırdan büyük |
| `ambiguous` | Birbirinden farklı birden çok geçerli yanıt var; kapı seçim yapmaz |
| `schema_echo` | Model veri yerine şemanın kendisini yazmış |
| `missing_field`, `unexpected_field` | Zorunlu alan yok, izinsiz alan var |
| `wrong_type`, `not_allowed`, `out_of_range`, `pattern` | Değer kurala uymuyor |
| `other` | `anyOf`, `oneOf`, `not` gibi bileşik kurallar |

## 3. Repo ve Klasör Ağacı

```text
schema-gate/
├── src/
│   ├── lib.rs        dışa açılan arayüz ve çalışan örnek
│   ├── extract.rs    metinden JSON bulma, söz dizimi düzeltme
│   ├── gate.rs       doğrulama, sınıflandırma, onarım döngüsü
│   ├── provider.rs   sağlayıcı arayüzü, sahte model, OpenAI uyumlu istemci
│   └── main.rs       komutlar: check, bench, run
├── tests/gate.rs     davranış testleri
├── data/             örnek şema, 20 görev, örnek yanıt
├── results/          ölçüm çıktıları ve modelin ham yanıtları
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

```sh
cargo test --all-features --locked
cargo run --release --locked -- bench | tee results/bench.md
```

Bu iki komut ağ ve anahtar gerektirmez; `bench` sabit tohumla her seferinde aynı tabloyu üretir.

Gerçek model ölçümü için Ollama ve `phi3.5` gerekir:

```sh
cargo run --release --locked -- run --model phi3.5 --example data/example.json \
  --records results/phi35-ornek-records.jsonl
```

İstekler sıcaklık 0 ve tohum 42 ile gönderilir. Yine de farklı Ollama sürümü ya da donanım farklı
metin üretebilir. Bu yüzden ham yanıtlar `results/*-records.jsonl` dosyalarında saklanır.

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Durum | Davranış |
|:--|:--|
| Deneme hakkı bitti | `Exhausted`; tüm denemelerin kaydı döner |
| Model aynı geçersiz çıktıyı yineledi | `Stalled`; kalan haklar harcanmaz |
| Sağlayıcı hatası | `Provider`; o ana kadarki kayıt korunur |
| Çıktı 64 KiB'den büyük | Ayrıştırılmaz, `too_large` |
| Yinelenen JSON anahtarı | Hata sayılır; sessizce sonuncusu alınmaz |
| Şema geçersiz ya da uzak `$ref` içeriyor | `Gate::new` hata verir, ağa çıkılmaz |
| Örnek yanıt şemaya uymuyor | `with_example` hata verir |

Önceki çıktı, onarım istemine "yalnızca veri" uyarısıyla ve ayraç içinde konur. Bu, çıktıya sızmış
yönergelerin etkisini azaltır ama kesin bir koruma değildir.

## 6. Deney Protokolü ve Metrik Tabloları

### 6.1 Sahte modelle aşamaların katkısı

Sahte model geçerli bir yanıtı önceden belirlenmiş olasılıklarla bozar; onarım isteğinde bu
olasılıklar yarıya iner. 5000 istek, tohum 42. **Hata oranları varsayımdır**, bir modelin ölçümü
değildir. Tablo, kapının mekanizmasını sınar.

| Aşama (en çok 2 onarım) | Geçerli çıktı |
|:--|--:|
| Yalnızca ayrıştırıcı ve şema | %43,0 |
| + metinden ayıklama | %72,4 |
| + söz dizimi düzeltme (ilk geçiş) | %78,3 |
| + en çok 2 onarım isteği | %99,9 |

| En çok onarım | Sonuçta geçerli | Ek token |
|--:|--:|--:|
| 0 | %79,2 | %0,0 |
| 1 | %97,9 | %46,8 |
| 2 | %99,9 | %51,7 |
| 3 | %100,0 | %52,0 |

Bu kurulumda geçerli çıktının otuz beş puanı hiç token harcamadan, yerel aşamalardan gelir. Token
burada sözcük sayısıyla yaklaşık olarak hesaplanır.

### 6.2 Gerçek model: phi3.5

20 Türkçe müşteri iletisi, Ollama 0.3.12, `phi3.5` (3,8 milyar parametre), en çok 2 onarım. Beş alanlı
şema: kategori, sipariş numarası, tutar, iade isteği, özet.

| Ayar | İlk geçiş | Sonuçta geçerli | Ek token | Dört alanı da doğru |
|:--|--:|--:|--:|--:|
| İlk istem | 2/20 | 2/20 | %301,5 | 0/2 |
| + şemayı yazma uyarısı | 2/20 | 4/20 | %295,2 | 0/4 |
| + örnek yanıt | 11/20 | 15/20 | %130,2 | 5/15 |

Bu tablo üç şey öğretir:

1. **Onarım, kötü istemi kurtarmaz.** İlk istemde model yanıt yerine şemanın kendisini yazdı. Onarım
   isteği de kopyalanmış şemayı modele geri gösterdiği için aynı hata sürdü ve harcanan token dört
   katına çıktı. `schema_echo` sınıfı bu gözlemden doğdu.
2. **Tek örnek, iki onarım hakkından daha etkiliydi.** Örnek yanıt ilk geçişi %10'dan %55'e çıkardı
   ve ek token yükünü yarıdan fazla azalttı.
3. **Geçerli olmak doğru olmak değildir.** Örnekli ayarda 15 geçerli yanıtın yalnızca 5'inde dört
   alan da doğruydu:

| Alan (15 geçerli yanıtta) | Doğru |
|:--|--:|
| `siparis_no` | 13 |
| `tutar_tl` | 13 |
| `kategori` | 9 |
| `iade_istiyor` | 9 |

İstem değişiklikleri bu 20 göreve bakılarak yapıldı; ayrı bir test kümesi yoktur. 20 görev oran
tahmini için de azdır. Rakamlar yönü gösterir, kesin başarı oranı olarak okunmamalıdır. `phi3.5`
Türkçede zayıf, küçük bir modeldir; daha güçlü modellerde ilk geçiş oranının yükselmesi beklenir.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Üretim kısıtlanmaz.** Doğrulama sonradan yapılır. Model sağlayıcınız kısıtlı üretimi
  destekliyorsa söz dizimi hatalarını kaynağında önler; bu kapı o durumda da içerik kurallarını
  denetlemek için kullanılabilir.
- **Anlam denetlenmez.** Şema, tutarın sayı olduğunu söyler; doğru tutar olduğunu söyleyemez.
- **Onarım modeli tahmine zorlayabilir.** Zorunlu alan metinde yoksa model değer uydurabilir. Şemada
  bilinmeyen değerler için `null` seçeneği bırakılmalıdır.
- **Arayüz eşzamanlıdır.** `Provider` çağrıyı bekletir; async uygulamada ayrı iş parçacığı gerekir.
- **Akış desteklenmez.** Yanıtın tamamı beklenir.
- **Kayıtlar ham çıktıyı içerir.** Kişisel veri taşıyabilir.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve testler tüm özelliklerle yerelde geçiyor
- [x] Her ihlal sınıfının testi var (`other` dışında)
- [x] Deneme sayısı, çıktı boyutu ve onarım istemi sınırlı; üçü de test altında
- [x] Gerçek bir yerel modelle ölçüldü, ham yanıtlar depoda
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] Ayrı bir test kümesi ve daha güçlü bir modelle ölçüldü
