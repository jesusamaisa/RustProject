# quant-audit

Bir modelin ağırlıklarını INT8 ve INT4'e nicemlemenin ne kadar hata getireceğini, modeli
çalıştırmadan katman katman ölçer. Girdi bir `safetensors` dosyasıdır.

## Çalıştırma

```sh
cargo run --release -- audit data/synthetic.safetensors --summary
```

```text
| Yöntem | Ortanca SQNR (dB) | En kötü katman | Toplam (KiB) | Küçülme |
| int8-tensor | 40.7 | outlier.weight (21.8 dB) | 85.0 | 3.98x |
| int8-channel | 43.9 | outlier.weight (39.1 dB) | 87.6 | 3.86x |
…
```

`--summary` olmadan her katmanın satırı da yazılır. Yöntem adları
`int{4,8}-{tensor,channel,gN}[-asym][-mse]` biçimindedir; örneğin `--schemes int8-channel,int4-g64`.

```sh
# Taban çizgisi kaydet, sonra karşılaştır (kötüleşmede çıkış kodu 1)
cargo run --release -- audit model.safetensors --save taban.json
cargo run --release -- audit yeni.safetensors --baseline taban.json --max-drop-db 0.5

# İki dosyayı tensör adına göre karşılaştır
cargo run --release -- compare a.safetensors b.safetensors

# PyTorch .pt dosyasını torch kurmadan çevir
python python/pt2safetensors.py model.pt model.safetensors
```

## Sınırlar

- Donanım çekirdeği içermez; nicemlenmiş modeli çalıştırmaz ya da kaydetmez.
- Yalnızca ağırlıklara bakar. SQNR, modelin başarı kaybını doğrudan söylemez.

Tasarım ve ölçümler: [docs/BOLUM.md](docs/BOLUM.md)
