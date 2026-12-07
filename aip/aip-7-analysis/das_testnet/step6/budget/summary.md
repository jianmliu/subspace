# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 300.7 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|

**Trial 1 `M2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 25 captured rows; budget: 4 segments, 600 requests/min; 1505 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 47 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 429, max 605; per minute: [193, 551, 605, 493, 426, 483, 585, 572, 393, 428, 415, 436, 419, 422, 431, 431, 410, 437, 428, 420, 425, 418, 429, 440, 415, 434]
- re-sampling requests in all: 539199; due re-sampling rounds held back by the budget: 4478; rounds per node and unrecoverable segment: median 9; rounds per node of the recoverable segment: median 8
- reconstructors (recoverable segment): R1: OwnSampling, 0 (0), 1, 230, 26, 983 s; R2: OwnSampling, 0 (0), 1, 230, 26, 990 s; CPU 589 / 75 / 907; 559 / 76 / 877


**Trial 2 `MR2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 25 captured rows; budget: 4 segments, 600 requests/min; 1505 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 0 / 48; available at the end 34 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 445, max 554; per minute: [195, 497, 490, 554, 473, 530, 553, 521, 496, 516, 396, 400, 390, 488, 407, 450, 421, 426, 420, 414, 434, 397, 398, 468, 445, 435]
- re-sampling requests in all: 544007; due re-sampling rounds held back by the budget: 4782; rounds per node and unrecoverable segment: median 9; rounds per node of the recoverable segment: median 11
- reconstructors (recoverable segment): R1: OwnSampling, 0 (0), 1, 198, 58, 1367 s; R2: OwnSampling, 1 (0), 1, 226, 30, 1370 s; CPU 336 / 74 / 1682; 525 / 81 / 934


**Trial 3 `MF2`** (12 unrecoverable segments, withheld rows [129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129, 129], + 1 recoverable with 25 captured rows; budget: 4 segments, 600 requests/min; 1505 s observed after the last `mark_live`):

- recoverable segment: convinced at the verdict 3 / 48; available at the end 33 / 48; all honest available not within the window after its `mark_live`
- honest sample requests per node and minute (all segments, from the first announcement): median 428, max 816; per minute: [358, 728, 816, 796, 542, 443, 424, 396, 448, 410, 430, 410, 429, 466, 394, 424, 433, 428, 411, 438, 417, 427, 422, 426, 410, 441]
- re-sampling requests in all: 530911; due re-sampling rounds held back by the budget: 4586; rounds per node and unrecoverable segment: median 8; rounds per node of the recoverable segment: median 7
- reconstructors (recoverable segment): R1: OwnSampling, 0 (0), 1, 228, 28, 560 s; R2: OwnSampling, 1 (0), 1, 231, 25, 786 s; CPU 716 / 35 / 546; 668 / 72 / 540

