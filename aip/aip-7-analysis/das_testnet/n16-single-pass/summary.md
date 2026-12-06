# DAS test network: 16 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads

network up in 4.5 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.9 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.4 s
- custody filled in 250 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 361 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 50, median 65, mean 64.0, p90 75, max 92 (expected 256 · S_e · r_c / n = 64.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 118.8, median 154.4, mean 152.0, p90 178.1, max 218.5
- custody MiB forwarded per node (replication): min 28.5, median 99.8, mean 114.0, p90 235.1, max 456.0; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 4096 lookups in 5.6 s wall, 83 ms per lookup
- agreement over 4096 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (16 samplers × 2 segments, all at once; wall 11.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 16 / 16 | 1200 / 1200 | 10.48 / 11.04 / 11.05 | 701 | 124 | 54.9 | 6.50 | 6.50 | 0.00 | 88.4% |
| 1 | 16 / 16 | 1200 / 1200 | 10.00 / 11.07 / 11.12 | 676 | 122 | 53.2 | 6.50 | 6.50 | 0.00 | 87.7% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 41.0, median 72.1, mean 69.3, p90 85.4, max 109.8
- served / sampled per node: min 0.49, median 0.87, mean 0.83, p90 1.03, max 1.32; on the wire (encoded requests and responses) served / received over all samplers 1.140; groups served by the network 1999, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.72, median 1.11, mean 1.10, p90 1.31, max 1.74; 27.0% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1729 sample requests answered, 691 row extensions by FFT (36 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 5.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.34 / 0.40 / 0.42 | 94 | 122 | 48.9 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.36 / 0.40 / 0.43 | 94 | 123 | 47.6 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 16.6, median 27.2, mean 28.0, p90 33.8, max 35.5
- served / sampled per node: min 0.20, median 0.33, mean 0.34, p90 0.41, max 0.43; on the wire (encoded requests and responses) served / received over all samplers 0.453; groups served by the network 891, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.51, median 0.58, mean 0.59, p90 0.61, max 0.82; 25.8% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 772 sample requests answered, 272 row extensions by FFT (35 ms each, wall incl. queueing)

## Silent custodians: 4 of 16 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (12 samplers × 2 segments, all at once; wall 10.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 12 / 12 | 900 / 900 | 9.27 / 10.05 / 10.54 | 585 | 121 | 64.9 | 16.17 | 16.17 | 0.00 | 72.5% |
| 1 | 12 / 12 | 900 / 900 | 8.79 / 9.69 / 9.71 | 586 | 123 | 63.5 | 15.75 | 15.75 | 0.00 | 72.4% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 44.9, median 57.1, mean 61.7, p90 89.9, max 98.7
- served / sampled per node: min 0.54, median 0.69, mean 0.74, p90 1.08, max 1.19; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1335, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.70, median 0.96, mean 1.00, p90 1.46, max 1.47; 25.8% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1158 sample requests answered, 475 row extensions by FFT (36 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (12 samplers × 2 segments, all at once; wall 10.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 12 / 12 | 900 / 900 | 7.58 / 9.39 / 9.84 | 546 | 124 | 65.1 | 15.42 | 15.42 | 0.00 | 74.8% |
| 1 | 12 / 12 | 900 / 900 | 8.73 / 9.63 / 10.09 | 548 | 122 | 65.3 | 16.50 | 16.50 | 0.00 | 74.1% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 47.1, median 57.7, mean 62.3, p90 93.2, max 103.7
- served / sampled per node: min 0.57, median 0.69, mean 0.75, p90 1.12, max 1.25; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 1347, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.75, median 0.91, mean 1.00, p90 1.46, max 1.50; 25.2% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1182 sample requests answered, 392 row extensions by FFT (35 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (16 samplers × 1 segments, all at once; wall 6.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 16 | 583 / 1200 | 6.28 / 6.36 / 6.39 | 455 | 62 | 186.1 | 7.00 | 95.00 | 33.88 | 38.9% |

- KiB sampled per node (568 B per verified group): min 17.2, median 20.0, mean 20.2, p90 23.3, max 23.3
- KiB served per node (568 B per group served): min 5.5, median 16.1, mean 30.7, p90 116.5, max 117.6
- served / sampled per node: min 0.26, median 0.78, mean 1.55, p90 5.53, max 6.42; on the wire (encoded requests and responses) served / received over all samplers 1.924; groups served by the network 885, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.36, median 1.11, mean 1.82, p90 5.95, max 6.64; 27.3% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 2831 sample requests answered, 455 row extensions by FFT (39 ms each, wall incl. queueing)

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (16 samplers × 1 segments, all at once; wall 13.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 16 | 969 / 1200 | 13.35 / 13.50 / 13.52 | 378 | 103 | 101.5 | 11.75 | 40.00 | 13.25 | 72.0% |

- KiB sampled per node (568 B per verified group): min 31.1, median 33.8, mean 33.6, p90 36.1, max 36.1
- KiB served per node (568 B per group served): min 14.4, median 22.7, mean 23.1, p90 30.5, max 33.3
- served / sampled per node: min 0.43, median 0.67, mean 0.69, p90 0.94, max 0.98; on the wire (encoded requests and responses) served / received over all samplers 1.008; groups served by the network 666, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.68, median 1.03, mean 1.01, p90 1.23, max 1.42; 31.9% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1412 sample requests answered, 834 row extensions by FFT (37 ms each, wall incl. queueing)

### Custody: honest-s2 (era 1, S_e = 2)

- segment 0 (stratum 1 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.8 s
- segment 1 (stratum 0 of 2): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 2.5 s
- custody filled in 251 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 363 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 91, median 129, mean 128.0, p90 155, max 171 (expected 256 · S_e · r_c / n = 128.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 108.1, median 153.2, mean 152.0, p90 184.1, max 203.1
- custody MiB forwarded per node (replication): min 17.8, median 64.1, mean 114.0, p90 199.5, max 552.2; writer uploaded 1216 MiB in total so far
- self-assigned custodians equal the true r_c closest for 512 of 512 topics; self-assigned custodians per topic (count: topics) {4: 512}
- lookups: every node looked up all 512 topics: 8192 lookups in 11.0 s wall, 73 ms per lookup
- agreement over 8192 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (16 samplers × 2 segments, all at once; wall 10.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 14 / 16 | 1198 / 1200 | 9.78 / 10.13 / 10.16 | 793 | 125 | 53.6 | 5.69 | 5.56 | 0.00 | 90.2% |
| 1 | 15 / 16 | 1199 / 1200 | 9.78 / 10.12 / 10.13 | 763 | 123 | 54.8 | 5.81 | 5.81 | 0.00 | 89.7% |

- KiB sampled per node (568 B per verified group): min 82.1, median 83.2, mean 83.1, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 42.2, median 67.7, mean 69.6, p90 92.1, max 98.2
- served / sampled per node: min 0.51, median 0.81, mean 0.84, p90 1.11, max 1.18; on the wire (encoded requests and responses) served / received over all samplers 1.119; groups served by the network 2007, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.66, median 1.05, mean 1.09, p90 1.45, max 1.50; 25.2% of a node's samples fall on rows it custodies itself (r_c / n = 25.0%)
- servers: 1735 sample requests answered, 654 row extensions by FFT (36 ms each, wall incl. queueing)

total run time 591 s
