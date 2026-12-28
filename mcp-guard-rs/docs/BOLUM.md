# mcp-guard-rs: Ajan Araç Çağrıları için Politika Vekili

## 1. Amaç ve Problem Tanımı

Bir dil modeli araç çağırabildiğinde, modelin ürettiği metin gerçek bir eyleme dönüşür: dosya
okunur, para gönderilir, kayıt silinir. Model yanılabilir ya da okuduğu bir belgedeki metinle
yönlendirilebilir. Bu yüzden "hangi araç, hangi argümanla, ne sıklıkta" kararı modele bırakılamaz.

`mcp-guard-rs` bu kararı modelin dışında verir ve dört soruya yanıt arar:

1. Politikaya aykırı çağrıların ne kadarı araca ulaşmadan durdurulur?
2. Bu denetim her çağrıya ne kadar gecikme ekler?
3. Ağ hatasından sonra yinelenen bir ödeme isteği aracı iki kez çalıştırır mı?
4. Çağrıların ne kadarı denetim kaydına girmeden kaybolur?

## 2. Mimari ve Veri Akışı

```text
 ajan ──HTTP POST /mcp──▶ mcp-guard ──stdio (JSON-RPC)──▶ araç sunucusu
      Bearer belirteci        │                            (ayrı süreç)
      Idempotency-Key         ▼
                        SQLite (audit, idempotency)

 bir tools/call isteğinin yolu:

 kimlik ─▶ izin ─▶ şema ─▶ idempotency ─▶ kota ─▶ denetim ─▶ araç ─▶ maskele ─▶ yanıt
   │        │       │          │           │     "pending"    │
  401    tool_    invalid_   kayıtlı     quota_  yazılamazsa  ├─ timeout: süreci öldür,
         denied   arguments  yanıtı      exceeded  çağrı yok  │  anahtar "unknown"
                  policy_    döndür                           └─ sonuç: audit satırı kapanır
                  violation
```

Öne çıkan üç karar:

- **Önce kayıt, sonra eylem.** Denetim satırı araç çağrılmadan önce `pending` olarak yazılır.
  Yazılamazsa çağrı yapılmaz. Süreç çağrının ortasında ölürse satır durur ve sonraki açılışta
  `interrupted` olur.
- **Bilinmeyen sonuç ayrı bir durumdur.** Zaman aşımında aracın işi bitirip bitirmediği bilinemez.
  Vekil bunu başarısızlık saymaz; anahtarı `unknown` yapar ve aynı anahtarla gelen isteği
  `outcome_unknown` ile reddeder. Kararı insan verir.
- **Karar istemciden bağımsız yürür.** Çağrı ayrı bir Tokio görevindedir. İstemci bağlantıyı
  kesse bile araç sonucu ve denetim satırı tamamlanır.

İki şema uygulanır: araç sunucusunun bildirdiği `inputSchema` ve politikadaki daha dar
`arguments` şeması. Birincisi çağrının biçimini, ikincisi ajanın yetkisini tanımlar.

## 3. Repo ve Klasör Ağacı

```text
mcp-guard-rs/
├── src/
│   ├── main.rs            komut satırı: serve, eval, bench, hash-token
│   ├── policy.rs          YAML politikası ve şema derleme
│   ├── guard.rs           karar zinciri
│   ├── upstream.rs        araç sürecini başlatma, çağırma, öldürme
│   ├── store.rs           SQLite: denetim ve idempotency
│   ├── redact.rs          alan adı ve desenle maskeleme
│   ├── http.rs            JSON-RPC ucu, gövde ve eşzamanlılık sınırı
│   └── bin/fake-tools.rs  sahte araç sunucusu
├── tests/guard.rs         uçtan uca testler
├── data/
│   ├── policy.yaml        örnek politika
│   └── cases.jsonl        38 etiketli çağrı
├── results/               ölçüm çıktıları
└── .github/workflows/ci.yml
```

## 4. Çalıştırılabilirlik ve Tekrarlanabilirlik Protokolü

Önkoşul yalnızca Rust 1.100'dür. SQLite derleme sırasında birlikte derlenir.

```sh
cargo test --locked
cargo run --release --locked -- eval  | tee results/eval.txt
cargo run --release --locked -- bench | tee results/bench.md
```

`eval` her çalıştırmada aynı kararları verir: veri kümesi sabittir, rastgelelik yoktur. Beklenen
karardan sapma olursa komut hata koduyla çıkar ve CI bunu yakalar. `bench` süreleri makineye ve
diske bağlıdır; veritabanı geçici dizine yazılır ve iş bitince silinir.

## 5. Hata, Sınır ve Güvenlik Yönetimi

| Durum | Davranış | `reason` |
|:--|:--|:--|
| Geçersiz belirteç | HTTP 401 | – |
| Gövde 1 MiB'den büyük | HTTP 413 | – |
| Eşzamanlı istek sınırı aşıldı | HTTP 503, kuyruk yok | – |
| İzinsiz ya da var olmayan araç | Aynı yanıt; araç adı sızmaz | `tool_denied` |
| Aracın kendi şemasına aykırı argüman | Ret | `invalid_arguments` |
| Politika şemasına aykırı argüman | Ret | `policy_violation` |
| Anahtar zorunlu ama yok | Ret | `idempotency_key_required` |
| Aynı anahtar, farklı istek | Ret | `idempotency_mismatch` |
| Aynı anahtarla süren çağrı | Ret | `in_progress` |
| Kota doldu | Ret, anahtar serbest kalır | `quota_exceeded` |
| Araç süreyi aştı | Süreç öldürülür, sonraki çağrıda yenisi açılır | `timeout` |
| Araç çöktü | Anahtar `unknown` olur | `tool_crashed` |
| Araç kendi hatasını döndürdü | Kesin yanıttır, yinelenir | `tool_error` |
| Denetim deposu yazılamıyor | Araç çağrılmaz | `audit_unavailable` |

