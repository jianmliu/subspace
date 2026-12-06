# DAS test network: 32 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads

network up in 11.3 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.3 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.5 s
- custody filled in 248 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 359 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 13, median 32, mean 32.0, p90 51, max 54 (expected 256 · S_e · r_c / n = 32.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 30.9, median 76.0, mean 76.0, p90 121.1, max 128.3
- custody MiB forwarded per node (replication): min 7.1, median 49.9, mean 57.0, p90 121.1, max 199.5; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 8192 lookups in 17.1 s wall, 257 ms per lookup
- agreement over 8192 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (32 samplers × 2 segments, all at once; wall 4.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.45 / 4.75 / 4.78 | 961 | 127 | 56.1 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 4.34 / 4.78 / 4.82 | 991 | 127 | 57.5 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 22.7, median 77.1, mean 72.5, p90 108.2, max 119.3
- served / sampled per node: min 0.27, median 0.93, mean 0.87, p90 1.30, max 1.43; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4183, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.34, median 1.07, mean 1.00, p90 1.46, max 1.62; 12.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3636 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.14 / 0.15 / 0.17 | 94 | 124 | 57.9 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.14 / 0.16 / 0.17 | 94 | 124 | 57.1 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 6.7, median 12.8, mean 15.4, p90 20.5, max 31.6
- served / sampled per node: min 0.08, median 0.15, mean 0.18, p90 0.25, max 0.38; on the wire (encoded requests and responses) served / received over all samplers 0.208; groups served by the network 1068, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.13, median 0.28, mean 0.30, p90 0.33, max 0.63; 11.0% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 920 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 8 of 32 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (24 samplers × 2 segments, all at once; wall 13.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 9.48 / 11.23 / 13.24 | 1121 | 129 | 76.0 | 18.96 | 18.96 | 0.00 | 75.3% |
| 1 | 24 / 24 | 1800 / 1800 | 9.14 / 11.15 / 11.21 | 1108 | 129 | 73.8 | 16.54 | 16.54 | 0.00 | 78.9% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 18.3, median 77.1, mean 72.2, p90 103.7, max 127.0
- served / sampled per node: min 0.22, median 0.93, mean 0.87, p90 1.25, max 1.53; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3125, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.26, median 1.07, mean 1.00, p90 1.37, max 1.57; 13.2% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2741 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (24 samplers × 2 segments, all at once; wall 12.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 8.61 / 10.57 / 10.82 | 564 | 125 | 74.0 | 17.17 | 17.17 | 0.00 | 78.0% |
| 1 | 24 / 24 | 1800 / 1800 | 8.82 / 10.83 / 11.65 | 616 | 125 | 74.5 | 18.08 | 18.08 | 0.00 | 76.8% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 25.0, median 77.7, mean 72.0, p90 98.2, max 126.5
- served / sampled per node: min 0.30, median 0.93, mean 0.87, p90 1.18, max 1.52; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3116, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.36, median 1.11, mean 1.00, p90 1.32, max 1.61; 13.4% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2718 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (32 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 32 | 431 / 2400 | 30.96 / 30.98 / 31.02 | 732 | 22 | 163.6 | 0.03 | 115.88 | 32.00 | 12.7% |

- KiB sampled per node (568 B per verified group): min 4.4, median 7.2, mean 7.5, p90 10.5, max 12.2
- KiB served per node (568 B per group served): min 0.0, median 4.4, mean 4.8, p90 10.5, max 13.9
- served / sampled per node: min 0.00, median 0.62, mean 0.69, p90 1.44, max 2.08; on the wire (encoded requests and responses) served / received over all samplers 0.936; groups served by the network 277, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.13, median 1.00, mean 1.05, p90 1.89, max 2.92; 35.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4211 sample requests answered, 251 row extensions by FFT (34 ms each, wall incl. queueing)

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (32 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 32 | 1059 / 2400 | 30.97 / 31.01 / 31.01 | 751 | 59 | 183.0 | 9.69 | 122.38 | 32.00 | 32.3% |

- KiB sampled per node (568 B per verified group): min 9.4, median 19.4, mean 18.4, p90 23.3, max 33.8
- KiB served per node (568 B per group served): min 1.1, median 15.0, mean 14.9, p90 23.9, max 33.8
- served / sampled per node: min 0.10, median 0.86, mean 0.84, p90 1.37, max 1.71; on the wire (encoded requests and responses) served / received over all samplers 1.077; groups served by the network 857, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.27, median 1.18, mean 1.13, p90 1.85, max 2.06; 27.4% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4832 sample requests answered, 742 row extensions by FFT (36 ms each, wall incl. queueing)

### Custody: honest-s2 (era 1, S_e = 2)

- segment 0 (stratum 1 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.9 s
- segment 1 (stratum 0 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.0 s
- custody filled in 250 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 362 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 27, median 60, mean 64.0, p90 117, max 136 (expected 256 · S_e · r_c / n = 64.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 32.1, median 71.3, mean 76.0, p90 138.9, max 161.5
- custody MiB forwarded per node (replication): min 7.1, median 49.9, mean 57.0, p90 114.0, max 149.6; writer uploaded 1216 MiB in total so far
- self-assigned custodians equal the true r_c closest for 512 of 512 topics; self-assigned custodians per topic (count: topics) {4: 512}
- lookups: every node looked up all 512 topics: 16384 lookups in 37.0 s wall, 275 ms per lookup
- agreement over 16384 lookups (era 1): found set equals the self-assigned custodians in 99.9% and the true r_c closest in 99.9%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (32 samplers × 2 segments, all at once; wall 30.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 4.90 / 5.02 / 5.03 | 1263 | 129 | 57.3 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 31 / 32 | 2399 / 2400 | 4.91 / 5.02 / 30.00 | 1271 | 133 | 57.0 | 0.00 | 0.47 | 0.00 | 99.9% |

- KiB sampled per node (568 B per verified group): min 82.6, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 30.5, median 64.9, mean 72.3, p90 127.6, max 161.4
- served / sampled per node: min 0.37, median 0.78, mean 0.87, p90 1.53, max 1.95; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4170, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.41, median 0.93, mean 1.00, p90 1.74, max 2.28; 13.1% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3658 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Custody: honest-s4 (era 2, S_e = 4)

- segment 0 (stratum 1 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.7 s
- segment 1 (stratum 2 of 4): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.7 s
- custody filled in 249 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 362 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 68, median 127, mean 128.0, p90 190, max 235 (expected 256 · S_e · r_c / n = 128.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 36.8, median 77.2, mean 76.0, p90 115.2, max 140.1
- custody MiB forwarded per node (replication): min 10.7, median 53.4, mean 57.0, p90 106.9, max 156.8; writer uploaded 1824 MiB in total so far
- self-assigned custodians equal the true r_c closest for 1024 of 1024 topics; self-assigned custodians per topic (count: topics) {4: 1024}
- lookups: every node looked up all 1024 topics: 32768 lookups in 75.1 s wall, 281 ms per lookup
- agreement over 32768 lookups (era 2): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (32 samplers × 2 segments, all at once; wall 5.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 5.05 / 5.12 / 5.13 | 1532 | 134 | 57.1 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 5.07 / 5.12 / 5.13 | 1554 | 134 | 57.2 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 35.5, median 72.1, mean 72.4, p90 99.3, max 148.7
- served / sampled per node: min 0.43, median 0.87, mean 0.87, p90 1.19, max 1.79; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4174, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.99, mean 1.00, p90 1.37, max 2.01; 13.0% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3655 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

total run time 1021 s
