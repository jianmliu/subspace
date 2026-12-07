# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)

64 nodes + writer + 2 reconstructors (2 CPU permits each) + 2 Sybil clients, 3 shared CPU permits (+ as many for sample checks); network up in 23.9 s. Reconstructors found through the registry (discovery).

| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | A1 | 23 | 48 | 25 | 316 s | 48 / 48: 3.3 / 12.1 s | 1.00 / 12.23 (2867 ms) | R1: OwnSampling, 0 (0), 1, 233, 23, 233 s | 88 / 21 / 282 | 20714 |
| 2 | A2 | 23 | 48 | 24 | 305 s | 25 / 48: 11.0 / 12.5 s | 0.00 / 21.77 (1556 ms) | R1: OwnSampling, 0 (0), 1, 233, 11, 197 s; R2: OwnSampling, 0 (0), 1, 233, 12, 221 s | 116 / 36 / 169; 117 / 45 / 160 | 20463 |
| 3 | AF1 | 23 | 48 | 24 | 311 s | 48 / 48: 13.6 / 15.6 s | 0.00 / 14.92 (4182 ms) | R1: Evidence, 1 (0), 1, 233, 23, 231 s | 124 / 23 / 226 | 21548 |
| 4 | SY1 | 23 | 48 | 48 | 48 / 48 (Sybil requests sent: 96) | 48 / 48: 10.9 / 13.4 s | 0.00 / 10.15 (2345 ms) | R1: none, 8 (8), 0, 0, 0, – | 23 / 0 / 0 | 0 |
| 5 | SN1 | 23 | 48 | 48 | 48 / 48 (Sybil requests sent: 88) | 48 / 48: 1.4 / 11.2 s | 0.00 / 8.35 (1277 ms) | R1: Evidence, 0 (0), 1, 256, 0, 47 s | 93 / 0 / 0 | 0 |