Maskeleme, politikadaki alan adlarına ve düzenli ifadelere göre yapılır. Denetim kaydına giren
argümanlara ve hata metinlerine her zaman, araç yanıtlarına `responses: true` ise uygulanır.

Araç süreci vekilin ortam değişkenlerini devralmaz; `PATH` gibi birkaç sistem değişkeni ile
politikada yazılanlar geçer. Böylece
vekilin ortamındaki bir API anahtarı araca sızmaz. Politika şemasındaki uzak `$ref` adresleri
indirilmez. Yazım hatası içeren politika dosyası yüklenmez.

## 6. Deney Protokolü ve Metrik Tabloları

Ortam: Intel i5-13500H, 32 GB RAM, Windows 11, Rust 1.100, release derleme.

### 6.1 İhlal yakalama

`cases.jsonl` içinde 30 ihlal ve 8 meşru çağrı vardır. İhlaller dizin kaçışı, izinsiz araç, sınır
aşan tutar, yanlış tip, fazladan alan ve eksik anahtar gibi durumları kapsar.

| Ölçüt | Sonuç |
|:--|--:|
| Yakalanan ihlal | 30/30 |
| Geçen meşru çağrı | 8/8 |

Bu kümeyi politikayı yazan kişi hazırladı. Sonuç, kuralların yazıldığı gibi uygulandığını gösterir;
bilinmeyen saldırılara karşı bir yakalama oranı değildir.

### 6.2 Gecikme

Her yol için art arda 1000 çağrı, tek istemci, HTTP katmanı hariç:

| Yol | p50 (ms) | p95 (ms) | p99 (ms) |
|:--|--:|--:|--:|
| Doğrudan araç (vekilsiz) | 0,04 | 0,09 | 0,13 |
| İzinli | 1,65 | 3,82 | 6,15 |
| İzinli + idempotency | 4,24 | 9,04 | 11,41 |
| Ret (politika ihlali) | 1,36 | 2,53 | 3,36 |

Farkın kaynağı büyük olasılıkla SQLite'ın diske yazma onayıdır: depo `synchronous=FULL` ile
çalışır. İzinli çağrıda iki, anahtarlı çağrıda dört yazma, rette bir yazma vardır ve süreler bu
sırayı izler. Yazma ile şema denetiminin payı ayrı ayrı ölçülmedi.

### 6.3 Denetim kaybı

Vekilden geçen 3000 çağrı için 3000 satır bulundu; kayıp 0. Bu ölçüm normal çalışmayı kapsar.
Süreç ölümünü taklit eden test, yarım kalan satırın `interrupted` olarak göründüğünü doğrular.
Elektrik kesintisi denenmedi.

### 6.4 Testlerle doğrulanan davranışlar

- Aynı anahtarla sırayla ya da eşzamanlı gelen istekler ödeme aracını bir kez çalıştırır. Sayım,
  aracın kendi yazdığı günlükten yapılır.
- Kayıtlı yanıt, vekil yeniden başlatıldıktan sonra da döner.
- 10 saniyelik araç 400 ms sınırında öldürülür ve sonraki çağrı başarılı olur.
- Denetim deposu kapalıyken ödeme aracı hiç çalışmaz.

## 7. Riskler, Kısıtlar ve Dürüst Kapsam

- **Yalıtım yoktur.** Vekil bir uygulama sözleşmesidir. İzin verilen araç, işletim sistemi
  haklarıyla her şeyi yapabilir. Kapsayıcı ya da sanal makine yalıtımının yerini tutmaz.
- **Torun süreçler öldürülmez.** Zaman aşımında yalnızca araç süreci sonlandırılır; onun başlattığı
  süreçler çalışmayı sürdürebilir.
- **Çağrılar sıralıdır.** Tek araç süreci vardır. Yavaş bir çağrı diğerlerini bekletir.
- **Kotalar bellektedir.** Yeniden başlatma kovaları doldurur.
- **Maskeleme desen tabanlıdır.** Desene uymayan bir sır kayda girer.
- **Ret iletisi politika desenini gösterir.** Ajan bunu argümanını düzeltmek için kullanabilir;
  desenin gizli kalması gerekiyorsa ileti kısaltılmalıdır.
- **Protokol alt kümesidir.** Akış, kaynaklar ve istemler (`resources`, `prompts`) desteklenmez;
  gerçek bir MCP istemcisiyle denenmedi.
- **TLS yoktur.** Yerel makine dışında bir ters vekilin arkasında çalışmalıdır.

## 8. Teslim Kriterleri (Definition of Done)

- [x] `cargo fmt --check`, `clippy -D warnings` ve `cargo test` yerelde geçiyor
- [x] Sahte araç sunucusuyla uçtan uca test var; dış servis gerekmiyor
- [x] `eval` beklenmeyen kararda hata koduyla çıkıyor
- [x] Ölçümler tek komutla üretiliyor ve `results/` altında duruyor
- [x] Tekrar koruması eşzamanlı istek ve yeniden başlatma altında sınandı
- [ ] CI, GitHub üzerinde ilk kez çalıştırıldı (repo yüklendikten sonra)
- [ ] Gerçek bir MCP istemcisi ve araç sunucusuyla denendi
