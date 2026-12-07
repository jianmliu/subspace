# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 14.3 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|

**Trial 1 `M2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 30 captured rows; budget: 4 segments, 600 requests/min; 484 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 40 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 536, max 1598; per minute: [635, 1598, 536, 609, 482, 502, 535, 528, 545]
- re-sampling requests in all: 234757; due re-sampling rounds held back by the budget: 1865; rounds per node and unrecoverable segment: median 4; rounds per node of the recoverable segment: median 5
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 226, 12, 409 s; R2: OwnSampling, 1 (0), 1, 226, 18, 478 s; CPU 220 / 28 / 178; 230 / 31 / 169


**Trial 2 `MN2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 30 captured rows; budget: none; 484 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 1 / 48; available at the end 48 / 48; all honest available 492 s after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 1102, max 1571; per minute: [734, 1566, 1470, 1571, 1025, 1102, 1272, 1038, 1069]
- re-sampling requests in all: 472097; due re-sampling rounds held back by the budget: 0; rounds per node and unrecoverable segment: median 7; rounds per node of the recoverable segment: median 7
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 226, 21, 408 s; R2: OwnSampling, 0 (0), 1, 226, 9, 317 s; CPU 197 / 43 / 243; 248 / 27 / 128

