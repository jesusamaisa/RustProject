# llm-edge-rs: Tek Düğümde Öngörülebilir LLM Sunumu

## 1. Amaç ve Problem Tanımı

Küçük bir makinede dil modeli sunarken asıl zorluk modeli çalıştırmak değil, yük altında öngörülebilir
kalmaktır. Sınırsız kuyruk herkesi yavaşlatır. Bağlantısı kopmuş bir istemci için üretime devam etmek
işlemciyi boşa harcar. Bağlam penceresini aşan istem, sessizce kesilirse yanlış yanıt doğurur.

`llm-edge-rs` bu kararları açık hale getirir. Ölçülen sorular:

1. İlk token'a kadar geçen süre (TTFT) ve token/s, eşzamanlı istemci sayısıyla nasıl değişiyor?
2. Kuyruk dolunca ne oluyor?
3. İstemci ayrılınca kaynak ne kadar sürede geri geliyor?
4. Aynı tohum, yük altında da aynı metni veriyor mu?

## 2. Mimari ve Veri Akışı

```text
 istemci ──POST /v1/completions──▶ llm-edge (axum)
    ▲                                 │ doğrula, token'lara ayır, bağlama sığdır
    │                                 ▼
    │                         sınırlı FIFO kuyruk ──dolu──▶ 429 queue_full
    │                                 │       └──süre doldu──▶ 503 queue_timeout
    │                                 ▼
    │                     slot iş parçacıkları (N adet)
    │                        istemi 64'lük parçalarla işle
    │                        token üret ─▶ örnekle (tohumlu) ─▶ metne çevir
    │                                 │
    └────────── SSE parçaları ◀───────┘   alıcı düştüyse: üretimi bırak, slotu boşalt

 edge-core      kuyruk, slotlar, motor arayüzü, GGUF motoru, tokenizer (HTTP bilmez)
 llm-edge       HTTP, hata eşlemesi, metrikler, kapanış
 edge-loadgen   yük üreteci ve ölçüm
```

- **Durum kodu slot alınınca gönderilir.** 200 yanıtını önce gönderip sonra kuyruk hatası vermek
  istemciyi yanıltırdı.
- **İptal, kanalın kapanmasıdır.** Bağlantı kopunca alıcı düşer; üretici bir sonraki token'da ya da
  istem parçasında bunu görüp slotu bırakır.
- **Kendi SentencePiece tokenizer'ı vardır.** Kullanılan candle sürümünün GGUF'tan tokenizer kurma
  desteği yalnızca `gpt2` türünü kapsıyordu.

## 3. Repo ve Klasör Ağacı

