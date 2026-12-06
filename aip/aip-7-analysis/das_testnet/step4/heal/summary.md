# PoC-4 step 4: automatic reconstruction under selective serving

64 nodes + writer + 2 reconstructors (2 CPU permits each), 3 shared CPU permits (+ as many for sample checks); network up in 17.1 s. `mark_live` 30 s after the announcement.

| trial | era | run | captured | honest | convinced at verdict | healed (all honest available) | time from `mark_live` until all honest available | reconstructors: trigger, attempts, rows held, recovered (own + covered), done after `mark_live` | reconstructor CPU (checks / decode / FK20), core-s | honest requests after `mark_live` |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 1 | H1 | 40 | 48 | 48 | 48 / 48 | 0 s | R1: none, 0, 0, 0 + 0, – | 0 / 0 / 0 | 0 |
| 2 | 1 | A0 | 40 | 48 | 24 | 24 / 48 | not within 300 s | – | – | 20566 |
| 3 | 1 | A1 | 40 | 48 | 24 | 48 / 48 | 334 s | R1: OwnSampling, 1, 216, 40 + 0, 292 s | 82 / 22 / 386 | 26795 |
| 4 | 1 | A2 | 40 | 48 | 24 | 48 / 48 | 239 s | R1: OwnSampling, 1, 216, 18 + 0, 183 s; R2: OwnSampling, 1, 216, 22 + 0, 199 s | 105 / 23 / 157; 103 / 23 / 189 | 24758 |
| 5 | 1 | AF1 | 40 | 48 | 24 | 48 / 48 | 335 s | R1: Evidence, 1, 216, 40 + 0, 271 s | 90 / 22 / 340 | 26747 |
| 6 | 1 | AP1 | 40 | 48 | 24 | 48 / 48 | 334 s | R1: OwnSampling, 1, 216, 40 + 0, 268 s | 83 / 22 / 337 | 26702 |
| 7 | 1 | B1 | 40 | 48 | 10 | 10 / 48 | not within 354 s | R1: OwnSampling, 3, 127, 0 + 0, gave up | 48 / 0 / 0 | 30411 |
| 8 | 1 | B2 | 40 | 48 | 10 | 10 / 48 | not within 355 s | R1: OwnSampling, 3, 127, 0 + 0, gave up; R2: OwnSampling, 3, 127, 0 + 0, gave up | 51 / 0 / 0; 50 / 0 / 0 | 35545 |
| 9 | 2 | H1 | 8 | 48 | 48 | 48 / 48 | 0 s | R1: none, 0, 0, 0 + 0, – | 0 / 0 / 0 | 0 |
| 10 | 2 | A0 | 8 | 48 | 27 | 33 / 48 | not within 300 s | – | – | 11158 |
| 11 | 2 | A1 | 8 | 48 | 28 | 48 / 48 | 141 s | R1: OwnSampling, 1, 248, 8 + 0, 122 s | 94 / 21 / 67 | 8393 |
| 12 | 2 | A2 | 8 | 48 | 25 | 48 / 48 | 143 s | R1: OwnSampling, 1, 248, 2 + 0, 100 s; R2: OwnSampling, 1, 248, 6 + 0, 116 s | 103 / 21 / 17; 101 / 21 / 50 | 10457 |
| 13 | 2 | AF1 | 8 | 48 | 24 | 48 / 48 | 137 s | R1: Evidence, 1, 248, 8 + 0, 123 s | 95 / 21 / 68 | 9121 |
| 14 | 2 | AP1 | 8 | 48 | 25 | 48 / 48 | 142 s | R1: OwnSampling, 1, 248, 8 + 0, 124 s | 97 / 21 / 68 | 9007 |
| 15 | 2 | B1 | 8 | 48 | 0 | 0 / 48 | not within 350 s | R1: Evidence, 3, 127, 0 + 0, gave up | 48 / 0 / 0 | 49986 |
| 16 | 2 | B2 | 8 | 48 | 0 | 0 / 48 | not within 351 s | R1: OwnSampling, 3, 127, 0 + 0, gave up; R2: OwnSampling, 3, 127, 0 + 0, gave up | 49 / 0 / 0; 49 / 0 / 0 | 56995 |
