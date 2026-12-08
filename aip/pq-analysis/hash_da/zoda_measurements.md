# ZODA on one data segment (2^22 BLS12-381 scalars = 128 records of 2^15)

4 threads. Sizes: KiB = 1024 bytes.

| shape n × n' | encode X | commit X rows | Y | commit Y cols | Z | commit Z entries | encoder total | reconstruct from half the rows of X | per-node download, |S| = 75 (p ≤ 2^-31) | sampler CPU, |S| = 75 | download, |S| = 193 (p ≤ 2^-80) | honest accepted | tampered row caught |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 16384 × 256 | 734 ms | 197 ms | 442 ms | 197 ms | 1167 ms | 1412 ms | 4.1 s | 15243 ms (matches) | 1148 KiB | 17 ms | 2147 KiB | true | true |
| 8192 × 512 | 574 ms | 196 ms | 419 ms | 190 ms | 1047 ms | 1402 ms | 3.8 s | 13605 ms (matches) | 1489 KiB | 19 ms | 3429 KiB | true | true |
| 4096 × 1024 | 536 ms | 197 ms | 458 ms | 195 ms | 986 ms | 1495 ms | 3.9 s | 12676 ms (matches) | 2559 KiB | 31 ms | 6383 KiB | true | true |
| 2048 × 2048 | 492 ms | 209 ms | 482 ms | 195 ms | 904 ms | 1631 ms | 3.9 s | 11855 ms (matches) | 4893 KiB | 52 ms | 12489 KiB | true | true |

KZG today (AIP-7, PoC-4, same machine class): writer FK20 0.57 core-hours per segment (2,052 core-s); per-node download 75 × 568 B = 41.6 KiB; sampler CPU about 0.21 s per segment; a reconstructor recomputes proof sets by FK20 (about 0.31 core-hours for half a segment).
