# DAS test network: 16 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads

network up in 4.5 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.6 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.1 s
- custody filled in 250 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 362 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 41, median 64, mean 64.0, p90 79, max 80 (expected 256 · S_e · r_c / n = 64.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 97.4, median 152.0, mean 152.0, p90 187.6, max 190.0
- custody MiB forwarded per node (replication): min 7.1, median 114.0, mean 114.0, p90 285.0, max 420.4; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 4096 lookups in 5.6 s wall, 83 ms per lookup
- agreement over 4096 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (16 samplers × 2 segments, all at once; wall 2.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 16 / 16 | 1200 / 1200 | 2.42 / 2.44 / 2.44 | 756 | 129 | 49.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 16 / 16 | 1200 / 1200 | 2.41 / 2.43 / 2.44 | 735 | 133 | 49.1 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 43.3, median 65.5, mean 62.9, p90 74.9, max 77.1
- served / sampled per node: min 0.52, median 0.79, mean 0.76, p90 0.90, max 0.93; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1815, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.66, median 1.03, mean 1.00, p90 1.21, max 1.23; 24.4% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1576 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.15 / 0.15 / 0.17 | 96 | 123 | 48.0 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.14 / 0.15 / 0.17 | 94 | 124 | 50.9 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 11.1, median 24.4, mean 24.9, p90 28.8, max 46.6
- served / sampled per node: min 0.13, median 0.29, mean 0.30, p90 0.35, max 0.56; on the wire (encoded requests and responses) served / received over all samplers 0.393; groups served by the network 912, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.21, median 0.55, mean 0.54, p90 0.61, max 0.91; 24.0% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 791 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 4 of 16 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (12 samplers × 2 segments, all at once; wall 8.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 12 / 12 | 900 / 900 | 6.84 / 8.71 / 8.77 | 486 | 129 | 66.1 | 15.67 | 15.67 | 0.00 | 72.9% |
| 1 | 12 / 12 | 900 / 900 | 6.53 / 6.94 / 7.05 | 464 | 130 | 64.8 | 14.17 | 14.17 | 0.00 | 75.2% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 37.2, median 63.2, mean 64.3, p90 87.6, max 102.6
- served / sampled per node: min 0.45, median 0.76, mean 0.77, p90 1.05, max 1.23; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1391, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.60, median 0.95, mean 1.00, p90 1.34, max 1.48; 22.7% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1213 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (12 samplers × 2 segments, all at once; wall 9.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 12 / 12 | 900 / 900 | 6.66 / 6.92 / 8.55 | 556 | 131 | 61.6 | 14.67 | 14.67 | 0.00 | 72.5% |
| 1 | 12 / 12 | 900 / 900 | 6.97 / 8.72 / 9.01 | 568 | 130 | 67.2 | 17.83 | 17.83 | 0.00 | 69.3% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 30.0, median 60.5, mean 62.0, p90 94.9, max 107.1
- served / sampled per node: min 0.36, median 0.73, mean 0.74, p90 1.14, max 1.29; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1341, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.95, mean 1.00, p90 1.45, max 1.60; 25.5% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1155 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (16 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 16 | 258 / 1200 | 30.93 / 31.05 / 31.08 | 384 | 27 | 159.6 | 0.00 | 113.50 | 32.00 | 10.5% |

- KiB sampled per node (568 B per verified group): min 4.4, median 8.9, mean 8.9, p90 13.3, max 14.4
- KiB served per node (568 B per group served): min 1.1, median 3.9, mean 3.9, p90 7.2, max 7.8
- served / sampled per node: min 0.12, median 0.40, mean 0.47, p90 0.93, max 1.00; on the wire (encoded requests and responses) served / received over all samplers 0.925; groups served by the network 112, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.62, median 0.94, mean 1.02, p90 1.60, max 1.69; 56.6% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 2041 sample requests answered, 191 row extensions by FFT (35 ms each, wall incl. queueing)

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (16 samplers × 1 segments, all at once; wall 30.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 16 | 738 / 1200 | 30.67 / 30.72 / 30.72 | 385 | 76 | 176.9 | 5.56 | 116.44 | 31.00 | 45.7% |

- KiB sampled per node (568 B per verified group): min 15.0, median 23.9, mean 25.6, p90 37.7, max 38.3
- KiB served per node (568 B per group served): min 9.4, median 14.4, mean 14.6, p90 18.3, max 18.9
- served / sampled per node: min 0.35, median 0.62, mean 0.60, p90 0.82, max 0.89; on the wire (encoded requests and responses) served / received over all samplers 0.989; groups served by the network 421, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.66, median 1.05, mean 1.06, p90 1.36, max 1.44; 43.6% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 2334 sample requests answered, 696 row extensions by FFT (35 ms each, wall incl. queueing)

### Custody: honest-s2 (era 1, S_e = 2)

- segment 0 (stratum 1 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.8 s
- segment 1 (stratum 0 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.5 s
- custody filled in 247 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 358 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 84, median 155, mean 128.0, p90 163, max 165 (expected 256 · S_e · r_c / n = 128.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 99.8, median 184.1, mean 152.0, p90 193.6, max 195.9
- custody MiB forwarded per node (replication): min 17.8, median 96.2, mean 114.0, p90 288.6, max 409.7; writer uploaded 1216 MiB in total so far
- self-assigned custodians equal the true r_c closest for 512 of 512 topics; self-assigned custodians per topic (count: topics) {4: 512}
- lookups: every node looked up all 512 topics: 8192 lookups in 11.4 s wall, 80 ms per lookup
- agreement over 8192 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (16 samplers × 2 segments, all at once; wall 2.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 16 / 16 | 1200 / 1200 | 2.38 / 2.51 / 2.52 | 569 | 128 | 49.8 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 16 / 16 | 1200 / 1200 | 2.36 / 2.52 / 2.54 | 559 | 130 | 49.9 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 35.5, median 71.0, mean 64.2, p90 89.3, max 96.5
- served / sampled per node: min 0.43, median 0.85, mean 0.77, p90 1.07, max 1.16; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1851, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.61, median 1.11, mean 1.00, p90 1.37, max 1.47; 22.9% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1594 sample requests answered, 10 row extensions by FFT (38 ms each, wall incl. queueing)

total run time 607 s
