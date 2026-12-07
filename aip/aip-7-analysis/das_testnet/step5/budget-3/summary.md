# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 20.2 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|

**Trial 1 `M2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 26 captured rows; budget: 4 segments, 600 requests/min; 724 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 2 / 48; available at the end 48 / 48; all honest available 593 s after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 578, max 1564; per minute: [568, 1564, 620, 731, 486, 571, 631, 574, 606, 576, 575, 598, 578]
- re-sampling requests in all: 370117; due re-sampling rounds held back by the budget: 2530; rounds per node and unrecoverable segment: median 5; rounds per node of the recoverable segment: median 5
- reconstructors (recoverable segment): R1: OwnSampling, 1 (0), 1, 230, 11, 375 s; R2: OwnSampling, 1 (0), 1, 230, 15, 391 s; CPU 302 / 30 / 170; 298 / 30 / 201

