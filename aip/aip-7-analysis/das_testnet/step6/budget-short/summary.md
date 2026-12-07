# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 24.2 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|

**Trial 1 `M2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 32 captured rows; budget: 4 segments, 600 requests/min; 724 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 24 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 531, max 649; per minute: [152, 589, 603, 587, 531, 649, 531, 451, 377, 607, 475, 611, 496]
- re-sampling requests in all: 305810; due re-sampling rounds held back by the budget: 2679; rounds per node and unrecoverable segment: median 5; rounds per node of the recoverable segment: median 5
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 0, 0, –; R2: OwnSampling, 1 (1), 1, 0, 0, –; CPU 411 / 88 / 0; 419 / 94 / 0


**Trial 2 `MR2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 32 captured rows; budget: 4 segments, 600 requests/min; 725 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 24 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 485, max 680; per minute: [318, 324, 377, 401, 442, 457, 525, 581, 513, 564, 540, 680, 485]
- re-sampling requests in all: 277999; due re-sampling rounds held back by the budget: 3061; rounds per node and unrecoverable segment: median 6; rounds per node of the recoverable segment: median 7
- reconstructors (recoverable segment): R1: OwnSampling, 0 (0), 1, 0, 0, –; R2: none, 0 (0), 0, 0, 0, –; CPU 257 / 88 / 792; 207 / 0 / 559


**Trial 3 `MF2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 32 captured rows; budget: 4 segments, 600 requests/min; 724 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 19 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 460, max 611; per minute: [351, 360, 460, 452, 485, 440, 496, 435, 451, 461, 469, 560, 611]
- re-sampling requests in all: 252744; due re-sampling rounds held back by the budget: 3184; rounds per node and unrecoverable segment: median 6; rounds per node of the recoverable segment: median 7
- reconstructors (recoverable segment): R1: OwnSampling, 1 (1), 1, 0, 0, –; R2: none, 1 (0), 0, 0, 0, –; CPU 50 / 0 / 1326; 139 / 0 / 0

