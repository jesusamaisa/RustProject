# schema-gate

Dil modelinin serbest metin yanıtından, verdiğiniz JSON şemasına uyan bir değer elde eden Rust
kitaplığı. JSON'u metinden ayıklar, şemaya göre denetler, uymuyorsa hataları modele söyleyip sınırlı
sayıda yeniden sorar. Her denemenin kaydını tutar.

```rust
use schema_gate::{Gate, provider::Scripted};
use serde_json::json;

let schema = json!({"type": "object", "required": ["yas"],
                    "properties": {"yas": {"type": "integer"}}});
let gate = Gate::new(schema)?;
let mut model = Scripted::new(["{\"yas\": \"kırk\"}", "{\"yas\": 40}"]); // sahte model
let ok = gate.run(&mut model, "Ali kırk yaşında.")?;
assert_eq!(ok.value["yas"], 40);
println!("{} ek token", ok.record.extra_tokens());
```

Kendi modelinizi bağlamak için `Provider` özelliğini uygulayın ya da OpenAI uyumlu uçlar için
hazır `provider::OpenAi` türünü kullanın. `schemars` özelliği açıkken şema Rust türünden üretilir:
`Gate::for_type::<T>()`.

## Komut satırı

```sh
cargo test --all-features
cargo run --release -- bench                       # sahte model, anahtar gerekmez
echo '```json {"kategori":"x"} ```' | cargo run -- check
cargo run --release -- run --model phi3.5 --example data/example.json   # yerel Ollama
```

`run`, varsayılan olarak `http://127.0.0.1:11434` adresindeki Ollama'ya bağlanır. Başka bir servis
için `--url` verin; anahtar gerekiyorsa `OPENAI_API_KEY` ortam değişkeninden okunur.

## Sınırlar

- Şemaya uyan yanıt doğru yanıt demek değildir. Ölçümümüzde 15 geçerli çıktının yalnızca 5'inde
  bütün alanlar doğruydu.
- Çıktı üretildikten sonra denetlenir. Üretim sırasında token seçimini kısıtlayan yöntemlerin
  (grammar-constrained decoding) yerini tutmaz.

Tasarım ve ölçümler: [docs/BOLUM.md](docs/BOLUM.md)
