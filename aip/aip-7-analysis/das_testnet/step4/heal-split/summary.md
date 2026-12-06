# PoC-4 step 4: automatic reconstruction under selective serving

64 nodes + writer + 2 reconstructors (2 CPU permits each), 3 shared CPU permits (+ as many for sample checks); network up in 15.5 s. `mark_live` 30 s after the announcement.

| trial | era | run | captured | honest | convinced at verdict | healed (all honest available) | time from `mark_live` until all honest available | reconstructors: trigger, attempts, rows held, recovered (own + covered), done after the verdict point | reconstructor CPU (checks / decode / FK20), core-s | honest requests after the verdict point |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 1 | A1 | 30 | 48 | 24 | 48 / 48 | 324 s | R1: OwnSampling, 1, 226, 30 + 0, 240 s | 82 / 20 / 289 | 25403 |
| 2 | 1 | A2 | 30 | 48 | 24 | 48 / 48 | 239 s | R1: OwnSampling, 1, 226, 12 + 0, 148 s; R2: OwnSampling, 1, 226, 18 + 0, 172 s | 95 / 22 / 101; 93 / 22 / 150 | 24463 |
| 3 | 1 | E2 | 30 | 48 | 24 | 48 / 48 | 0 s (234 s after the verdict point) | R1: Evidence, 1, 226, 9 + 0, 113 s; R2: Evidence, 1, 226, 21 + 0, 162 s | 100 / 23 / 75; 96 / 24 / 171 | 23523 |
| 4 | 2 | A1 | 33 | 48 | 24 | 48 / 48 | 315 s | R1: OwnSampling, 1, 223, 33 + 0, 233 s | 80 / 20 / 266 | 24291 |
| 5 | 2 | A2 | 33 | 48 | 24 | 48 / 48 | 240 s | R1: OwnSampling, 1, 223, 16 + 0, 174 s; R2: OwnSampling, 1, 223, 17 + 0, 183 s | 99 / 22 / 148; 99 / 21 / 158 | 23976 |
| 6 | 2 | E2 | 33 | 48 | 24 | 48 / 48 | 0 s (234 s after the verdict point) | R1: Evidence, 1, 223, 17 + 0, 154 s; R2: Evidence, 1, 223, 16 + 0, 146 s | 104 / 24 / 151; 103 / 24 / 143 | 24415 |
