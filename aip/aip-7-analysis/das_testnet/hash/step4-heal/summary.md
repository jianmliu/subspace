# PoC-4 step 4: automatic reconstruction under selective serving

64 nodes + writer + 2 reconstructors (2 CPU permits each), 3 shared CPU permits (+ as many for sample checks); network up in 11.2 s. `mark_live` 30 s after the announcement.

| trial | era | run | captured | honest | convinced at verdict | healed (all honest available) | time from `mark_live` until all honest available | reconstructors: trigger, attempts, rows held, recovered (own + covered), done after the verdict point | reconstructor CPU (checks / decode / re-encode), core-s | honest requests after the verdict point |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 1 | H1 | 18 | 48 | 48 | 48 / 48 | 0 s | R1: none, 0, 0, 0 + 0, – | 0 / 0 / 0 | 0 |
| 2 | 1 | A1 | 18 | 48 | 24 | 48 / 48 | 75 s | R1: OwnSampling, 1, 238, 18 + 0, 68 s | 6 / 13 / 1 | 11864 |
| 3 | 1 | A2 | 18 | 48 | 24 | 48 / 48 | 76 s | R1: OwnSampling, 1, 238, 9 + 0, 68 s; R2: OwnSampling, 1, 238, 9 + 0, 68 s | 8 / 16 / 0; 8 / 16 / 0 | 12697 |
| 4 | 1 | B1 | 18 | 48 | 5 | 5 / 48 | not within 331 s | R1: OwnSampling, 3, 127, 0 + 0, gave up | 4 / 0 / 0 | 31335 |
| 5 | 2 | H1 | 24 | 48 | 48 | 48 / 48 | 0 s | R1: none, 0, 0, 0 + 0, – | 0 / 0 / 0 | 0 |
| 6 | 2 | A1 | 24 | 48 | 24 | 48 / 48 | 76 s | R1: OwnSampling, 1, 232, 24 + 0, 68 s | 6 / 13 / 2 | 13507 |
| 7 | 2 | A2 | 24 | 48 | 24 | 48 / 48 | 76 s | R1: OwnSampling, 1, 232, 13 + 0, 69 s; R2: OwnSampling, 1, 232, 11 + 0, 69 s | 8 / 16 / 1; 8 / 17 / 0 | 15630 |
| 8 | 2 | B1 | 24 | 48 | 5 | 12 / 48 | not within 331 s | R1: OwnSampling, 3, 127, 0 + 0, gave up | 4 / 0 / 0 | 31051 |
