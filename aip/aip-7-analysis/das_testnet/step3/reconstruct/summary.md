# PoC-4 step 3, scenario reconstruct: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 25.6 s


## Segment 0: the writer pushes 160 of 256 rows and leaves

- push: 160 rows accepted, custody filled in 80 s; holders per row (holders: rows) {0: 96, 4: 160}
- reconstructor collected 160 rows from custodians in 35 s (96 not found)
- reconstruction: held 160, recovered 96, complete true; erasure decoding 7.7 s on 3 threads; FK20 proof sets of the recovered rows 278 s wall (8.7 s per row on one core)
- re-seed: 256 rows offered to 32 custodians, 371 accepted; custody refilled in 48 s; holders per row (holders: rows) {4: 256}
- sampling (reconstructor as fallback): 32 / 32 available; time median 2.49 / p90 2.53 / max 2.54 s; per node: 57.3 requests, 0.00 failed, 0.00 to reconstructors; rows rejected by custodians so far: 0

## Segment 1: the writer pushes 127 of 256 rows and leaves

- push: 127 rows accepted, custody filled in 65 s; holders per row (holders: rows) {0: 129, 4: 127}
- reconstructor collected 127 rows from custodians in 35 s (129 not found)
- reconstruction: held 127, recovered 0, complete false; erasure decoding 0.0 s on 3 threads; FK20 proof sets of the recovered rows 0 s wall (0.0 s per row on one core)
- not re-seeded: fewer than 128 rows, nothing recovered or claimed
- sampling (reconstructor as fallback): 0 / 32 available; time median 30.11 / p90 30.12 / max 30.13 s; per node: 161.3 requests, 0.00 failed, 32.00 to reconstructors; rows rejected by custodians so far: 0
