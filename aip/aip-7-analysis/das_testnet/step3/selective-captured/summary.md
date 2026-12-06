# PoC-4 step 3, scenario selective: 64 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 69.1 s


era 1 β 0.125: rows by (adversarial custodians, custodians) {(0, 4): 193, (3, 4): 44, (4, 4): 19}; 68 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 1 | 0.125 | A | 0 | 19 | 28 / 0 / 28 of 56 | 50% | true | 28 / 0 |
| 1 | 0.125 | A | 1 | 19 | 28 / 0 / 28 of 56 | 50% | true | 28 / 0 |
| 1 | 0.125 | AR | 0 | 19 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 1 | 0.125 | AR | 1 | 19 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |

era 1 β 0.25: rows by (adversarial custodians, custodians) {(0, 4): 150, (1, 4): 38, (2, 4): 13, (3, 4): 10, (4, 4): 45}; 68 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 1 | 0.25 | A | 0 | 45 | 24 / 0 / 24 of 48 | 50% | true | 24 / 0 |
| 1 | 0.25 | A | 1 | 45 | 24 / 0 / 24 of 48 | 50% | true | 24 / 0 |
| 1 | 0.25 | AR | 0 | 45 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 1 | 0.25 | AR | 1 | 45 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |

era 2 β 0.125: rows by (adversarial custodians, custodians) {(0, 4): 179, (2, 4): 37, (3, 4): 29, (4, 4): 11}; 66 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 2 | 0.125 | A | 10 | 11 | 28 / 3 / 31 of 56 | 55% | true | 28 / 3 |
| 2 | 0.125 | A | 11 | 11 | 28 / 2 / 30 of 56 | 54% | true | 28 / 2 |
| 2 | 0.125 | AR | 10 | 11 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 2 | 0.125 | AR | 11 | 11 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |

era 2 β 0.25: rows by (adversarial custodians, custodians) {(0, 4): 99, (1, 4): 83, (2, 4): 44, (3, 4): 21, (4, 4): 9}; 66 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 2 | 0.25 | A | 10 | 9 | 24 / 0 / 24 of 48 | 50% | true | 24 / 0 |
| 2 | 0.25 | A | 11 | 9 | 24 / 1 / 25 of 48 | 52% | true | 24 / 1 |
| 2 | 0.25 | AR | 10 | 9 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 2 | 0.25 | AR | 11 | 9 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
