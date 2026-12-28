# mcp-guard-rs

Yapay zekâ ajanı ile araç sunucusu arasına giren politika vekili. Ajan araca doğrudan değil,
bu vekile bağlanır. Vekil her çağrıyı izin, şema ve kota açısından denetler, sonucu SQLite'a
yazar ve tekrarlanan istekte aracı ikinci kez çalıştırmaz.

## Çalıştırma

Rust 1.100 yeterlidir. API anahtarı ya da dış servis gerekmez; `fake-tools` adlı sahte araç
sunucusu depoyla gelir.

```sh
cargo test
cargo run --release -- eval     # 38 etiketli çağrıyı politikaya karşı koşar
cargo run --release -- bench    # karar gecikmesi ve denetim kaybı
cargo run --release -- serve    # http://127.0.0.1:8090/mcp
```

Sunucu açıkken:

```sh
curl -s http://127.0.0.1:8090/mcp \
  -H 'Authorization: Bearer okur-demo' -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call",
       "params":{"name":"read_file","arguments":{"path":"/etc/passwd"}}}'
```

Yanıtın `error.data.reason` alanı `policy_violation` olur. Yolu `/data/rapor.txt` yaparsanız
araç çalışır ve içerikteki e-posta adresi maskelenmiş döner.

## Politika

[data/policy.yaml](data/policy.yaml) örnek politikadır. İçinde yalnızca yazılan araçlara izin
vardır; yazılmayan her şey reddedilir. Belirteçler SHA-256 özeti olarak durur:

```sh
echo "yeni-belirtec" | cargo run -- hash-token
```

`okur-demo` ve `muhasebe-demo` belirteçleri herkese açıktır. Gerçek kullanımdan önce değiştirin.

## Sınırlar

- Uygulama düzeyinde bir sözleşmedir; aracı işletim sisteminden yalıtmaz. İzin verilen araç,
  vekil sürecinin sahip olduğu haklarla çalışır.
- MCP'nin yalnızca `initialize`, `ping`, `tools/list` ve `tools/call` yöntemlerini konuşur.
- Araç sunucusu tek süreçtir ve çağrılar sırayla işlenir.

Tasarım, deneyler ve tüm sınırlar: [docs/BOLUM.md](docs/BOLUM.md)
