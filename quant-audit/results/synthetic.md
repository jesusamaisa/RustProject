| Katman | Yöntem | SQNR (dB) | Kosinüs | En büyük hata | Kırpılan | Sıfır ölçekli grup | Boyut |
|:--|:--|--:|--:|--:|--:|--:|--:|
| conv.weight [32, 16, 3, 3] | int8-tensor | 41.5 | 0.999964 | 1.45e-3 | 0 | 0/1 | %25.0 |
| conv.weight [32, 16, 3, 3] | int8-channel | 43.8 | 0.999979 | 1.44e-3 | 0 | 0/32 | %25.7 |
| conv.weight [32, 16, 3, 3] | int8-channel-asym | 44.6 | 0.999983 | 1.27e-3 | 0 | 0/32 | %25.9 |
| conv.weight [32, 16, 3, 3] | int4-channel | 18.7 | 0.993377 | 2.57e-2 | 0 | 0/32 | %13.2 |
| conv.weight [32, 16, 3, 3] | int4-g32 | 20.5 | 0.995543 | 2.52e-2 | 0 | 0/160 | %16.0 |
| conv.weight [32, 16, 3, 3] | int4-g32-asym | 22.1 | 0.996962 | 1.87e-2 | 0 | 0/160 | %16.8 |
| conv.weight [32, 16, 3, 3] | int4-g32-mse | 21.0 | 0.996013 | 3.64e-2 | 52 | 0/160 | %16.0 |
| normal.weight [128, 128] | int8-tensor | 40.4 | 0.999954 | 3.31e-4 | 0 | 0/1 | %25.0 |
| normal.weight [128, 128] | int8-channel | 43.9 | 0.999980 | 3.26e-4 | 0 | 0/128 | %25.8 |
| normal.weight [128, 128] | int8-channel-asym | 44.8 | 0.999983 | 2.57e-4 | 0 | 0/128 | %26.0 |
| normal.weight [128, 128] | int4-channel | 18.8 | 0.993396 | 5.96e-3 | 0 | 0/128 | %13.3 |
| normal.weight [128, 128] | int4-g32 | 20.4 | 0.995458 | 5.96e-3 | 0 | 0/512 | %15.6 |
| normal.weight [128, 128] | int4-g32-asym | 22.0 | 0.996868 | 4.01e-3 | 0 | 0/512 | %16.4 |
| normal.weight [128, 128] | int4-g32-mse | 21.0 | 0.995989 | 9.49e-3 | 200 | 0/512 | %15.6 |
| one_sided.weight [128, 128] | int8-tensor | 47.8 | 0.999992 | 3.60e-3 | 0 | 0/1 | %25.0 |
| one_sided.weight [128, 128] | int8-channel | 49.4 | 0.999994 | 3.58e-3 | 0 | 0/128 | %25.8 |
| one_sided.weight [128, 128] | int8-channel-asym | 55.5 | 0.999999 | 1.75e-3 | 0 | 0/128 | %26.0 |
| one_sided.weight [128, 128] | int4-channel | 24.2 | 0.998123 | 6.48e-2 | 0 | 0/128 | %13.3 |
| one_sided.weight [128, 128] | int4-g32 | 24.9 | 0.998406 | 6.29e-2 | 0 | 0/512 | %15.6 |
| one_sided.weight [128, 128] | int4-g32-asym | 31.6 | 0.999656 | 2.85e-2 | 0 | 0/512 | %16.4 |
| one_sided.weight [128, 128] | int4-g32-mse | 25.8 | 0.998694 | 1.08e-1 | 193 | 0/512 | %15.6 |
| outlier.weight [128, 128] | int8-tensor | 21.8 | 0.996705 | 3.04e-3 | 0 | 0/1 | %25.0 |
| outlier.weight [128, 128] | int8-channel | 39.1 | 0.999939 | 3.02e-3 | 0 | 0/128 | %25.8 |
| outlier.weight [128, 128] | int8-channel-asym | 42.8 | 0.999974 | 1.58e-3 | 0 | 0/128 | %26.0 |
| outlier.weight [128, 128] | int4-channel | 16.0 | 0.987541 | 5.22e-2 | 0 | 0/128 | %13.3 |
| outlier.weight [128, 128] | int4-g32 | 19.3 | 0.994104 | 4.84e-2 | 0 | 0/512 | %15.6 |
| outlier.weight [128, 128] | int4-g32-asym | 21.4 | 0.996428 | 2.72e-2 | 0 | 0/512 | %16.4 |
| outlier.weight [128, 128] | int4-g32-mse | 19.6 | 0.994566 | 4.84e-2 | 187 | 0/512 | %15.6 |
| pruned.weight [128, 128] | int8-tensor | 40.7 | 0.999958 | 3.19e-4 | 0 | 0/1 | %25.0 |
| pruned.weight [128, 128] | int8-channel | 43.5 | 0.999978 | 3.16e-4 | 0 | 64/128 | %25.8 |
| pruned.weight [128, 128] | int8-channel-asym | 44.3 | 0.999982 | 2.74e-4 | 0 | 64/128 | %26.0 |
| pruned.weight [128, 128] | int4-channel | 18.4 | 0.992795 | 5.78e-3 | 0 | 64/128 | %13.3 |
| pruned.weight [128, 128] | int4-g32 | 20.2 | 0.995242 | 5.78e-3 | 0 | 256/512 | %15.6 |
| pruned.weight [128, 128] | int4-g32-asym | 21.7 | 0.996672 | 4.53e-3 | 0 | 256/512 | %16.4 |
| pruned.weight [128, 128] | int4-g32-mse | 20.7 | 0.995736 | 8.59e-3 | 85 | 256/512 | %15.6 |
| uneven_rows.weight [128, 128] | int8-tensor | 32.4 | 0.999711 | 1.31e-2 | 0 | 0/1 | %25.0 |
| uneven_rows.weight [128, 128] | int8-channel | 43.9 | 0.999980 | 1.31e-2 | 0 | 0/128 | %25.8 |
| uneven_rows.weight [128, 128] | int8-channel-asym | 44.8 | 0.999984 | 1.10e-2 | 0 | 0/128 | %26.0 |
| uneven_rows.weight [128, 128] | int4-channel | 18.8 | 0.993541 | 2.38e-1 | 0 | 0/128 | %13.3 |
| uneven_rows.weight [128, 128] | int4-g32 | 20.3 | 0.995306 | 2.28e-1 | 0 | 0/512 | %15.6 |
| uneven_rows.weight [128, 128] | int4-g32-asym | 22.0 | 0.996823 | 1.82e-1 | 0 | 0/512 | %16.4 |
| uneven_rows.weight [128, 128] | int4-g32-mse | 20.8 | 0.995857 | 5.34e-1 | 204 | 0/512 | %15.6 |

| Yöntem | Ortanca SQNR (dB) | En kötü katman | Toplam (KiB) | Küçülme |
|:--|--:|:--|--:|--:|
| int8-tensor | 40.7 | outlier.weight (21.8 dB) | 85.0 | 3.98x |
| int8-channel | 43.9 | outlier.weight (39.1 dB) | 87.6 | 3.86x |
| int8-channel-asym | 44.8 | outlier.weight (42.8 dB) | 88.3 | 3.83x |
| int4-channel | 18.8 | outlier.weight (16.0 dB) | 45.4 | 7.46x |
| int4-g32 | 20.4 | outlier.weight (19.3 dB) | 53.4 | 6.34x |
| int4-g32-asym | 22.0 | outlier.weight (21.4 dB) | 56.0 | 6.04x |
| int4-g32-mse | 21.0 | outlier.weight (19.6 dB) | 53.4 | 6.34x |

Nicemlenmeyen katmanlar (1):
- `norm.bias`: tek boyutlu (bias/norm)
