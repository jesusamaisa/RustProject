# llm-edge-rs

Tek makinede çalışan küçük bir LLM çıkarım sunucusu. Akışlı yanıt verir, kuyruğu sınırlıdır,
bağlantı kopunca üretimi durdurur ve Prometheus metrikleri yayınlar. Model dosyası ya da API anahtarı
gerekmez: varsayılan motor, aynı girdiye aynı çıktıyı veren bir taklittir.

## Çalıştırma

```sh
cargo run --release -p llm-edge -- serve
```

```sh
curl -N localhost:8080/v1/completions -H 'content-type: application/json' \
  -d '{"prompt":"Merhaba","max_tokens":16,"stream":true}'
```

Gerçek çıkarım yolu, rastgele ağırlıklı küçük bir modelle de denenebilir (metin anlamsızdır):

```sh
cargo run --release -p llm-edge -- make-tiny tiny.gguf
cargo run --release -p llm-edge -- serve --engine gguf --model tiny.gguf
```

Yük testi ve denetimler:

```sh
cargo run --release -p edge-loadgen -- --concurrency 1,4,8 --requests 64
cargo test --workspace
docker compose up --build
```

`make` varsa aynı işler için kısayollar [Makefile](Makefile) içindedir. Bütün ayarlar
`llm-edge serve --help` ile görülür ve `EDGE_*` ortam değişkenleriyle de verilebilir.

## Sınırlar

- Yalnızca CPU; `llama` mimarili ve SentencePiece sözlüklü GGUF dosyaları.
- Tek düğüm. Kimlik doğrulama ve TLS yoktur; varsayılan olarak yalnızca `127.0.0.1` dinlenir.
- Sohbet şablonu uygulanmaz, istem modele olduğu gibi gider.

Tasarım ve ölçümler: [docs/BOLUM.md](docs/BOLUM.md)
