# DAS test network: 32 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 10 threads, connection limit default (100)

network up in 5.1 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 0.8 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 0.3 s
- custody filled in 25 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 35 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 16, median 29, mean 32.0, p90 49, max 62 (expected 256 · S_e · r_c / n = 32.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 32.0, median 58.0, mean 64.0, p90 98.0, max 124.0
- custody MiB forwarded per node (replication): min 0.0, median 48.0, mean 48.0, p90 90.0, max 174.0; writer uploaded 512 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 8192 lookups in 11.1 s wall, 164 ms per lookup
- agreement over 8192 lookups (era 0): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (32 samplers × 2 segments, all at once; wall 0.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 0.65 / 0.65 / 0.66 | 90 | 1 | 57.1 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 32 / 32 | 2400 / 2400 | 0.64 / 0.65 / 0.66 | 88 | 1 | 57.1 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (568 B per group served): min 66.4, median 137.4, mean 152.6, p90 253.8, max 341.1
- served / sampled per node: min 0.38, median 0.79, mean 0.87, p90 1.45, max 1.95; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4194, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.45, median 0.95, mean 1.00, p90 1.61, max 2.20; 12.6% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3654 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 3654 | 0.03 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 0.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.01 / 0.02 / 0.09 | 0 | 1 | 58.1 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.00 / 0.03 / 0.07 | 0 | 1 | 57.9 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (568 B per group served): min 19.8, median 29.1, mean 33.3, p90 47.7, max 60.5
- served / sampled per node: min 0.11, median 0.17, mean 0.19, p90 0.27, max 0.35; on the wire (encoded requests and responses) served / received over all samplers 0.214; groups served by the network 1069, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.16, median 0.29, mean 0.30, p90 0.42, max 0.54; 10.9% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 928 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 928 | 0.00 | 0.00 |


## Silent custodians: 8 of 32 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (24 samplers × 2 segments, all at once; wall 23.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 19.83 / 22.35 / 23.35 | 71 | 1 | 104.1 | 47.54 | 47.54 | 0.00 | 52.7% |
| 1 | 24 / 24 | 1800 / 1800 | 20.30 / 21.98 / 23.17 | 73 | 1 | 105.4 | 47.83 | 47.83 | 0.00 | 54.1% |

- KiB sampled per node (568 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (568 B per group served): min 73.3, median 144.3, mean 215.0, p90 505.2, max 580.9
- served / sampled per node: min 0.42, median 0.83, mean 1.23, p90 2.89, max 3.33; on the wire (encoded requests and responses) served / received over all samplers 1.406; groups served by the network 4433, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.95, mean 1.36, p90 3.13, max 3.49; 12.4% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 3862 sample requests answered, 1445 row extensions by FFT (40 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 2738 | 0.74 | 0.16 |
| Timeout | alive | true | true | 2289 | 2.03 | 0.22 |


### Sampling: silent-s1-reconstructor (24 samplers × 2 segments, all at once; wall 10.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 24 / 24 | 1800 / 1800 | 6.23 / 8.28 / 10.19 | 73 | 1 | 73.9 | 16.83 | 16.83 | 0.00 | 74.5% |
| 1 | 24 / 24 | 1800 / 1800 | 6.81 / 8.19 / 8.23 | 78 | 1 | 73.7 | 17.54 | 17.54 | 0.00 | 73.9% |

- KiB sampled per node (568 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (568 B per group served): min 86.1, median 136.2, mean 153.1, p90 249.1, max 267.7
- served / sampled per node: min 0.49, median 0.78, mean 0.88, p90 1.43, max 1.53; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 3157, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.55, median 0.89, mean 1.00, p90 1.57, max 1.79; 12.3% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 2717 sample requests answered, 110 row extensions by FFT (38 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 2717 | 0.10 | 0.07 |
| ConnectionClosed | alive | true | true | 2 | 0.02 | 0.00 |
| Timeout | alive | true | true | 823 | 2.00 | 0.09 |


## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (32 samplers × 1 segments, all at once; wall 31.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 32 | 410 / 2400 | 30.68 / 31.00 / 31.12 | 56 | 0 | 165.0 | 9.19 | 118.12 | 32.00 | 8.0% |

- KiB sampled per node (568 B per verified group): min 5.8, median 15.1, mean 14.9, p90 21.0, max 23.3
- KiB served per node (568 B per group served): min 2.3, median 12.8, mean 90.2, p90 309.6, max 603.0
- served / sampled per node: min 0.14, median 0.90, mean 7.75, p90 24.08, max 64.75; on the wire (encoded requests and responses) served / received over all samplers 8.116; groups served by the network 2480, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.36, median 1.40, mean 8.14, p90 24.38, max 65.62; 38.0% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 6103 sample requests answered, 663 row extensions by FFT (38 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 1024 | 0.00 | 0.00 |
| Answered | alive | n/a | true | 3961 | 0.13 | 0.00 |
| Timeout | alive | true | true | 294 | 2.00 | 0.00 |

- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (32 samplers × 1 segments, all at once; wall 30.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 32 | 1187 / 2400 | 30.32 / 30.77 / 30.82 | 29 | 1 | 187.9 | 12.09 | 123.44 | 32.03 | 38.4% |

- KiB sampled per node (568 B per verified group): min 26.8, median 43.1, mean 43.2, p90 53.5, max 61.7
- KiB served per node (568 B per group served): min 11.6, median 27.9, mean 37.7, p90 78.0, max 101.3
- served / sampled per node: min 0.22, median 0.74, mean 0.95, p90 1.65, max 3.46; on the wire (encoded requests and responses) served / received over all samplers 1.120; groups served by the network 1036, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.35, median 0.90, mean 1.19, p90 2.09, max 3.96; 23.3% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4989 sample requests answered, 772 row extensions by FFT (39 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 795 | 0.53 | 0.00 |
| Answered | alive | n/a | true | 4832 | 0.22 | 0.00 |
| Timeout | alive | false | false | 230 | 2.11 | 0.00 |
| Timeout | alive | true | true | 157 | 2.00 | 0.00 |


## Inconsistent writer (quiet): segment 1002, parity row 3 replaced by unrelated data; all 256 rows pushed
- push: 256 rows in 3.6 s; holders of row 3 that rejected it and made a proof: 1
- first proof made 279 ms after the push started; nodes holding a valid proof: 32 of 32; after the push started: median 3233 ms, 90th percentile 6938 ms, last 8030 ms; last node 7751 ms after the first proof
- proofs sent 181, received 194, accepted 31, invalid 0; verification 38 ms per accepted proof; 191323516 proof bytes on the wire

## Inconsistent writer (loaded): segment 1003, parity row 3 replaced by unrelated data; all 256 rows pushed, while every node samples the honest segments

### Sampling: loaded-load (32 samplers × 2 segments, all at once; wall 16.2 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 7.82 / 13.80 / 16.06 | 66 | 1 | 73.6 | 15.88 | 15.88 | 0.00 | 81.2% |
| 1 | 32 / 32 | 2400 / 2400 | 7.53 / 12.63 / 14.70 | 73 | 1 | 74.0 | 16.44 | 16.44 | 0.00 | 80.7% |

- KiB sampled per node (568 B per verified group): min 174.6, median 174.6, mean 174.6, p90 174.6, max 174.6
- KiB served per node (568 B per group served): min 83.8, median 149.0, mean 171.2, p90 217.7, max 463.3
- served / sampled per node: min 0.48, median 0.85, mean 0.98, p90 1.25, max 2.65; on the wire (encoded requests and responses) served / received over all samplers 1.123; groups served by the network 4706, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.55, median 0.99, mean 1.11, p90 1.41, max 2.85; 12.7% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 4147 sample requests answered, 92 row extensions by FFT (70 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 3689 | 0.22 | 0.11 |
| PermitTimeout | alive | true | true | 154 | 2.00 | 2.00 |
| Timeout | alive | true | true | 880 | 2.01 | 0.14 |

- push: 256 rows in 0.8 s; holders of row 3 that rejected it and made a proof: 1
- first proof made 595 ms after the push started; nodes holding a valid proof: 32 of 32; after the push started: median 6265 ms, 90th percentile 10130 ms, last 10802 ms; last node 10208 ms after the first proof
- proofs sent 876, received 872, accepted 31, invalid 0; verification 45 ms per accepted proof; 925963536 proof bytes on the wire

### Handover: handover-s2 (era 1, S_e = 2, samplers ask the previous custodians: true)

- topics custodied per node: min 33, median 62, mean 64.0, p90 85, max 100; lookups of all 512 topics by every node: 23.0 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 876 to be pulled, 148 already held by a custodian of both eras

### Sampling: handover-s2-during (32 samplers × 1 segments, all at once; wall 9.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 9.13 / 9.91 / 9.93 | 17 | 1 | 229.7 | 6.81 | 129.50 | 0.00 | 15.4% |

- KiB sampled per node (568 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (568 B per group served): min 37.2, median 65.2, mean 80.8, p90 137.4, max 213.0
- served / sampled per node: min 0.43, median 0.75, mean 0.93, p90 1.57, max 2.44; on the wire (encoded requests and responses) served / received over all samplers 1.054; groups served by the network 2220, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 0.91, mean 1.05, p90 1.75, max 2.71; 12.3% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 7349 sample requests answered, 10 row extensions by FFT (43 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7131 | 0.06 | 0.00 |
| Timeout | alive | true | true | 218 | 2.00 | 0.00 |

- custody: 1401 sample requests went to custodians of the previous era; samplers lacked 876 rows they custody at the start and pulled 0 while sampling
- handover: 876 rows pulled (876 from custodians of the previous era), 0 of 876 missing at the start still missing at the end, 0 fetch attempts without the row, 0 rejected; 876 row checks (32 ms each, wall incl. queueing); 876 MiB received; all pulls done in 10.8 s
- refill per row (time after the era change): first new custodian holds it median 3.0 / p90 8.1 / max 10.1 s; all new custodians hold it median 6.0 / p90 9.6 / max 10.1 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 32 of 32 node-segments, done after median 5.4 / p90 5.4 / max 6.0 s; 0 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 32 of 32 node-segments available (0 false alarms); 7349 requests, 218 failed, 1401 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 876 of 1900 rows held were dropped by nodes that no longer custody them
- agreement over 16384 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (32 samplers × 1 segments, all at once; wall 0.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 0.25 / 0.25 / 0.25 | 42 | 1 | 57.2 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (568 B per group served): min 39.6, median 71.0, mean 76.8, p90 112.9, max 126.9
- served / sampled per node: min 0.45, median 0.81, mean 0.88, p90 1.29, max 1.45; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2110, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.55, median 0.93, mean 1.00, p90 1.48, max 1.63; 12.1% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 1831 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 1831 | 0.01 | 0.00 |


### Handover: handover-s4 (era 2, S_e = 4, samplers ask the previous custodians: true)

- topics custodied per node: min 80, median 122, mean 128.0, p90 191, max 230; lookups of all 1024 topics by every node: 43.8 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 910 to be pulled, 114 already held by a custodian of both eras

### Sampling: handover-s4-during (32 samplers × 1 segments, all at once; wall 10.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 9.69 / 10.68 / 10.69 | 170 | 1 | 235.0 | 0.00 | 135.25 | 0.00 | 11.3% |

- KiB sampled per node (568 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (568 B per group served): min 34.9, median 76.8, mean 75.3, p90 103.6, max 110.6
- served / sampled per node: min 0.40, median 0.88, mean 0.86, p90 1.19, max 1.27; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2069, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.53, median 0.99, mean 1.00, p90 1.37, max 1.47; 13.8% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 7520 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 7520 | 0.02 | 0.00 |

- custody: 1398 sample requests went to custodians of the previous era; samplers lacked 910 rows they custody at the start and pulled 0 while sampling
- handover: 910 rows pulled (910 from custodians of the previous era), 0 of 910 missing at the start still missing at the end, 0 fetch attempts without the row, 0 rejected; 910 row checks (34 ms each, wall incl. queueing); 910 MiB received; all pulls done in 11.6 s
- refill per row (time after the era change): first new custodian holds it median 3.5 / p90 8.1 / max 10.6 s; all new custodians hold it median 6.5 / p90 10.1 / max 11.1 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 32 of 32 node-segments, done after median 0.7 / p90 0.7 / max 0.7 s; 0 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 32 of 32 node-segments available (0 false alarms); 7520 requests, 0 failed, 1398 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 910 of 1934 rows held were dropped by nodes that no longer custody them
- agreement over 32768 lookups (era 2): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (32 samplers × 1 segments, all at once; wall 0.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 32 / 32 | 2400 / 2400 | 0.32 / 0.32 / 0.33 | 38 | 1 | 56.9 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 87.3, median 87.3, mean 87.3, p90 87.3, max 87.3
- KiB served per node (568 B per group served): min 18.6, median 78.0, mean 74.9, p90 108.3, max 119.9
- served / sampled per node: min 0.21, median 0.89, mean 0.86, p90 1.24, max 1.37; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 2060, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.28, median 1.04, mean 1.00, p90 1.40, max 1.52; 14.2% of a node's samples fall on rows it custodies itself (r_c / n = 12.5%)
- servers: 1821 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 1821 | 0.02 | 0.00 |


total run time 263 s
