# DAS test network: 128 nodes + writer, 2 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 256

network up in 42.4 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 5.6 s
- segment 1 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 1.2 s
- custody filled in 270 s: 2048 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 392 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 0, median 8, mean 8.0, p90 14, max 24 (expected 256 · S_e · r_c / n = 8.0)
- segment 0: holders per row (holders: rows) {4: 256}
- segment 1: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 0.0, median 19.0, mean 19.0, p90 33.3, max 57.0
- custody MiB forwarded per node (replication): min 0.0, median 7.1, mean 14.3, p90 33.3, max 71.3; writer uploaded 608 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 32768 lookups in 236.5 s wall, 3098 ms per lookup
- agreement over 32768 lookups (era 0): found set equals the self-assigned custodians in 98.8% and the true r_c closest in 98.8%; 99.7% of custodians found are self-assigned, 99.7% are among the true r_c closest

### Sampling: honest-s1 (128 samplers × 2 segments, all at once; wall 30.6 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 128 / 128 | 9600 / 9600 | 27.55 / 29.29 / 29.59 | 4436 | 153 | 94.8 | 31.05 | 31.37 | 0.00 | 72.0% |
| 1 | 128 / 128 | 9600 / 9600 | 27.41 / 29.08 / 29.60 | 4436 | 154 | 94.0 | 30.59 | 30.88 | 0.00 | 71.8% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 0.0, median 91.5, mean 104.3, p90 194.1, max 350.0
- served / sampled per node: min 0.00, median 1.10, mean 1.25, p90 2.33, max 4.21; on the wire (encoded requests and responses) served / received over all samplers 1.295; groups served by the network 24064, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.12, mean 1.29, p90 2.38, max 4.29; 3.2% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 21074 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

### Sampling: honest-s1-solo (8 samplers × 2 segments, one at a time; wall 6.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.17 / 0.19 / 0.21 | 94 | 133 | 72.9 | 9.38 | 9.38 | 0.00 | 87.8% |
| 1 | 8 / 8 | 600 / 600 | 0.17 / 2.15 / 2.17 | 94 | 134 | 76.0 | 11.25 | 11.25 | 0.00 | 86.7% |

- KiB sampled per node (568 B per verified group): min 83.2, median 83.2, mean 83.2, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 1.7, median 3.9, mean 4.4, p90 6.7, max 8.3
- served / sampled per node: min 0.02, median 0.05, mean 0.05, p90 0.08, max 0.10; on the wire (encoded requests and responses) served / received over all samplers 0.054; groups served by the network 1169, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.03, median 0.07, mean 0.08, p90 0.12, max 0.13; 2.6% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 1026 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

## Silent custodians: 32 of 128 nodes silent; rows whose holders are all silent: 0 (over 2 segments)

### Sampling: silent-s1 (96 samplers × 2 segments, all at once; wall 34.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 0 / 96 | 2953 / 7200 | 33.39 / 34.39 / 34.52 | 4356 | 64 | 89.5 | 64.85 | 57.17 | 0.00 | 13.9% |
| 1 | 0 / 96 | 3011 / 7200 | 33.40 / 34.32 / 34.52 | 4368 | 70 | 90.0 | 64.82 | 57.08 | 0.00 | 14.0% |

- KiB sampled per node (568 B per verified group): min 18.3, median 33.8, mean 34.5, p90 44.9, max 52.1
- KiB served per node (568 B per group served): min 0.0, median 64.9, mean 77.2, p90 156.4, max 361.1
- served / sampled per node: min 0.00, median 1.94, mean 2.21, p90 4.20, max 7.66; on the wire (encoded requests and responses) served / received over all samplers 2.420; groups served by the network 13354, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.00, median 2.00, mean 2.29, p90 4.27, max 7.89; 7.5% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 11571 sample requests answered, 1248 row extensions by FFT (66 ms each, wall incl. queueing)

### Sampling: silent-s1-reconstructor (96 samplers × 2 segments, all at once; wall 31.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 21 / 96 | 6757 / 7200 | 30.01 / 30.68 / 31.30 | 4262 | 150 | 125.4 | 66.72 | 59.79 | 4.31 | 46.8% |
| 1 | 26 / 96 | 6867 / 7200 | 30.00 / 30.31 / 31.15 | 4291 | 150 | 128.5 | 68.48 | 61.77 | 4.46 | 47.6% |

- KiB sampled per node (568 B per verified group): min 59.4, median 80.4, mean 78.7, p90 83.2, max 83.2
- KiB served per node (568 B per group served): min 0.0, median 103.2, mean 110.4, p90 194.1, max 412.1
- served / sampled per node: min 0.00, median 1.33, mean 1.40, p90 2.51, max 5.09; on the wire (encoded requests and responses) served / received over all samplers 1.454; groups served by the network 19115, by the writer as reconstructor (cumulative) 196
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.33, mean 1.44, p90 2.56, max 5.20; 3.5% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 16589 sample requests answered, 352 row extensions by FFT (97 ms each, wall incl. queueing)

## Withholding writer: segment 1000 has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores

### Sampling: withhold-rows (128 samplers × 1 segments, all at once; wall 32.4 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1000 | 0 / 128 | 1217 / 9600 | 30.04 / 30.29 / 30.67 | 1607 | 16 | 126.4 | 48.99 | 88.57 | 22.80 | 3.9% |

