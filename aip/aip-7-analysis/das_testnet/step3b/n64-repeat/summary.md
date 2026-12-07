# DAS test network: 64 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 128

network up in 16.7 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 4.4 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 3.3 s
- custody filled in 258 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 374 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 5, median 16, mean 16.0, p90 22, max 33 (expected 256 · S_e · r_c / n = 16.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 11.9, median 38.0, mean 38.0, p90 52.3, max 78.4
- custody MiB forwarded per node (replication): min 0.0, median 28.5, mean 28.5, p90 64.1, max 128.3; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 16384 lookups in 49.1 s wall, 601 ms per lookup
- agreement over 16384 lookups (era 0): found set equals the self-assigned custodians in 99.7% and the true r_c closest in 99.7%; 99.9% of custodians found are self-assigned, 99.9% are among the true r_c closest

### Sampling: honest-s1 (64 samplers × 2 segments, all at once; wall 11.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 9.76 / 10.83 / 11.07 | 865 | 145 | 61.6 | 0.00 | 0.06 | 0.00 | 99.9% |
| 1 | 64 / 64 | 4800 / 4800 | 9.83 / 10.78 / 11.13 | 864 | 142 | 61.1 | 0.00 | 0.06 | 0.00 | 99.9% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 21.6, median 76.0, mean 77.8, p90 113.2, max 162.0
- served / sampled per node: min 0.26, median 0.91, mean 0.94, p90 1.36, max 1.95; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 8980, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.31, median 0.93, mean 1.00, p90 1.41, max 2.11; 6.5% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 7852 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7852 | 0.08 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.16 / 0.17 / 0.18 | 97 | 143 | 60.9 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.15 / 0.16 / 0.17 | 96 | 137 | 58.4 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 1.7, median 10.5, mean 9.9, p90 16.1, max 17.2
- served / sampled per node: min 0.02, median 0.13, mean 0.12, p90 0.19, max 0.21; on the wire (encoded requests and responses) served / received over all samplers 0.130; groups served by the network 1104, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.05, median 0.19, mean 0.20, p90 0.36, max 0.38; 8.0% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 954 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 954 | 0.00 | 0.00 |


## Silent custodians: 16 of 64 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (48 samplers × 2 segments, all at once; wall 30.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 30 / 48 | 3575 / 3600 | 28.98 / 30.00 / 30.00 | 1882 | 160 | 121.9 | 61.42 | 61.17 | 0.00 | 51.3% |
| 1 | 38 / 48 | 3584 / 3600 | 27.52 / 30.00 / 30.00 | 1887 | 161 | 124.1 | 63.17 | 63.00 | 0.00 | 51.3% |

- KiB sampled per node (568 B per verified group): min 81.0, median 83.2, mean 82.7, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 26.1, median 97.6, mean 114.8, p90 190.8, max 387.2
- served / sampled per node: min 0.32, median 1.18, mean 1.39, p90 2.29, max 4.65; on the wire (encoded requests and responses) served / received over all samplers 1.478; groups served by the network 9931, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.34, median 1.23, mean 1.45, p90 2.39, max 4.79; 6.2% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 8603 sample requests answered, 1565 row extensions by FFT (46 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 5827 | 0.71 | 0.00 |
| ConnectionClosed | alive | true | true | 3 | 0.22 | 0.00 |
| Timeout | alive | false | true | 1036 | 2.08 | 0.00 |
| Timeout | alive | true | true | 4941 | 2.13 | 0.00 |


### Sampling: silent-s1-reconstructor (48 samplers × 2 segments, all at once; wall 12.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 48 / 48 | 3600 / 3600 | 10.18 / 11.51 / 12.55 | 2321 | 141 | 79.5 | 18.44 | 18.50 | 0.00 | 75.2% |
| 1 | 48 / 48 | 3600 / 3600 | 10.61 / 11.85 / 12.81 | 2313 | 142 | 81.3 | 19.56 | 19.56 | 0.00 | 74.5% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 27.7, median 71.6, mean 78.1, p90 131.5, max 191.4
- served / sampled per node: min 0.33, median 0.86, mean 0.94, p90 1.58, max 2.30; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 6755, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.37, median 0.93, mean 1.00, p90 1.65, max 2.43; 6.2% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 5893 sample requests answered, 15 row extensions by FFT (44 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 5893 | 0.03 | 0.00 |
| ConnectionClosed | alive | true | true | 1 | 0.04 | 0.00 |
| Timeout | alive | false | true | 265 | 2.00 | 0.00 |
| Timeout | alive | true | true | 1558 | 2.00 | 0.00 |


## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (64 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 64 | 1035 / 4800 | 30.12 / 30.27 / 30.45 | 1202 | 36 | 177.1 | 14.77 | 124.95 | 32.08 | 11.6% |

- KiB sampled per node (568 B per verified group): min 2.8, median 8.9, mean 9.0, p90 12.8, max 17.2
- KiB served per node (568 B per group served): min 0.0, median 13.3, mean 59.9, p90 204.7, max 530.8
- served / sampled per node: min 0.00, median 1.43, mean 7.89, p90 24.12, max 67.20; on the wire (encoded requests and responses) served / received over all samplers 6.271; groups served by the network 6913, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.50, mean 8.03, p90 24.12, max 67.40; 13.7% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 14097 sample requests answered, 773 row extensions by FFT (53 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 2053 | 0.01 | 0.00 |
| Answered | alive | n/a | true | 8338 | 0.18 | 0.00 |
| ConnectionClosed | alive | false | true | 1 | 0.00 | 0.00 |
| Timeout | alive | false | true | 148 | 2.11 | 0.00 |
| Timeout | alive | true | true | 796 | 2.07 | 0.00 |

- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (64 samplers × 1 segments, all at once; wall 30.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 64 | 2071 / 4800 | 30.18 / 30.79 / 30.94 | 1509 | 69 | 191.3 | 19.83 | 127.58 | 32.03 | 28.7% |

- KiB sampled per node (568 B per verified group): min 7.2, median 17.8, mean 17.9, p90 25.5, max 30.5
- KiB served per node (568 B per group served): min 2.8, median 18.9, mean 20.3, p90 32.2, max 58.8
- served / sampled per node: min 0.09, median 1.05, mean 1.21, p90 2.64, max 3.44; on the wire (encoded requests and responses) served / received over all samplers 1.261; groups served by the network 2344, by the writer as reconstructor (cumulative) 1
- (served to others + answered from own custody) / sampled per node: min 0.15, median 1.19, mean 1.35, p90 2.68, max 3.78; 13.8% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 10192 sample requests answered, 821 row extensions by FFT (44 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 1513 | 0.58 | 0.00 |
| Answered | alive | n/a | true | 9460 | 0.23 | 0.00 |
| Timeout | alive | false | false | 537 | 2.15 | 0.00 |
| Timeout | alive | false | true | 164 | 2.00 | 0.00 |
| Timeout | alive | true | true | 568 | 2.00 | 0.00 |


total run time 445 s
