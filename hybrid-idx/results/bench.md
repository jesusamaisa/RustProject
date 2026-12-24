### Sıralama kalitesi (62 belge, 48 etiketli sorgu)

| Yöntem | Recall@1 | Recall@5 | MRR@10 | nDCG@10 |
|:--|--:|--:|--:|--:|
| BM25 | 0.333 | 0.385 | 0.372 | 0.370 |
| Yoğun | 0.656 | 0.885 | 0.764 | 0.792 |
| Hibrit (RRF) | 0.698 | 0.865 | 0.785 | 0.806 |

### Gecikme (20000 sentetik belge, 1000 sorgu, 3 sözcük, k=10)

Kurulum 5.2 sn, açılış (CRC dahil) 38 ms, ham metin 4.8 MiB, dizin 32.2 MiB

| Yöntem | p50 (ms) | p95 (ms) | p99 (ms) |
|:--|--:|--:|--:|
| BM25 | 0.793 | 2.026 | 2.694 |
| Yoğun | 0.419 | 0.698 | 1.191 |
| Hibrit (RRF) | 1.248 | 2.566 | 3.588 |

### HNSW doğruluk/hız (20000 kümelenmiş vektör, 128 boyut, 500 sorgu)

Kurulum 2.9 sn (tek iş parçacığı); kaba kuvvet 1.367 ms/sorgu

| ef | Recall@10 | ms/sorgu | Kaba kuvvete göre |
|--:|--:|--:|--:|
| 10 | 0.935 | 0.019 | 71x |
| 32 | 0.999 | 0.029 | 47x |
| 64 | 1.000 | 0.047 | 29x |
| 128 | 1.000 | 0.060 | 23x |
| 256 | 1.000 | 0.187 | 7x |
