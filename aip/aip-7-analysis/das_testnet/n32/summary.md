# DAS test network: 32 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads

network up in 11.7 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.0 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.4 s
- custody filled in 249 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 360 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 18, median 30, mean 32.0, p90 59, max 59 (expected 256 · S_e · r_c / n = 32.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 42.8, median 71.3, mean 76.0, p90 140.1, max 140.1
- custody MiB forwarded per node (replication): min 7.1, median 42.8, mean 57.0, p90 99.8, max 285.0; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 8192 lookups in 19.2 s wall, 284 ms per lookup
- agreement over 8192 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (32 samplers × 2 segments, all at once; wall 5.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.99 / 5.10 / 5.13 | 1458 | 138 | 56.9 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 4.99 / 5.05 / 5.11 | 1463 | 136 | 56.1 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 44.4, median 68.2, mean 72.6, p90 127.6, max 133.7
- served / sampled per node: min 0.53, median 0.82, mean 0.87, p90 1.53, max 1.61; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4190, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.59, median 0.90, mean 1.00, p90 1.77, max 1.89; 12.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3617 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.15 / 0.18 / 0.18 | 96 | 126 | 54.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.15 / 0.17 / 0.17 | 95 | 127 | 57.4 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 8.9, median 16.6, mean 16.5, p90 21.6, max 30.5
- served / sampled per node: min 0.11, median 0.20, mean 0.20, p90 0.26, max 0.37; on the wire (encoded requests and responses) served / received over all samplers 0.228; groups served by the network 1042, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.16, median 0.33, mean 0.33, p90 0.38, max 0.64; 13.2% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 894 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 8 of 32 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (24 samplers × 2 segments, all at once; wall 11.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 7.94 / 9.39 / 10.99 | 762 | 128 | 75.5 | 18.88 | 18.88 | 0.00 | 73.4% |
| 1 | 24 / 24 | 1800 / 1800 | 8.04 / 9.48 / 11.34 | 760 | 127 | 75.5 | 18.21 | 18.21 | 0.00 | 74.1% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 27.2, median 63.2, mean 72.1, p90 131.5, max 144.8
- served / sampled per node: min 0.33, median 0.76, mean 0.87, p90 1.58, max 1.74; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3121, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.42, median 0.87, mean 1.00, p90 1.76, max 2.05; 13.3% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2735 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (24 samplers × 2 segments, all at once; wall 9.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 7.70 / 9.35 / 9.51 | 881 | 128 | 76.1 | 18.17 | 18.17 | 0.00 | 74.4% |
| 1 | 24 / 24 | 1800 / 1800 | 8.06 / 9.64 / 9.80 | 877 | 130 | 77.3 | 19.21 | 19.21 | 0.00 | 73.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 37.7, median 61.6, mean 73.3, p90 132.6, max 140.3
- served / sampled per node: min 0.45, median 0.74, mean 0.88, p90 1.59, max 1.69; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3172, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.56, median 0.85, mean 1.00, p90 1.80, max 1.91; 11.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2785 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (32 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 32 | 392 / 2400 | 30.99 / 31.01 / 31.02 | 850 | 22 | 162.0 | 0.00 | 115.88 | 32.00 | 10.0% |

- KiB sampled per node (568 B per verified group): min 2.2, median 7.2, mean 6.8, p90 10.0, max 15.5
- KiB served per node (568 B per group served): min 0.0, median 3.9, mean 4.0, p90 6.1, max 10.0
- served / sampled per node: min 0.00, median 0.56, mean 0.64, p90 1.21, max 1.67; on the wire (encoded requests and responses) served / received over all samplers 0.927; groups served by the network 228, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.25, median 1.00, mean 1.10, p90 1.83, max 2.50; 41.8% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4161 sample requests answered, 233 row extensions by FFT (39 ms each, wall incl. queueing)

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (32 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 32 | 1128 / 2400 | 30.80 / 30.87 / 30.96 | 719 | 58 | 182.2 | 9.38 | 121.47 | 32.00 | 34.8% |

- KiB sampled per node (568 B per verified group): min 11.6, median 18.3, mean 19.6, p90 25.0, max 30.5
- KiB served per node (568 B per group served): min 5.5, median 12.8, mean 15.2, p90 23.9, max 36.1
- served / sampled per node: min 0.24, median 0.82, mean 0.80, p90 1.26, max 1.38; on the wire (encoded requests and responses) served / received over all samplers 1.045; groups served by the network 876, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.33, median 1.07, mean 1.09, p90 1.62, max 2.00; 27.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4807 sample requests answered, 752 row extensions by FFT (36 ms each, wall incl. queueing)

### Custody: honest-s2 (era 1, S_e = 2)

- segment 0 (stratum 1 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.1 s
- segment 1 (stratum 0 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.9 s
- custody filled in 248 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 359 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 38, median 58, mean 64.0, p90 115, max 115 (expected 256 · S_e · r_c / n = 64.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 45.1, median 68.9, mean 76.0, p90 136.6, max 136.6
- custody MiB forwarded per node (replication): min 0.0, median 46.3, mean 57.0, p90 103.3, max 224.4; writer uploaded 1216 MiB in total so far
- self-assigned custodians equal the true r_c closest for 512 of 512 topics; self-assigned custodians per topic (count: topics) {4: 512}
- lookups: every node looked up all 512 topics: 16384 lookups in 35.1 s wall, 258 ms per lookup
- agreement over 16384 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (32 samplers × 2 segments, all at once; wall 5.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.44 / 4.87 / 4.93 | 691 | 132 | 58.0 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 4.45 / 4.82 / 4.89 | 707 | 131 | 57.3 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 43.3, median 67.1, mean 73.5, p90 117.0, max 147.5
- served / sampled per node: min 0.52, median 0.81, mean 0.88, p90 1.41, max 1.77; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4238, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.57, median 0.92, mean 1.00, p90 1.59, max 1.97; 11.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3690 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Custody: honest-s4 (era 2, S_e = 4)

- segment 0 (stratum 1 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.6 s
- segment 1 (stratum 2 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.5 s
- custody filled in 244 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 354 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 55, median 128, mean 128.0, p90 253, max 253 (expected 256 · S_e · r_c / n = 128.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 34.4, median 68.9, mean 76.0, p90 154.4, max 154.4
- custody MiB forwarded per node (replication): min 7.1, median 46.3, mean 57.0, p90 110.4, max 231.6; writer uploaded 1824 MiB in total so far
- self-assigned custodians equal the true r_c closest for 1024 of 1024 topics; self-assigned custodians per topic (count: topics) {4: 1024}
- lookups: every node looked up all 1024 topics: 32768 lookups in 69.7 s wall, 258 ms per lookup
- agreement over 32768 lookups (era 2): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (32 samplers × 2 segments, all at once; wall 5.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.89 / 4.94 / 4.94 | 1492 | 128 | 56.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 4.90 / 4.94 / 4.95 | 1467 | 128 | 57.2 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 34.9, median 67.7, mean 72.8, p90 139.8, max 158.6
- served / sampled per node: min 0.42, median 0.81, mean 0.87, p90 1.68, max 1.91; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4197, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.91, mean 1.00, p90 1.93, max 2.15; 12.6% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3634 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

total run time 980 s
