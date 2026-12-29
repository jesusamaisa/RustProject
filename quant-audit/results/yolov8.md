### Yerel YOLOv8n denetim noktası (F16)

| Yöntem | Ortanca SQNR (dB) | En kötü katman | Toplam (KiB) | Küçülme |
|:--|--:|:--|--:|--:|
| int8-tensor | 34.4 | model.22.cv2.1.0.conv.weight (27.5 dB) | 2662.6 | 1.98x |
| int8-channel | 39.8 | model.22.cv2.1.1.conv.weight (32.7 dB) | 2685.9 | 1.97x |
| int8-channel-asym | 41.0 | model.22.cv2.2.0.conv.weight (34.0 dB) | 2691.9 | 1.96x |
| int4-channel | 14.8 | model.22.cv2.2.0.conv.weight (8.0 dB) | 1378.1 | 3.83x |
| int4-g32 | 19.0 | model.22.cv2.1.1.conv.weight (16.6 dB) | 1683.5 | 3.14x |
| int4-g32-asym | 21.2 | model.2.m.0.cv1.conv.weight (18.8 dB) | 1765.8 | 2.99x |
| int4-g32-mse | 19.4 | model.22.cv2.1.1.conv.weight (16.9 dB) | 1683.5 | 3.14x |

### Yerel YOLOv8s denetim noktası (F16)

| Yöntem | Ortanca SQNR (dB) | En kötü katman | Toplam (KiB) | Küçülme |
|:--|--:|:--|--:|--:|
| int8-tensor | 31.9 | model.22.cv2.1.0.conv.weight (24.7 dB) | 9676.5 | 1.99x |
| int8-channel | 39.0 | model.22.cv2.1.0.conv.weight (31.7 dB) | 9721.2 | 1.98x |
| int8-channel-asym | 40.0 | model.22.cv2.1.0.conv.weight (33.2 dB) | 9732.4 | 1.98x |
| int4-channel | 13.8 | model.22.cv2.2.0.conv.weight (7.5 dB) | 4928.0 | 3.91x |
| int4-g32 | 19.2 | model.22.cv2.0.1.conv.weight (16.5 dB) | 6085.2 | 3.17x |
| int4-g32-asym | 21.4 | model.22.cv2.0.2.weight (19.6 dB) | 6385.7 | 3.02x |
| int4-g32-mse | 19.7 | model.22.cv2.1.1.conv.weight (16.8 dB) | 6085.2 | 3.17x |

