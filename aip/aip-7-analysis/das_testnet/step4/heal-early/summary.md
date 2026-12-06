# PoC-4 step 4: automatic reconstruction under selective serving

64 nodes + writer + 2 reconstructors (2 CPU permits each), 3 shared CPU permits (+ as many for sample checks); network up in 19.2 s. `mark_live` 30 s after the announcement.

| trial | era | run | captured | honest | convinced at verdict | healed (all honest available) | time from `mark_live` until all honest available | reconstructors: trigger, attempts, rows held, recovered (own + covered), done after the verdict point | reconstructor CPU (checks / decode / FK20), core-s | honest requests after the verdict point |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 1 | E1 | 14 | 48 | 24 | 48 / 48 | 0 s (230 s after the verdict point) | R1: Evidence, 1, 242, 14 + 0, 146 s | 96 / 21 / 168 | 16405 |
| 2 | 1 | E2 | 14 | 48 | 24 | 48 / 48 | 0 s (139 s after the verdict point) | R1: Evidence, 1, 242, 0 + 0, 71 s; R2: Evidence, 1, 242, 14 + 0, 132 s | 114 / 27 / 0; 109 / 27 / 118 | 15464 |
