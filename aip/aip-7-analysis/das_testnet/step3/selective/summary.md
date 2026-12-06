# PoC-4 step 3, scenario selective: 64 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 86.2 s


era 1 β 0.125: rows by (adversarial custodians, custodians) {(0, 4): 176, (1, 4): 50, (2, 4): 30}; 66 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 1 | 0.125 | A | 0 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 1 | 0.125 | A | 1 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 1 | 0.125 | AR | 0 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 1 | 0.125 | AR | 1 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 1 | 0.125 | B | 0 | 0 | 0 / 0 / 0 of 56 | 0% | false | 0 / 0 |
| 1 | 0.125 | B | 1 | 0 | 0 / 0 / 0 of 56 | 0% | false | 0 / 0 |

era 1 β 0.25: rows by (adversarial custodians, custodians) {(0, 4): 93, (1, 4): 65, (2, 4): 59, (3, 4): 27, (4, 4): 12}; 66 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 1 | 0.25 | A | 0 | 12 | 24 / 0 / 24 of 48 | 50% | true | 24 / 0 |
| 1 | 0.25 | A | 1 | 12 | 24 / 0 / 24 of 48 | 50% | true | 24 / 0 |
| 1 | 0.25 | AR | 0 | 12 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 1 | 0.25 | AR | 1 | 12 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 1 | 0.25 | B | 0 | 12 | 8 / 0 / 8 of 48 | 17% | true | 24 / 0 |
| 1 | 0.25 | B | 1 | 12 | 8 / 0 / 8 of 48 | 17% | true | 24 / 0 |

era 1 β 0.5: rows by (adversarial custodians, custodians) {(0, 4): 16, (1, 4): 34, (2, 4): 141, (3, 4): 62, (4, 4): 3}; 66 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 1 | 0.5 | A | 0 | 3 | 16 / 12 / 28 of 32 | 88% | true | 16 / 12 |
| 1 | 0.5 | A | 1 | 3 | 16 / 8 / 24 of 32 | 75% | true | 16 / 8 |
| 1 | 0.5 | AR | 0 | 3 | 16 / 16 / 32 of 32 | 100% | false | 16 / 16 |
| 1 | 0.5 | AR | 1 | 3 | 16 / 16 / 32 of 32 | 100% | false | 16 / 16 |
| 1 | 0.5 | B | 0 | 3 | 4 / 0 / 4 of 32 | 12% | true | 16 / 0 |
| 1 | 0.5 | B | 1 | 3 | 4 / 0 / 4 of 32 | 12% | true | 16 / 0 |

era 2 β 0.125: rows by (adversarial custodians, custodians) {(0, 4): 131, (1, 4): 87, (2, 4): 38}; 62 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 2 | 0.125 | A | 10 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 2 | 0.125 | A | 11 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 2 | 0.125 | AR | 10 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 2 | 0.125 | AR | 11 | 0 | 28 / 28 / 56 of 56 | 100% | false | 28 / 28 |
| 2 | 0.125 | B | 10 | 0 | 4 / 0 / 4 of 56 | 7% | true | 12 / 0 |
| 2 | 0.125 | B | 11 | 0 | 4 / 0 / 4 of 56 | 7% | true | 8 / 0 |

era 2 β 0.25: rows by (adversarial custodians, custodians) {(0, 4): 55, (1, 4): 143, (2, 4): 58}; 62 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 2 | 0.25 | A | 10 | 0 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 2 | 0.25 | A | 11 | 0 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 2 | 0.25 | AR | 10 | 0 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 2 | 0.25 | AR | 11 | 0 | 24 / 24 / 48 of 48 | 100% | false | 24 / 24 |
| 2 | 0.25 | B | 10 | 0 | 4 / 0 / 4 of 48 | 8% | true | 24 / 0 |
| 2 | 0.25 | B | 11 | 0 | 4 / 0 / 4 of 48 | 8% | true | 24 / 0 |

era 2 β 0.5: rows by (adversarial custodians, custodians) {(0, 4): 2, (1, 4): 75, (2, 4): 109, (3, 4): 68, (4, 4): 2}; 62 distinct custodian sets over 256 rows

| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |
|---|---|---|---|---|---|---|---|---|
| 2 | 0.5 | A | 10 | 2 | 16 / 9 / 25 of 32 | 78% | true | 16 / 9 |
| 2 | 0.5 | A | 11 | 2 | 16 / 11 / 27 of 32 | 84% | true | 16 / 11 |
| 2 | 0.5 | AR | 10 | 2 | 16 / 16 / 32 of 32 | 100% | false | 16 / 16 |
| 2 | 0.5 | AR | 11 | 2 | 16 / 16 / 32 of 32 | 100% | false | 16 / 16 |
| 2 | 0.5 | B | 10 | 2 | 5 / 0 / 5 of 32 | 16% | true | 16 / 0 |
| 2 | 0.5 | B | 11 | 2 | 5 / 0 / 5 of 32 | 16% | true | 16 / 0 |
