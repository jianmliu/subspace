# DAS test network: 64 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 128

network up in 17.5 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 4.8 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 257 offers, offers sent in 3.2 s
- custody filled in 253 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 367 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 8, median 16, mean 16.0, p90 21, max 30 (expected 256 · S_e · r_c / n = 16.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 19.0, median 38.0, mean 38.0, p90 49.9, max 71.3
- custody MiB forwarded per node (replication): min 0.0, median 28.5, mean 28.5, p90 57.0, max 78.4; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 16384 lookups in 52.3 s wall, 756 ms per lookup
- agreement over 16384 lookups (era 0): found set equals the self-assigned custodians in 99.9% and the true r_c closest in 99.9%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s1 (64 samplers × 2 segments, all at once; wall 10.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 10.62 / 10.76 / 10.77 | 2968 | 139 | 60.9 | 0.00 | 0.02 | 0.00 | 100.0% |
| 1 | 64 / 64 | 4800 / 4800 | 10.63 / 10.77 / 10.80 | 2993 | 139 | 61.1 | 0.00 | 0.02 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 38.3, median 80.4, mean 78.0, p90 97.6, max 148.7
- served / sampled per node: min 0.46, median 0.97, mean 0.94, p90 1.17, max 1.79; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 8996, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.49, median 1.03, mean 1.00, p90 1.27, max 1.87; 6.3% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 7811 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 2.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.16 / 0.17 / 0.17 | 97 | 141 | 62.4 | 0.00 | 0.00 | 0.00 | 100.0% |
| 1 | 8 / 8 | 600 / 600 | 0.16 / 0.16 / 0.17 | 99 | 132 | 60.1 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 3.3, median 8.9, mean 9.2, p90 13.3, max 16.1
- served / sampled per node: min 0.04, median 0.11, mean 0.11, p90 0.16, max 0.19; on the wire (encoded requests and responses) served / received over all samplers 0.117; groups served by the network 1141, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.07, median 0.17, mean 0.16, p90 0.20, max 0.23; 4.9% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 980 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 16 of 64 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (48 samplers × 2 segments, all at once; wall 30.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 48 / 48 | 3600 / 3600 | 25.58 / 27.44 / 29.71 | 1317 | 153 | 121.6 | 59.73 | 59.73 | 0.00 | 49.4% |
| 1 | 48 / 48 | 3600 / 3600 | 25.43 / 27.41 / 29.70 | 1329 | 150 | 120.4 | 58.96 | 58.98 | 0.00 | 50.1% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 33.3, median 108.2, mean 116.2, p90 186.9, max 287.3
- served / sampled per node: min 0.40, median 1.30, mean 1.40, p90 2.25, max 3.45; on the wire (encoded requests and responses) served / received over all samplers 1.487; groups served by the network 10054, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.43, median 1.39, mean 1.46, p90 2.33, max 3.57; 6.1% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 8800 sample requests answered, 1566 row extensions by FFT (42 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (48 samplers × 2 segments, all at once; wall 15.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 48 / 48 | 3600 / 3600 | 11.04 / 12.76 / 13.49 | 2270 | 135 | 80.6 | 20.56 | 20.56 | 0.00 | 74.2% |
| 1 | 48 / 48 | 3600 / 3600 | 11.35 / 12.97 / 15.11 | 2295 | 135 | 81.3 | 20.44 | 20.50 | 0.00 | 74.6% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 23.9, median 72.1, mean 77.8, p90 125.4, max 158.6
- served / sampled per node: min 0.29, median 0.87, mean 0.93, p90 1.51, max 1.91; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 6731, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.33, median 0.95, mean 1.00, p90 1.56, max 1.99; 6.5% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 5806 sample requests answered, 19 row extensions by FFT (42 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (64 samplers × 1 segments, all at once; wall 31.0 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 64 | 1014 / 4800 | 30.34 / 30.74 / 30.87 | 1080 | 33 | 177.1 | 17.34 | 125.09 | 32.14 | 11.1% |

- KiB sampled per node (568 B per verified group): min 1.1, median 8.9, mean 8.8, p90 12.8, max 15.5
- KiB served per node (568 B per group served): min 0.0, median 13.9, mean 57.6, p90 206.3, max 292.9
- served / sampled per node: min 0.00, median 1.86, mean 7.70, p90 25.05, max 64.86; on the wire (encoded requests and responses) served / received over all samplers 6.091; groups served by the network 6651, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.09, median 2.00, mean 7.85, p90 25.16, max 65.43; 12.5% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 13856 sample requests answered, 777 row extensions by FFT (53 ms each, wall incl. queueing)
- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (64 samplers × 1 segments, all at once; wall 30.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 64 | 2042 / 4800 | 30.30 / 30.77 / 30.88 | 1465 | 64 | 189.5 | 21.72 | 126.89 | 31.80 | 27.0% |

- KiB sampled per node (568 B per verified group): min 6.7, median 17.2, mean 17.7, p90 23.9, max 38.8
- KiB served per node (568 B per group served): min 2.2, median 17.8, mean 20.2, p90 35.5, max 53.2
- served / sampled per node: min 0.21, median 1.00, mean 1.22, p90 2.19, max 3.42; on the wire (encoded requests and responses) served / received over all samplers 1.289; groups served by the network 2334, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.31, median 1.19, mean 1.38, p90 2.44, max 3.89; 14.9% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 10094 sample requests answered, 844 row extensions by FFT (46 ms each, wall incl. queueing)

### Handover: handover-s2 (era 1, S_e = 2, samplers ask the previous custodians: true)

- topics custodied per node: min 10, median 32, mean 32.0, p90 42, max 50; lookups of all 512 topics by every node: 104.3 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 948 to be pulled, 76 already held by a custodian of both eras

### Sampling: handover-s2-during (64 samplers × 1 segments, all at once; wall 128.1 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 60 / 64 | 4800 / 4800 | 109.00 / 126.06 / 128.10 | 3339 | 172 | 275.8 | 15.67 | 161.83 | 0.00 | 7.3% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 14.4, median 37.7, mean 39.4, p90 54.9, max 73.8
- served / sampled per node: min 0.35, median 0.91, mean 0.95, p90 1.32, max 1.77; on the wire (encoded requests and responses) served / received over all samplers 1.011; groups served by the network 4551, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.37, median 0.97, mean 1.01, p90 1.37, max 1.87; 5.9% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 17390 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)
- custody: 3363 sample requests went to custodians of the previous era; samplers lacked 948 rows they custody at the start and pulled 545 while sampling
- handover: 948 rows pulled (948 from custodians of the previous era), 0 of 948 missing at the start still missing at the end, 27 fetch attempts without the row, 0 rejected; 948 row checks (380 ms each, wall incl. queueing); 1126 MiB received; all pulls done in 129.2 s
- refill per row (time after the era change): first new custodian holds it median 48.9 / p90 105.7 / max 126.8 s; all new custodians hold it median 85.1 / p90 121.8 / max 128.3 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 64 of 64 node-segments, done after median 18.2 / p90 18.4 / max 18.4 s; 4 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 60 of 64 node-segments available (4 false alarms); 17650 requests, 1003 failed, 3363 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 948 of 1972 rows held were dropped by nodes that no longer custody them
- agreement over 32768 lookups (era 1): found set equals the self-assigned custodians in 100.0% and the true r_c closest in 100.0%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s2 (64 samplers × 1 segments, all at once; wall 5.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 5.19 / 5.52 / 5.56 | 764 | 141 | 60.9 | 0.00 | 0.00 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 8.9, median 38.8, mean 38.9, p90 58.2, max 79.3
- served / sampled per node: min 0.21, median 0.93, mean 0.94, p90 1.40, max 1.91; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4493, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.24, median 1.00, mean 1.00, p90 1.51, max 2.04; 6.4% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 3896 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Handover: handover-s4 (era 2, S_e = 4, samplers ask the previous custodians: false)

- topics custodied per node: min 29, median 62, mean 64.0, p90 85, max 101; lookups of all 1024 topics by every node: 204.1 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 968 to be pulled, 56 already held by a custodian of both eras

### Sampling: handover-s4-during (64 samplers × 1 segments, all at once; wall 129.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 0 / 64 | 1277 / 4800 | 113.19 / 127.42 / 129.67 | 5143 | 43 | 179.9 | 12.42 | 158.88 | 0.00 | 3.8% |

- KiB sampled per node (568 B per verified group): min 3.9, median 11.1, mean 11.1, p90 13.9, max 17.2
- KiB served per node (568 B per group served): min 0.0, median 7.8, mean 8.6, p90 21.1, max 29.4
- served / sampled per node: min 0.00, median 0.70, mean 0.86, p90 2.05, max 5.43; on the wire (encoded requests and responses) served / received over all samplers 1.034; groups served by the network 988, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.10, median 0.93, mean 1.10, p90 2.24, max 5.57; 24.8% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 11272 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)
- custody: 0 sample requests went to custodians of the previous era; samplers lacked 968 rows they custody at the start and pulled 592 while sampling
- handover: 968 rows pulled (968 from custodians of the previous era), 0 of 968 missing at the start still missing at the end, 48 fetch attempts without the row, 0 rejected; 968 row checks (399 ms each, wall incl. queueing); 1150 MiB received; all pulls done in 130.8 s
- refill per row (time after the era change): first new custodian holds it median 50.8 / p90 105.2 / max 123.8 s; all new custodians hold it median 84.6 / p90 126.3 / max 129.8 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 0 of 64 node-segments, done after median 30.3 / p90 30.5 / max 30.8 s; 3 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 0 of 64 node-segments available (64 false alarms); 11512 requests, 795 failed, 0 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 968 of 1992 rows held were dropped by nodes that no longer custody them
- agreement over 65534 lookups (era 2): found set equals the self-assigned custodians in 99.9% and the true r_c closest in 99.9%; 100.0% of custodians found are self-assigned, 100.0% are among the true r_c closest

### Sampling: honest-s4 (64 samplers × 1 segments, all at once; wall 5.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 64 / 64 | 4800 / 4800 | 5.32 / 5.58 / 5.63 | 818 | 139 | 60.8 | 0.00 | 0.02 | 0.00 | 100.0% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 6.7, median 39.9, mean 38.9, p90 56.6, max 73.2
- served / sampled per node: min 0.16, median 0.96, mean 0.94, p90 1.36, max 1.76; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 4492, by the writer as reconstructor (cumulative) 7
- (served to others + answered from own custody) / sampled per node: min 0.17, median 1.01, mean 1.00, p90 1.45, max 1.88; 6.4% of a node's samples fall on rows it custodies itself (r_c / n = 6.2%)
- servers: 3894 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

total run time 1029 s
