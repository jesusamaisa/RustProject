Yanlış alarm: kayma yok, pencere 500, hedef pencere başına %1

| Kural | Alarm veren pencere | Oran |
|:--|--:|--:|
| PSI (kalibre eşik) | 18/5000 | %0.36 |
| KS / ki-kare | 15/5000 | %0.30 |
| Entropi (kalibre eşik) | 21/5000 | %0.42 |
| Üçü birlikte | 39/5000 | %0.78 |
| Sabit PSI > 0,1 | 0/5000 | %0.00 |
| Sabit PSI > 0,2 | 0/5000 | %0.00 |

Algılama gecikmesi: 100 deneme, kayma sonrası 20.000 satır izlendi

| Kayma | Tür | Algılanan | Ortanca (satır) | p95 (satır) | İlk alarm: PSI / test / entropi | Sabit PSI > 0,2 ile algılanan |
|:--|:--|--:|--:|--:|:--|--:|
| Ortalama +0,1σ | ani | 94/100 | 3482 | 17871 | 29 / 83 / 28 | 0/100 |
| Ortalama +0,25σ | ani | 100/100 | 631 | 966 | 79 / 98 / 79 | 0/100 |
| Ortalama +0,5σ | ani | 100/100 | 447 | 686 | 93 / 100 / 93 | 100/100 |
| Ortalama +1σ | ani | 100/100 | 355 | 576 | 98 / 100 / 99 | 100/100 |
| Ortalama +1σ | 10.000 satırda kademeli | 100/100 | 2003 | 2854 | 60 / 96 / 60 | 100/100 |
| Yayılım ×1,3 | ani | 100/100 | 558 | 852 | 99 / 27 / 100 | 4/100 |
| Kanal payı 10 puan | ani | 100/100 | 631 | 1114 | 97 / 98 / 0 | 0/100 |
| Kanal payı 10 puan | 10.000 satırda kademeli | 100/100 | 6464 | 8575 | 89 / 97 / 0 | 0/100 |
| Yeni kanal, pay %2 | ani | 100/100 | 318 | 540 | 91 / 100 / 15 | 100/100 |

İşlem süresi: 5 kolon, tek iş parçacığı, bellekteki satırlar

| Pencere | Pencere başına (ms) | Satır/s |
|--:|--:|--:|
| 500 | 0.428 | 1167741 |
| 2000 | 1.337 | 1495962 |
| 10000 | 10.032 | 996825 |
