# DAS test network: 32 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 10 threads, connection limit default (100)

network up in 5.0 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 0.7 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 0.3 s
- custody filled in 25 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 34 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 16, median 29, mean 32.0, p90 51, max 57 (expected 256 · S_e · r_c / n = 32.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 32.0, median 58.0, mean 64.0, p90 102.0, max 114.0
- custody MiB forwarded per node (replication): min 6.0, median 36.0, mean 48.0, p90 102.0, max 162.0; writer uploaded 512 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 8192 lookups in 11.5 s wall, 165 ms per lookup
- agreement over 8192 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (32 samplers × 2 segments, all at once; wall 1.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 1.26 / 1.26 / 1.26 | 27 | 1 | 56.2 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 1.26 / 1.26 / 1.26 | 25 | 1 | 56.7 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (1,192 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (1,192 B per group served): min 76.8, median 133.9, mean 151.8, p90 249.1, max 293.3
- served / sampled per node: min 0.44, median 0.77, mean 0.87, p90 1.43, max 1.68; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4174, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.51, median 0.89, mean 1.00, p90 1.69, max 1.93; 13.0% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3612 sample requests answered, 0 record trees built (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 3612 | 0.02 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 0.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.02 / 0.04 / 0.09 | 0 | 1 | 55.1 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.01 / 0.05 / 0.08 | 0 | 1 | 57.8 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (1,192 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (1,192 B per group served): min 22.1, median 43.1, mean 40.0, p90 48.9, max 52.4
- served / sampled per node: min 0.13, median 0.25, mean 0.23, p90 0.28, max 0.30; on the wire (encoded requests and responses) served / received over all samplers 0.261; groups served by the network 1054, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.21, median 0.37, mean 0.35, p90 0.41, max 0.44; 12.2% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 903 sample requests answered, 0 record trees built (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 903 | 0.00 | 0.00 |


## Silent custodians: 8 of 32 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (24 samplers × 2 segments, all at once; wall 24.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 19.44 / 21.54 / 24.16 | 19 | 1 | 104.8 | 47.92 | 47.92 | 0.00 | 56.4% |
| 1 | 24 / 24 | 1800 / 1800 | 19.62 / 21.14 / 24.21 | 22 | 1 | 104.4 | 47.54 | 47.54 | 0.00 | 56.7% |

- KiB sampled per node (1,192 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (1,192 B per group served): min 58.2, median 128.0, mean 196.5, p90 427.2, max 540.1
- served / sampled per node: min 0.33, median 0.73, mean 1.13, p90 2.45, max 3.09; on the wire (encoded requests and responses) served / received over all samplers 1.280; groups served by the network 4051, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.38, median 0.86, mean 1.25, p90 2.65, max 3.35; 12.1% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3503 sample requests answered, 1331 record trees built (37 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 2729 | 0.53 | 0.14 |
| Timeout | alive | true | true | 2291 | 2.05 | 0.21 |


### Sampling: silent-s1-reconstructor (24 samplers × 2 segments, all at once; wall 10.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 8.17 / 10.11 / 10.20 | 60 | 1 | 77.0 | 20.38 | 20.38 | 0.00 | 71.1% |
| 1 | 24 / 24 | 1800 / 1800 | 8.23 / 10.10 / 10.30 | 62 | 1 | 78.5 | 21.71 | 21.71 | 0.00 | 69.3% |

- KiB sampled per node (1,192 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (1,192 B per group served): min 64.0, median 110.6, mean 152.1, p90 274.7, max 373.7
- served / sampled per node: min 0.37, median 0.63, mean 0.87, p90 1.57, max 2.14; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3135, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.45, median 0.73, mean 1.00, p90 1.78, max 2.33; 12.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2723 sample requests answered, 133 record trees built (39 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 2723 | 0.11 | 0.08 |
| DialFailure | alive | true | true | 2 | 0.03 | 0.00 |
| Timeout | alive | true | true | 1008 | 2.00 | 0.09 |


## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (32 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 32 | 362 / 2400 | 30.61 / 30.96 / 31.07 | 30 | 0 | 165.2 | 10.94 | 118.91 | 32.09 | 6.8% |

- KiB sampled per node (1,192 B per verified group): min 4.7, median 12.8, mean 13.2, p90 19.8, max 21.0
- KiB served per node (1,192 B per group served): min 0.0, median 10.5, mean 108.1, p90 420.2, max 693.8
- served / sampled per node: min 0.00, median 1.00, mean 9.64, p90 35.06, max 72.75; on the wire (encoded requests and responses) served / received over all samplers 10.717; groups served by the network 2972, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.25, median 1.40, mean 10.03, p90 35.76, max 73.62; 37.8% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 6593 sample requests answered, 710 record trees built (38 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 1028 | 0.00 | 0.00 |
| Answered | alive | n/a | true | 3907 | 0.09 | 0.00 |
| DialFailure | alive | true | true | 1 | 0.02 | 0.00 |
| Timeout | alive | true | true | 349 | 2.00 | 0.00 |

- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (32 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 32 | 1098 / 2400 | 30.47 / 31.01 / 31.10 | 30 | 0 | 184.9 | 11.31 | 123.88 | 32.06 | 31.6% |

- KiB sampled per node (1,192 B per verified group): min 12.8, median 40.7, mean 39.9, p90 50.1, max 65.2
- KiB served per node (1,192 B per group served): min 10.5, median 26.8, mean 33.6, p90 61.7, max 82.6
- served / sampled per node: min 0.26, median 0.71, mean 0.88, p90 1.82, max 2.00; on the wire (encoded requests and responses) served / received over all samplers 1.146; groups served by the network 923, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.43, median 0.98, mean 1.18, p90 2.29, max 2.55; 28.1% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4891 sample requests answered, 750 record trees built (36 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 824 | 0.37 | 0.00 |
| Answered | alive | n/a | true | 4731 | 0.22 | 0.00 |
| Timeout | alive | false | false | 202 | 2.01 | 0.00 |
| Timeout | alive | true | true | 160 | 2.00 | 0.00 |


## Inconsistent writer (quiet): segment 1002, parity row 3 replaced by unrelated data; all 256 rows pushed
- push: 256 rows in 2.2 s; holders of row 3 that rejected it and made a proof: 1
- first proof made 118 ms after the push started; nodes holding a valid proof: 32 of 32; after the push started: median 3126 ms, 90th percentile 4809 ms, last 4915 ms; last node 4797 ms after the first proof
- offers sent 263; proofs sent 26, received 31, accepted 31, invalid 0; verification 38 ms per accepted proof; 27482936 proof bytes on the wire

## Inconsistent writer (loaded): segment 1003, parity row 3 replaced by unrelated data; all 256 rows pushed, while every node samples the honest segments

### Sampling: loaded-load (32 samplers × 2 segments, all at once; wall 16.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 15.11 / 16.53 / 16.72 | 112 | 1 | 86.7 | 29.12 | 29.12 | 0.00 | 71.1% |
| 1 | 32 / 32 | 2400 / 2400 | 15.04 / 15.54 / 16.60 | 98 | 1 | 85.2 | 28.41 | 28.41 | 0.00 | 71.4% |

- KiB sampled per node (1,192 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (1,192 B per group served): min 93.1, median 211.9, mean 229.6, p90 456.3, max 523.8
- served / sampled per node: min 0.53, median 1.21, mean 1.31, p90 2.61, max 3.00; on the wire (encoded requests and responses) served / received over all samplers 1.495; groups served by the network 6312, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.61, median 1.32, mean 1.44, p90 2.82, max 3.22; 12.1% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 5468 sample requests answered, 69 record trees built (51 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 3660 | 0.30 | 0.17 |
| PermitTimeout | alive | true | true | 33 | 2.00 | 2.00 |
| Timeout | alive | true | true | 1808 | 2.01 | 0.31 |

- push: 256 rows in 1.2 s; holders of row 3 that rejected it and made a proof: 1
- first proof made 488 ms after the push started; nodes holding a valid proof: 32 of 32; after the push started: median 6566 ms, 90th percentile 9895 ms, last 11311 ms; last node 10824 ms after the first proof
- offers sent 956; proofs sent 32, received 31, accepted 31, invalid 0; verification 42 ms per accepted proof; 33825152 proof bytes on the wire

### Handover: handover-s2 (era 1, S_e = 2, samplers ask the previous custodians: true)

- topics custodied per node: min 27, median 55, mean 64.0, p90 116, max 135; lookups of all 512 topics by every node: 26.5 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 870 to be pulled, 154 already held by a custodian of both eras

### Sampling: handover-s2-during (32 samplers × 1 segments, all at once; wall 11.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 8.99 / 11.22 / 11.47 | 39 | 1 | 241.9 | 10.62 | 137.09 | 0.00 | 13.1% |

- KiB sampled per node (1,192 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (1,192 B per group served): min 23.3, median 71.0, mean 80.0, p90 142.0, max 157.1
- served / sampled per node: min 0.27, median 0.81, mean 0.92, p90 1.63, max 1.80; on the wire (encoded requests and responses) served / received over all samplers 1.050; groups served by the network 2199, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.35, median 0.91, mean 1.04, p90 1.85, max 2.01; 12.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 7742 sample requests answered, 10 record trees built (56 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7402 | 0.05 | 0.00 |
| Timeout | alive | true | true | 340 | 2.00 | 0.00 |

- custody: 1528 sample requests went to custodians of the previous era; samplers lacked 870 rows they custody at the start and pulled 334 while sampling
- handover: 870 rows pulled (870 from custodians of the previous era), 0 of 870 missing at the start still missing at the end, 0 fetch attempts without the row, 0 rejected; 870 row checks (38 ms each, wall incl. queueing); 870 MiB received; all pulls done in 12.5 s
- refill per row (time after the era change): first new custodian holds it median 4.0 / p90 9.6 / max 11.1 s; all new custodians hold it median 6.5 / p90 10.6 / max 11.6 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 32 of 32 node-segments, done after median 5.6 / p90 5.9 / max 6.7 s; 0 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 32 of 32 node-segments available (0 false alarms); 7742 requests, 340 failed, 1528 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 870 of 1894 rows held were dropped by nodes that no longer custody them
- agreement over 16384 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (32 samplers × 1 segments, all at once; wall 0.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 0.37 / 0.37 / 0.37 | 116 | 1 | 58.4 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (1,192 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (1,192 B per group served): min 39.6, median 68.7, mean 77.4, p90 149.0, max 178.1
- served / sampled per node: min 0.45, median 0.79, mean 0.89, p90 1.71, max 2.04; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2127, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.57, median 0.87, mean 1.00, p90 1.88, max 2.31; 11.4% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 1870 sample requests answered, 0 record trees built (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 1870 | 0.02 | 0.00 |


### Handover: handover-s4 (era 2, S_e = 4, samplers ask the previous custodians: true)

- topics custodied per node: min 68, median 127, mean 128.0, p90 192, max 228; lookups of all 1024 topics by every node: 49.7 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 903 to be pulled, 121 already held by a custodian of both eras

### Sampling: handover-s4-during (32 samplers × 1 segments, all at once; wall 9.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 8.20 / 9.36 / 9.45 | 17 | 1 | 246.4 | 0.00 | 140.84 | 0.00 | 12.9% |

- KiB sampled per node (1,192 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (1,192 B per group served): min 30.3, median 65.2, mean 76.4, p90 140.9, max 158.3
- served / sampled per node: min 0.35, median 0.75, mean 0.88, p90 1.61, max 1.81; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2100, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.43, median 0.83, mean 1.00, p90 1.87, max 2.19; 12.5% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 7884 sample requests answered, 0 record trees built (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7884 | 0.02 | 0.00 |

- custody: 1542 sample requests went to custodians of the previous era; samplers lacked 903 rows they custody at the start and pulled 114 while sampling
- handover: 903 rows pulled (903 from custodians of the previous era), 0 of 903 missing at the start still missing at the end, 1 fetch attempts without the row, 0 rejected; 903 row checks (30 ms each, wall incl. queueing); 903 MiB received; all pulls done in 10.4 s
- refill per row (time after the era change): first new custodian holds it median 4.0 / p90 8.1 / max 9.6 s; all new custodians hold it median 5.5 / p90 9.1 / max 9.6 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 32 of 32 node-segments, done after median 0.7 / p90 0.8 / max 0.8 s; 0 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 32 of 32 node-segments available (0 false alarms); 7884 requests, 0 failed, 1542 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 903 of 1927 rows held were dropped by nodes that no longer custody them
- agreement over 32768 lookups (era 2): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (32 samplers × 1 segments, all at once; wall 0.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 0.24 / 0.24 / 0.24 | 38 | 1 | 57.5 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (1,192 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (1,192 B per group served): min 44.2, median 66.4, mean 76.2, p90 111.8, max 153.7
- served / sampled per node: min 0.51, median 0.76, mean 0.87, p90 1.28, max 1.76; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2095, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.60, median 0.88, mean 1.00, p90 1.52, max 1.97; 12.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 1840 sample requests answered, 0 record trees built (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 1840 | 0.02 | 0.00 |


total run time 276 s