```text
llm-edge-rs/
├── crates/
│   ├── edge-core/      zamanlayıcı, motorlar (mock, gguf), tokenizer, küçük model üreteci
│   ├── llm-edge/       sunucu: api.rs, config.rs, metrics.rs, main.rs
│   └── edge-loadgen/   yük üreteci
├── data/prompts.jsonl  sabit istemler
├── results/            ölçüm çıktıları
├── Dockerfile, compose.yaml, Makefile
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

```sh
cargo test --workspace --locked
cargo run --release -p llm-edge -- serve --slots 4 --queue 4
cargo run --release -p edge-loadgen -- --concurrency 1,4,8,16 --requests 64 --cancel-probes 20
```

Tohum verilmezse 42 kullanılır ve yanıtta bildirilir. Yük üreteci aynı istemi ve tohumu tekrar tekrar
gönderir; farklı metin gelirse "Farklı çıktı" sütununda sayar. Bütün ölçümlerde bu sayı 0'dır. Garanti
aynı makine ve aynı derleme içindir; farklı işlemcide kayan nokta sonuçları değişebilir.

Testler dış model indirmez. `make-tiny`, birkaç yüz KB'tan küçük, rastgele ağırlıklı geçerli bir GGUF
üretir ve testler gerçek çıkarım yolunu bununla çalıştırır.

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Durum | Davranış |
|:--|:--|
| Kuyruk dolu | 429 `queue_full`, `Retry-After: 1` |
| Kuyrukta bekleme süresi doldu | 503 `queue_timeout`; iş kuyruktan çıkar |
| Model yükleniyor ya da sunucu kapanıyor | 503 `not_ready` / `draining` |
| İstem bağlama sığmıyor | `truncate`: baştan kesilir, kesilen token sayısı yanıtta yazar. `reject`: 400 `context_length_exceeded` |
| İstemci ayrıldı | Üretim durur, slot boşalır |
| İstemci bağlı ama okumuyor | 10 sn sonra kesilir |
| Motor panikledi | Yakalanır; istek hata alır, slot çalışmayı sürdürür |
| Geçersiz alan ya da değer | 400 ya da 422; bilinmeyen alan sessizce yok sayılmaz |
| İstek gövdesi 1 MiB'den büyük | 413 |
| SIGTERM ya da Ctrl+C | Yeni istek alınmaz, süren işler bitirilir |

Metrikler `/metrics` altındadır: TTFT, kuyruk bekleme süresi, token/s, kuyruk derinliği, etkin istek,
ret nedenleri ve bellek. İstem metni günlüğe yazılmaz.

Sunucuda kimlik doğrulama yoktur. Dış ağa açılacaksa önüne kimlik doğrulayan bir vekil konmalıdır.

## 6. Deney Protokolü ve Metrik Tabloları

Ortam: Intel i5-13500H (12 fiziksel, 16 mantıksal çekirdek), 31,7 GB RAM, Windows 11, Rust 1.100,
release derleme. Yük üreteci aynı makinededir. VRAM ölçülmedi, çünkü GPU desteği yoktur.

### 6.1 Zamanlayıcı (mock motor)

4 slot, 4 kuyruk yeri, 64 istek, istek başına 64 token. Motor token başına 5 ms bekler; bu tablo
modelin değil kuyruğun davranışını gösterir.

| İstemci | 200 | 429 | TTFT p50 (ms) | p95 | p99 | token/s (toplam) |
|--:|--:|--:|--:|--:|--:|--:|
| 1 | 64 | 0 | 7,9 | 15,1 | 20,5 | 181,9 |
| 4 | 64 | 0 | 7,9 | 15,2 | 15,4 | 721,0 |
| 8 | 64 | 0 | 357,9 | 366,6 | 367,5 | 724,1 |
| 16 | 8 | 56 | 10,5 | 361,7 | 361,7 | 719,8 |

4 istemciye kadar üretim doğrusal artar. 8 istemcide toplam hız aynı kalır, fazlalık kuyrukta bekler.
16 istemcide kuyruk dolar ve 56 istek hemen 429 alır; kabul edilen 8 istek bundan etkilenmez. Yük
üreteci 429'dan sonra yeniden denemez, bu yüzden ret oranı gerçek istemcilerde farklı olur.

İstemci ayrıldıktan sonra slotun boşalması (20 deneme): p50 7,3 ms, p95 19,3 ms.

### 6.2 Gerçek çıkarım yolu (rastgele ağırlıklı küçük GGUF)

| İstemci | TTFT p50 (ms) | p95 | p99 | token/s (istek) | token/s (toplam) | Tepe bellek (MiB) |
|--:|--:|--:|--:|--:|--:|--:|
| 1 | 2,7 | 9,8 | 21,8 | 3741,3 | 2784,2 | 11 |
| 4 | 2,3 | 12,0 | 13,5 | 2365,3 | 8101,9 | 16 |
| 8 | 48,2 | 108,8 | 129,6 | 1155,4 | 3627,9 | 18 |

Model birkaç yüz KB'tan küçüktür; bu sayılar sunucu katmanının ek yükünü gösterir, gerçek bir modelin
hızını değil.

### 6.3 Hesap iş parçacığı sayısı

candle, matris çarpımını iş parçacıklarına böler ve hepsinin bitmesini etkin bekleyerek karşılar.
Birden çok slot aynı anda hesap yapınca bekleyenler, hesap yapanların çekirdeklerini tüketir. İlk
sürümde varsayılan 16 iş parçacığıyla küçük modelde eşzamanlı istemci eklemek toplam hızı düşürüyordu:

| İstemci | Önce: varsayılan ayar (token/s) | Sonra: 8 iş parçacığı (token/s) |
|--:|--:|--:|
| 1 | 2263,6 | 2784,2 |
| 4 | 89,8 | 8101,9 |
| 8 | 61,9 | 3627,9 |

7B modelde (Mistral 7B Q4_0 türevi) aynı tarama:

| İş parçacığı | 1 slot (token/s) | 2 slot (token/s) |
|--:|--:|--:|
| 4 | 1,2 | 1,3 |
| 8 | 2,0 | 2,0 |
| 12 | 1,6 | 1,6 |

Bu yüzden `--threads` varsayılanı mantıksal çekirdeklerin yarısıdır. Çok küçük modellerde daha azı daha
iyidir: aynı küçük modelde 4 istemciyle tek iş parçacığı 16.819 token/s verdi.

### 6.4 7B model

Mistral 7B Q4_0 türevi, bağlam 1024, 8 iş parçacığı, 8 istek, istek başına 24 token. Yükleme 2,9 sn.

| Slot = istemci | TTFT p50 (sn) | En uzun TTFT (sn) | token/s (istek) | token/s (toplam) | Tepe bellek (MiB) |
|--:|--:|--:|--:|--:|--:|
| 1 | 4,2 | 45,5 | 3,2 | 1,3 | 4455 |
| 2 | 5,7 | 46,9 | 1,4 | 1,4 | 4465 |

- **Bu hız etkileşimli kullanım için yetersizdir.** Ölçüm sırasında makinede yaklaşık 3 çekirdek ve
  5 GB bellek kullanan başka bir uygulama açıktı; boş makinede sonuç daha iyi olabilir, ama ölçülmedi.
- **İkinci slot toplam hızı neredeyse hiç artırmadı.** Slotlar istekleri birlikte hesaplamaz
  (toplu işleme yok), aynı işlemciyi paylaşır. Kazancı bellek açısından ucuz olmasıdır: model bir kez
  yüklenir, ek istek 10 MiB ekledi.
- 8 istekle p95 ve p99 en büyük değere eşittir; o yüzden tabloda en uzun değer verildi. Uzun TTFT
  değerleri uzun istemlerden gelir.
- İptal sonrası slotun boşalması (5 deneme): p50 297 ms, en uzun 2219 ms.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Tek düğüm, yalnızca CPU.** GPU desteği ve çok düğümlü dağıtım yoktur.
- **Toplu işleme yoktur.** Üretim hızı gereken yerde vLLM ya da llama.cpp sunucusu daha uygundur.
- **Model desteği dardır:** `llama` mimarisi, SentencePiece sözlüğü, en fazla 4096 token bağlam. Sohbet
  şablonu uygulanmaz.
- **API, OpenAI şemasının küçük bir alt kümesidir.** `stop`, `n`, `logprobs` gibi alanlar 422 döner.
- **İptal anlık değildir.** O anki token ya da 64 token'lık istem parçası bitene kadar sürer.
- **Bir satır `unsafe` vardır:** iş parçacığı sayısını belirleyen ortam değişkeni, başka iş parçacığı
  başlamadan önce ayarlanır. Kalan kodda `unsafe` derleyici ayarıyla yasaktır.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve `cargo test --workspace` yerelde geçiyor
- [x] API anahtarı ve model dosyası olmadan çalışıyor
- [x] 429, 503, bağlam taşması ve iptal entegrasyon testleriyle doğrulanıyor
- [x] TTFT p50/p95/p99, token/s ve bellek ölçüldü
- [x] Gerçek bir 7B modelle denendi
- [ ] Docker imajı kuruldu ve Compose çalıştırıldı (yalnızca `docker compose config` denetlendi)
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] 7B ölçümü boş bir makinede yinelendi
