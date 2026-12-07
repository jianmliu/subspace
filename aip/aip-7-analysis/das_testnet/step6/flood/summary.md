# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 33.7 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | RFO2 | 30 | 48 | 24 | not within 600 s (32 / 48) | 1 / 48: 9.9 / 9.9 s | 1.00 / 27.42 (12033 ms) | R1: OwnSampling, 0 (0), 1, 226, 30, 579 s; R2: OwnSampling, 0 (0), 1, 226, 30, 578 s | 237 / 50 / 792; 238 / 51 / 782 | 177693 |
| 2 | RF2 | 30 | 48 | 24 | 561 s | 48 / 48: 11.5 / 15.4 s | 0.00 / 27.42 (10722 ms) | R1: OwnSampling, 1 (0), 1, 226, 15, 490 s; R2: OwnSampling, 1 (0), 1, 226, 15, 487 s | 346 / 65 / 450; 344 / 61 / 458 | 46982 |
