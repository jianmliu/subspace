# DAS test network: 128 nodes + writer, 1 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 256

network up in 75.4 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 7.7 s
- custody filled in 201 s: 1024 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 573 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 0, median 7, mean 8.0, p90 14, max 25 (expected 256 · S_e · r_c / n = 8.0)
- segment 0: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 0.0, median 8.3, mean 9.5, p90 16.6, max 29.7
- custody MiB forwarded per node (replication): min 0.0, median 7.1, mean 7.1, p90 17.8, max 32.1; writer uploaded 304 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 32768 lookups in 432.7 s wall, 6475 ms per lookup
- agreement over 32733 lookups (era 0): found set equals the self-assigned custodians in 97.4% and the true r_c closest in 97.4%; 99.3% of custodians found are self-assigned, 99.3% are among the true r_c closest

### Sampling: honest-s1 (128 samplers × 1 segments, all at once; wall 30.3 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 / 128 | 7088 / 9600 | 30.04 / 30.09 / 30.17 | 6153 | 140 | 100.2 | 53.58 | 47.06 | 0.00 | 44.9% |

- KiB sampled per node (568 B per verified group): min 9.4, median 31.1, mean 30.7, p90 39.4, max 41.6
- KiB served per node (568 B per group served): min 0.0, median 39.4, mean 47.6, p90 94.3, max 158.6
- served / sampled per node: min 0.00, median 1.31, mean 1.64, p90 3.47, max 7.15; on the wire (encoded requests and responses) served / received over all samplers 1.622; groups served by the network 10995, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.00, median 1.33, mean 1.68, p90 3.53, max 7.30; 4.3% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 9622 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|
| Answered | alive | false | 2459 | 0.67 | 0.00 |
| Answered | alive | true | 3503 | 0.65 | 0.00 |
| ConnectionClosed | alive | false | 185 | 0.32 | 0.00 |
| ConnectionClosed | alive | true | 187 | 0.24 | 0.00 |
| DialFailure | alive | false | 1084 | 0.08 | 0.00 |
| DialFailure | alive | true | 30 | 1.12 | 0.00 |
| Timeout | alive | false | 2231 | 1.96 | 0.00 |
| Timeout | alive | true | 3141 | 1.95 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 1 segments, one at a time; wall 11.7 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.33 / 2.16 / 7.63 | 141 | 179 | 73.0 | 8.75 | 9.00 | 0.00 | 89.3% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 0.6, median 2.8, mean 5.6, p90 13.3, max 17.2
- served / sampled per node: min 0.01, median 0.07, mean 0.14, p90 0.32, max 0.41; on the wire (encoded requests and responses) served / received over all samplers 0.138; groups served by the network 1695, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.01, median 0.12, mean 0.15, p90 0.35, max 0.44; 2.0% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 1513 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|
| Answered | alive | false | 208 | 0.06 | 0.00 |
| Answered | alive | true | 306 | 0.09 | 0.00 |
| ConnectionClosed | alive | true | 1 | 0.10 | 0.00 |
| DialFailure | alive | false | 56 | 0.01 | 0.00 |
| Timeout | alive | false | 10 | 2.00 | 0.00 |
| Timeout | alive | true | 3 | 2.00 | 0.00 |


total run time 755 s
