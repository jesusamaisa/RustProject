| Yol (1000 çağrı) | p50 (ms) | p95 (ms) | p99 (ms) |
|:--|--:|--:|--:|
| Doğrudan araç (vekilsiz) | 0.04 | 0.09 | 0.13 |
| İzinli | 1.65 | 3.82 | 6.15 |
| İzinli + idempotency | 4.24 | 9.04 | 11.41 |
| Ret (politika ihlali) | 1.36 | 2.53 | 3.36 |

denetim: 3000 çağrı, 3000 satır, kayıp 0 ([("denied", 1000), ("ok", 2000)])
