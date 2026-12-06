# DAS test network: 64 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 128

network up in 15.4 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 4.7 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.2 s
- custody filled in 263 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 381 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 5, median 15, mean 16.0, p90 24, max 31 (expected 256 · S_e · r_c / n = 16.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 11.9, median 35.6, mean 38.0, p90 57.0, max 73.6
- custody MiB forwarded per node (replication): min 0.0, median 28.5, mean 28.5, p90 57.0, max 92.6; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 16384 lookups in 51.2 s wall, 627 ms per lookup
- agreement over 16384 lookups (era 0): found set equals the self-assigned custodians in 99.7% and the true r_c closest in 99.7%; 99.9% of custodians found are self-assigned, 99.9% are among the true r_c closest

### Sampling: honest-s1 (64 samplers × 2 segments, all at once; wall 11.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 11.17 / 11.32 / 11.35 | 3088 | 146 | 61.1 | 0.02 | 0.06 | 0.00 | 99.9% |
| 1 | 64 / 64 | 4800 / 4800 | 11.20 / 11.34 / 11.35 | 3084 | 146 | 60.9 | 0.00 | 0.09 | 0.00 | 99.8% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 17.8, median 73.2, mean 77.9, p90 112.0, max 147.5
- served / sampled per node: min 0.21, median 0.88, mean 0.94, p90 1.35, max 1.77; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 8990, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.21, median 0.93, mean 1.00, p90 1.46, max 1.91; 6.4% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 7808 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.18 / 0.18 / 0.18 | 99 | 144 | 62.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.16 / 0.17 / 0.18 | 99 | 144 | 63.1 | 0.00 | 0.12 | 0.00 | 99.8% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 2.2, median 7.2, mean 7.6, p90 11.1, max 11.1
- served / sampled per node: min 0.03, median 0.09, mean 0.09, p90 0.13, max 0.13; on the wire (encoded requests and responses) served / received over all samplers 0.096; groups served by the network 1140, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.05, median 0.15, mean 0.14, p90 0.20, max 0.20; 5.0% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 1004 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 16 of 64 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (48 samplers × 2 segments, all at once; wall 31.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 35 / 48 | 3583 / 3600 | 29.08 / 30.00 / 30.00 | 785 | 167 | 124.9 | 64.17 | 63.88 | 0.00 | 51.8% |
| 1 | 27 / 48 | 3572 / 3600 | 29.46 / 30.00 / 30.00 | 800 | 158 | 124.9 | 64.35 | 63.90 | 0.00 | 51.5% |

- KiB sampled per node (568 B per verified group): min 81.0, median 82.6, mean 82.7, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 25.5, median 97.6, mean 124.2, p90 196.9, max 389.9
- served / sampled per node: min 0.31, median 1.19, mean 1.50, p90 2.40, max 4.72; on the wire (encoded requests and responses) served / received over all samplers 1.598; groups served by the network 10751, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.33, median 1.24, mean 1.56, p90 2.48, max 4.80; 6.0% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 9277 sample requests answered, 1629 row extensions by FFT (44 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (48 samplers × 2 segments, all at once; wall 14.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 48 / 48 | 3600 / 3600 | 11.63 / 13.26 / 14.87 | 2375 | 148 | 80.0 | 17.92 | 17.94 | 0.00 | 77.8% |
| 1 | 48 / 48 | 3600 / 3600 | 11.05 / 13.51 / 14.23 | 2438 | 147 | 77.2 | 16.65 | 16.67 | 0.00 | 78.7% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 21.1, median 75.4, mean 77.9, p90 120.9, max 183.0
- served / sampled per node: min 0.25, median 0.91, mean 0.94, p90 1.45, max 2.20; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 6743, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.27, median 0.97, mean 1.00, p90 1.51, max 2.24; 6.3% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 5889 sample requests answered, 16 row extensions by FFT (47 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (64 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 64 | 1087 / 4800 | 30.08 / 30.27 / 30.36 | 1041 | 37 | 176.0 | 14.09 | 123.19 | 32.19 | 13.7% |

- KiB sampled per node (568 B per verified group): min 2.2, median 10.0, mean 9.4, p90 13.3, max 15.5
- KiB served per node (568 B per group served): min 0.0, median 16.1, mean 51.7, p90 185.8, max 276.8
- served / sampled per node: min 0.00, median 1.62, mean 7.13, p90 24.19, max 72.50; on the wire (encoded requests and responses) served / received over all samplers 5.217; groups served by the network 5962, by the writer as reconstructor (cumulative) 6
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.80, mean 7.28, p90 24.31, max 73.25; 13.3% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 13261 sample requests answered, 694 row extensions by FFT (53 ms each, wall incl. queueing)
- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (64 samplers × 1 segments, all at once; wall 31.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 64 | 1987 / 4800 | 30.35 / 30.98 / 31.14 | 1547 | 65 | 189.5 | 20.25 | 126.95 | 32.14 | 28.4% |

- KiB sampled per node (568 B per verified group): min 3.3, median 17.2, mean 17.2, p90 24.4, max 33.3
- KiB served per node (568 B per group served): min 3.9, median 16.1, mean 18.8, p90 27.2, max 55.5
- served / sampled per node: min 0.15, median 1.07, mean 1.26, p90 2.82, max 4.47; on the wire (encoded requests and responses) served / received over all samplers 1.247; groups served by the network 2173, by the writer as reconstructor (cumulative) 11
- (served to others + answered from own custody) / sampled per node: min 0.20, median 1.26, mean 1.43, p90 3.13, max 4.93; 15.9% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 10068 sample requests answered, 846 row extensions by FFT (46 ms each, wall incl. queueing)

total run time 454 s
