# DAS test network: 32 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads

network up in 11.5 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.5 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.9 s
- custody filled in 258 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 373 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 16, median 31, mean 32.0, p90 47, max 52 (expected 256 · S_e · r_c / n = 32.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 38.0, median 73.6, mean 76.0, p90 111.6, max 123.5
- custody MiB forwarded per node (replication): min 0.0, median 57.0, mean 57.0, p90 106.9, max 128.3; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 8192 lookups in 17.8 s wall, 260 ms per lookup
- agreement over 8192 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (32 samplers × 2 segments, all at once; wall 5.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 5.24 / 5.43 / 5.46 | 1230 | 135 | 56.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 5.25 / 5.42 / 5.46 | 1200 | 134 | 56.4 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 37.7, median 69.3, mean 72.7, p90 97.6, max 117.6
- served / sampled per node: min 0.45, median 0.83, mean 0.87, p90 1.17, max 1.41; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4192, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.53, median 0.97, mean 1.00, p90 1.33, max 1.63; 12.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3609 sample requests answered, 22 row extensions by FFT (41 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.16 / 0.18 / 0.18 | 100 | 127 | 56.9 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.15 / 0.16 / 0.16 | 97 | 130 | 59.0 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 7.2, median 16.6, mean 15.5, p90 17.8, max 31.1
- served / sampled per node: min 0.09, median 0.20, mean 0.19, p90 0.21, max 0.37; on the wire (encoded requests and responses) served / received over all samplers 0.211; groups served by the network 1060, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.15, median 0.33, mean 0.30, p90 0.37, max 0.54; 11.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 927 sample requests answered, 5 row extensions by FFT (37 ms each, wall incl. queueing)

## Silent custodians: 8 of 32 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (24 samplers × 2 segments, all at once; wall 11.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 8.12 / 9.82 / 11.19 | 981 | 131 | 76.4 | 18.42 | 18.42 | 0.00 | 72.8% |
| 1 | 24 / 24 | 1800 / 1800 | 8.74 / 9.47 / 10.86 | 950 | 131 | 76.2 | 19.46 | 19.46 | 0.00 | 70.6% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 26.6, median 66.0, mean 73.3, p90 118.1, max 155.9
- served / sampled per node: min 0.32, median 0.79, mean 0.88, p90 1.42, max 1.87; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3172, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.37, median 0.93, mean 1.00, p90 1.58, max 2.09; 11.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2753 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (24 samplers × 2 segments, all at once; wall 11.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 8.21 / 9.80 / 11.35 | 1185 | 133 | 75.8 | 17.62 | 17.62 | 0.00 | 74.2% |
| 1 | 24 / 24 | 1800 / 1800 | 8.25 / 9.53 / 10.09 | 1187 | 132 | 74.5 | 18.21 | 18.21 | 0.00 | 72.4% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 34.9, median 60.5, mean 73.0, p90 120.4, max 158.1
- served / sampled per node: min 0.42, median 0.73, mean 0.88, p90 1.45, max 1.90; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3159, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.48, median 0.92, mean 1.00, p90 1.59, max 2.09; 12.2% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2747 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (32 samplers × 1 segments, all at once; wall 8.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 32 | 1168 / 2400 | 8.04 / 8.04 / 8.04 | 817 | 64 | 190.5 | 0.03 | 95.91 | 33.34 | 45.5% |

- KiB sampled per node (568 B per verified group): min 17.2, median 20.0, mean 20.2, p90 22.7, max 25.5
- KiB served per node (568 B per group served): min 9.4, median 16.1, mean 18.4, p90 28.8, max 46.0
- served / sampled per node: min 0.47, median 0.81, mean 0.93, p90 1.61, max 2.37; on the wire (encoded requests and responses) served / received over all samplers 1.008; groups served by the network 1060, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.58, median 0.94, mean 1.05, p90 1.73, max 2.49; 12.3% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 5060 sample requests answered, 489 row extensions by FFT (43 ms each, wall incl. queueing)

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (32 samplers × 1 segments, all at once; wall 16.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 32 | 1869 / 2400 | 16.72 / 16.86 / 16.86 | 584 | 102 | 121.2 | 19.03 | 48.81 | 15.22 | 68.1% |

- KiB sampled per node (568 B per verified group): min 29.4, median 32.7, mean 32.4, p90 33.8, max 34.9
- KiB served per node (568 B per group served): min 12.8, median 26.1, mean 29.3, p90 45.5, max 66.6
- served / sampled per node: min 0.38, median 0.85, mean 0.90, p90 1.37, max 1.97; on the wire (encoded requests and responses) served / received over all samplers 1.074; groups served by the network 1692, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.98, mean 1.06, p90 1.52, max 2.18; 15.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3392 sample requests answered, 1025 row extensions by FFT (37 ms each, wall incl. queueing)

### Custody: honest-s2 (era 1, S_e = 2)

- segment 0 (stratum 1 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.3 s
- segment 1 (stratum 0 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.2 s
- custody filled in 254 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 367 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 44, median 58, mean 64.0, p90 89, max 100 (expected 256 · S_e · r_c / n = 64.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 52.3, median 68.9, mean 76.0, p90 105.7, max 118.8
- custody MiB forwarded per node (replication): min 3.6, median 49.9, mean 57.0, p90 114.0, max 149.6; writer uploaded 1216 MiB in total so far
- self-assigned custodians equal the true r_c closest for 512 of 512 topics; self-assigned custodians per topic (count: topics) {4: 512}
- lookups: every node looked up all 512 topics: 16384 lookups in 34.8 s wall, 255 ms per lookup
- agreement over 16384 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (32 samplers × 2 segments, all at once; wall 5.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.71 / 5.20 / 5.26 | 1012 | 131 | 57.2 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 4.81 / 5.22 / 5.24 | 1057 | 130 | 57.2 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 43.8, median 69.9, mean 72.5, p90 93.2, max 123.7
- served / sampled per node: min 0.53, median 0.84, mean 0.87, p90 1.12, max 1.49; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4185, by the writer as reconstructor (cumulative) 2
- (served to others + answered from own custody) / sampled per node: min 0.65, median 0.95, mean 1.00, p90 1.29, max 1.65; 12.8% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3660 sample requests answered, 21 row extensions by FFT (47 ms each, wall incl. queueing)

### Custody: honest-s4 (era 2, S_e = 4)

- segment 0 (stratum 1 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.9 s
- segment 1 (stratum 2 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.9 s
- custody filled in 256 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 373 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 55, median 129, mean 128.0, p90 178, max 231 (expected 256 · S_e · r_c / n = 128.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 32.1, median 74.8, mean 76.0, p90 109.3, max 142.5
- custody MiB forwarded per node (replication): min 0.0, median 49.9, mean 57.0, p90 121.1, max 135.4; writer uploaded 1824 MiB in total so far
- self-assigned custodians equal the true r_c closest for 1024 of 1024 topics; self-assigned custodians per topic (count: topics) {4: 1024}
- lookups: every node looked up all 1024 topics: 32768 lookups in 73.4 s wall, 274 ms per lookup
- agreement over 32768 lookups (era 2): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (32 samplers × 2 segments, all at once; wall 7.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 7.56 / 7.88 / 7.88 | 1551 | 142 | 65.7 | 7.22 | 7.22 | 0.00 | 88.7% |
| 1 | 32 / 32 | 2400 / 2400 | 7.46 / 7.88 / 7.90 | 1601 | 146 | 61.7 | 5.03 | 5.03 | 0.00 | 92.3% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 33.8, median 73.2, mean 81.6, p90 162.5, max 181.9
- served / sampled per node: min 0.41, median 0.88, mean 0.98, p90 1.95, max 2.19; on the wire (encoded requests and responses) served / received over all samplers 1.109; groups served by the network 4706, by the writer as reconstructor (cumulative) 2
- (served to others + answered from own custody) / sampled per node: min 0.46, median 1.00, mean 1.10, p90 2.12, max 2.40; 11.6% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4076 sample requests answered, 147 row extensions by FFT (41 ms each, wall incl. queueing)

total run time 977 s
