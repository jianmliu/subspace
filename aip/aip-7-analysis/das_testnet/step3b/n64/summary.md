# DAS test network: 64 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 128

network up in 14.9 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 5.2 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 257 offers, offers sent in 3.4 s
- custody filled in 261 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 378 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 6, median 16, mean 16.0, p90 27, max 40 (expected 256 · S_e · r_c / n = 16.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 14.3, median 38.0, mean 38.0, p90 64.1, max 95.0
- custody MiB forwarded per node (replication): min 0.0, median 21.4, mean 28.5, p90 57.0, max 114.0; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 16384 lookups in 52.5 s wall, 673 ms per lookup
- agreement over 16384 lookups (era 0): found set equals the self-assigned custodians in 99.8% and the true r_c closest in 99.8%; 99.9% of custodians found are self-assigned, 99.9% are among the true r_c closest

### Sampling: honest-s1 (64 samplers × 2 segments, all at once; wall 11.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 10.88 / 11.01 / 11.02 | 2233 | 141 | 61.8 | 0.00 | 0.03 | 0.00 | 99.9% |
| 1 | 64 / 64 | 4800 / 4800 | 10.82 / 11.00 / 11.02 | 2233 | 143 | 60.3 | 0.00 | 0.05 | 0.00 | 99.9% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 22.7, median 74.3, mean 77.8, p90 129.2, max 175.8
- served / sampled per node: min 0.27, median 0.89, mean 0.94, p90 1.55, max 2.11; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 8982, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.29, median 0.96, mean 1.00, p90 1.66, max 2.27; 6.4% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 7816 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7816 | 0.11 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.17 / 0.19 / 0.19 | 100 | 152 | 60.5 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.17 / 0.17 / 0.17 | 100 | 145 | 59.8 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 5.0, median 12.2, mean 10.3, p90 13.9, max 14.4
- served / sampled per node: min 0.06, median 0.15, mean 0.12, p90 0.17, max 0.17; on the wire (encoded requests and responses) served / received over all samplers 0.133; groups served by the network 1109, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.07, median 0.23, mean 0.20, p90 0.25, max 0.31; 7.6% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 962 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 962 | 0.00 | 0.00 |


## Silent custodians: 16 of 64 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (48 samplers × 2 segments, all at once; wall 31.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 47 / 48 | 3599 / 3600 | 25.67 / 28.23 / 30.00 | 781 | 154 | 122.1 | 60.92 | 60.92 | 0.00 | 52.6% |
| 1 | 45 / 48 | 3596 / 3600 | 26.20 / 29.51 / 30.00 | 794 | 158 | 122.0 | 61.10 | 61.10 | 0.00 | 51.4% |

- KiB sampled per node (568 B per verified group): min 82.1, median 83.2, mean 83.1, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 20.5, median 71.6, mean 111.5, p90 310.6, max 459.8
- served / sampled per node: min 0.25, median 0.86, mean 1.34, p90 3.73, max 5.53; on the wire (encoded requests and responses) served / received over all samplers 1.426; groups served by the network 9647, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.27, median 0.93, mean 1.40, p90 3.79, max 5.63; 6.0% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 8374 sample requests answered, 1527 row extensions by FFT (43 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 5858 | 0.62 | 0.00 |
| ConnectionClosed | alive | true | true | 1 | 0.33 | 0.00 |
| Timeout | alive | false | true | 1015 | 2.03 | 0.00 |
| Timeout | alive | true | true | 4841 | 2.10 | 0.00 |


### Sampling: silent-s1-reconstructor (48 samplers × 2 segments, all at once; wall 15.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 48 / 48 | 3600 / 3600 | 11.75 / 13.74 / 15.32 | 2456 | 142 | 84.8 | 23.40 | 23.44 | 0.00 | 73.0% |
| 1 | 48 / 48 | 3600 / 3600 | 11.08 / 12.88 / 14.80 | 2440 | 143 | 82.5 | 21.38 | 21.46 | 0.00 | 74.6% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 21.6, median 63.2, mean 78.0, p90 117.6, max 334.5
- served / sampled per node: min 0.26, median 0.76, mean 0.94, p90 1.41, max 4.02; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 6754, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.27, median 0.81, mean 1.00, p90 1.53, max 4.15; 6.2% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 5877 sample requests answered, 23 row extensions by FFT (45 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 5877 | 0.03 | 0.00 |
| Timeout | alive | false | true | 196 | 2.00 | 0.00 |
| Timeout | alive | true | true | 1953 | 2.00 | 0.00 |


## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (64 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 64 | 1046 / 4800 | 30.04 / 30.21 / 30.32 | 955 | 36 | 179.6 | 18.78 | 127.02 | 32.14 | 10.9% |

- KiB sampled per node (568 B per verified group): min 1.1, median 8.9, mean 9.1, p90 13.3, max 17.2
- KiB served per node (568 B per group served): min 0.0, median 12.8, mean 66.5, p90 330.0, max 487.6
- served / sampled per node: min 0.00, median 1.24, mean 9.50, p90 35.05, max 102.38; on the wire (encoded requests and responses) served / received over all samplers 6.731; groups served by the network 7673, by the writer as reconstructor (cumulative) 6
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.40, mean 9.61, p90 35.25, max 102.50; 11.1% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 14734 sample requests answered, 782 row extensions by FFT (53 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 2057 | 0.01 | 0.00 |
| Answered | alive | n/a | true | 8233 | 0.17 | 0.00 |
| ConnectionClosed | alive | false | true | 1 | 0.26 | 0.00 |
| ConnectionClosed | alive | true | true | 2 | 0.02 | 0.00 |
| Timeout | alive | false | true | 169 | 2.19 | 0.00 |
| Timeout | alive | true | true | 1030 | 2.18 | 0.00 |

- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (64 samplers × 1 segments, all at once; wall 30.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 64 | 1983 / 4800 | 30.22 / 30.68 / 30.81 | 1538 | 67 | 192.3 | 21.70 | 129.34 | 32.12 | 27.0% |

- KiB sampled per node (568 B per verified group): min 6.1, median 16.6, mean 17.2, p90 25.0, max 31.1
- KiB served per node (568 B per group served): min 1.7, median 15.5, mean 20.5, p90 46.6, max 64.9
- served / sampled per node: min 0.09, median 1.00, mean 1.25, p90 2.59, max 5.09; on the wire (encoded requests and responses) served / received over all samplers 1.331; groups served by the network 2360, by the writer as reconstructor (cumulative) 9
- (served to others + answered from own custody) / sampled per node: min 0.12, median 1.14, mean 1.40, p90 2.86, max 5.48; 14.7% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 10251 sample requests answered, 808 row extensions by FFT (45 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 1527 | 0.62 | 0.00 |
| Answered | alive | n/a | true | 9391 | 0.22 | 0.00 |
| Timeout | alive | false | false | 529 | 2.14 | 0.00 |
| Timeout | alive | false | true | 164 | 2.00 | 0.00 |
| Timeout | alive | true | true | 696 | 2.00 | 0.00 |


total run time 453 s