- KiB sampled per node (568 B per verified group): min 0.6, median 4.4, mean 5.3, p90 10.5, max 17.8
- KiB served per node (568 B per group served): min 0.0, median 11.1, mean 55.0, p90 184.2, max 576.3
- served / sampled per node: min 0.00, median 3.11, mean 21.35, p90 54.50, max 585.00; on the wire (encoded requests and responses) served / received over all samplers 10.107; groups served by the network 12685, by the writer as reconstructor (cumulative) 349
- (served to others + answered from own custody) / sampled per node: min 0.00, median 3.22, mean 21.52, p90 54.83, max 585.00; 13.6% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 20704 sample requests answered, 777 row extensions by FFT (76 ms each, wall incl. queueing)
- custody: 0 sample requests went to custodians of the previous era; samplers lacked 516 rows they custody at the start and pulled 0 while sampling

## Withholding writer, groups: segment 1001 has 2,049 groups withheld in each of 129 rows (25.2% of the grid; each sample fails with probability 0.252, all 75 succeed with probability 3.5e-10)

### Sampling: withhold-groups (128 samplers × 1 segments, all at once; wall 32.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 1001 | 0 / 128 | 3506 / 9600 | 30.00 / 30.04 / 30.18 | 741 | 52 | 158.9 | 58.12 | 105.12 | 24.62 | 17.2% |

- KiB sampled per node (568 B per verified group): min 2.8, median 14.4, mean 15.2, p90 22.2, max 38.3
- KiB served per node (568 B per group served): min 0.0, median 21.6, mean 24.9, p90 50.5, max 129.2
- served / sampled per node: min 0.00, median 1.33, mean 1.77, p90 4.33, max 8.32; on the wire (encoded requests and responses) served / received over all samplers 1.730; groups served by the network 5736, by the writer as reconstructor (cumulative) 401
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.41, mean 1.86, p90 4.57, max 8.56; 8.2% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 15660 sample requests answered, 896 row extensions by FFT (62 ms each, wall incl. queueing)

### Handover: handover-s2 (era 1, S_e = 2, samplers ask the previous custodians: true)

- topics custodied per node: min 5, median 16, mean 16.0, p90 25, max 33; lookups of all 512 topics by every node: 473.2 s wall
- custody rows of 1 pending segment(s) in the new era: 1024 (self-assigned), 986 to be pulled, 38 already held by a custodian of both eras

### Sampling: handover-s2-during (128 samplers × 1 segments, all at once; wall 155.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 0 / 128 | 2853 / 9600 | 134.19 / 149.24 / 155.70 | 1821 | 49 | 115.8 | 56.87 | 62.41 | 0.00 | 1.7% |

- KiB sampled per node (568 B per verified group): min 6.1, median 12.2, mean 12.4, p90 15.5, max 20.0
- KiB served per node (568 B per group served): min 0.0, median 17.2, mean 19.5, p90 39.9, max 71.6
- served / sampled per node: min 0.00, median 1.44, mean 1.60, p90 3.23, max 5.50; on the wire (encoded requests and responses) served / received over all samplers 1.772; groups served by the network 4503, by the writer as reconstructor (cumulative) 401
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.60, mean 1.71, p90 3.41, max 5.70; 11.1% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 13102 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)
- custody: 3592 sample requests went to custodians of the previous era; samplers lacked 986 rows they custody at the start and pulled 430 while sampling
- handover: 986 rows pulled (986 from custodians of the previous era), 0 of 986 missing at the start still missing at the end, 150 fetch attempts without the row, 0 rejected; 986 row checks (426 ms each, wall incl. queueing); 1171 MiB received; all pulls done in 157.0 s
- refill per row (time after the era change): first new custodian holds it median 57.5 / p90 120.9 / max 150.6 s; all new custodians hold it median 117.4 / p90 149.1 / max 156.1 s; rows never complete: 0 of 256
- samples alone during the handover: all 75 verified in 0 of 128 node-segments, done after median 36.2 / p90 42.1 / max 44.8 s; 27 node-segments did not yet hold all the rows they custody at T_s
- sampling during the handover: 0 of 128 node-segments available (128 false alarms); 14821 requests, 7279 failed, 3592 to custodians of the previous era
- segment 0 after the overlap: holders per row (holders: rows) {4: 256}
- overlap ended: 986 of 2010 rows held were dropped by nodes that no longer custody them
- agreement over 65535 lookups (era 1): found set equals the self-assigned custodians in 98.6% and the true r_c closest in 98.6%; 99.6% of custodians found are self-assigned, 99.6% are among the true r_c closest

### Sampling: honest-s2 (128 samplers × 1 segments, all at once; wall 14.8 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 128 / 128 | 9600 / 9600 | 12.87 / 13.23 / 14.67 | 2416 | 154 | 73.8 | 10.89 | 11.04 | 0.00 | 87.2% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 8.3, median 37.2, mean 40.3, p90 59.4, max 111.5
- served / sampled per node: min 0.20, median 0.89, mean 0.97, p90 1.43, max 2.68; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 9306, by the writer as reconstructor (cumulative) 401
- (served to others + answered from own custody) / sampled per node: min 0.21, median 0.93, mean 1.00, p90 1.45, max 2.75; 3.1% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 8051 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

total run time 1370 s
