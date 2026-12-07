# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 0 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 31.6 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | AIO2 | 26 | 48 | 24 | 481 s | 48 / 48: 7.1 / 13.4 s | 1.00 / 23.50 (6181 ms) | R1: OwnSampling, 0 (0), 1, 230, 13, 181 s; R2: none, 0 (0), 0, 0, 0, – | 96 / 41 / 284; 0 / 0 / 0 | 31312 |
| 2 | AI2 | 26 | 48 | 24 | 208 s | 48 / 48: 5.1 / 15.2 s | 0.00 / 12.42 (3868 ms) | R1: OwnSampling, 0 (0), 1, 230, 26, 205 s; R2: none, 0 (0), 0, 0, 0, – | 93 / 23 / 227; 0 / 0 / 0 | 22459 |
