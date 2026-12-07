# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 15.6 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | A2 | 10 | 48 | 25 | 231 s | 48 / 48: 12.2 / 12.9 s | 1.00 / 22.67 (2294 ms) | R1: OwnSampling, 0 (0), 1, 246, 7, 149 s; R2: OwnSampling, 0 (0), 1, 246, 3, 131 s | 99 / 22 / 108; 101 / 22 / 72 | 12733 |

**Trial 2 `M2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 10 captured rows; budget: 4 segments, 600 requests/min; 484 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 27 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 491, max 1361; per minute: [463, 1361, 670, 411, 521, 491, 502, 458, 487]
- re-sampling requests in all: 225458; due re-sampling rounds held back by the budget: 1702; rounds per node and unrecoverable segment: median 3
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 246, 3, 215 s; R2: none, 1 (1), 0, 0, 0, –; CPU 267 / 43 / 84; 208 / 0 / 0


**Trial 3 `MN2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 10 captured rows; budget: none; 484 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 2 / 48; available at the end 48 / 48; all honest available 382 s after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 1172, max 1919; per minute: [736, 1768, 1919, 1172, 703, 1335, 1030, 750, 1248]
- re-sampling requests in all: 682230; due re-sampling rounds held back by the budget: 1702; rounds per node and unrecoverable segment: median 7
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 246, 5, 307 s; R2: Evidence, 1 (0), 1, 246, 5, 302 s; CPU 276 / 40 / 60; 280 / 33 / 70

