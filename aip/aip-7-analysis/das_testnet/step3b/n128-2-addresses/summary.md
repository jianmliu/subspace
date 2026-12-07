# DAS test network: 128 nodes + writer, 1 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 256

network up in 41.4 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 8.1 s
- custody filled in 145 s: 1024 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 415 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 2, median 7, mean 8.0, p90 13, max 15 (expected 256 · S_e · r_c / n = 8.0)
- segment 0: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 2.4, median 8.3, mean 9.5, p90 15.4, max 17.8
- custody MiB forwarded per node (replication): min 0.0, median 7.1, mean 7.1, p90 14.3, max 24.9; writer uploaded 304 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 32768 lookups in 276.6 s wall, 3888 ms per lookup
- agreement over 32768 lookups (era 0): found set equals the self-assigned custodians in 98.7% and the true r_c closest in 98.7%; 99.7% of custodians found are self-assigned, 99.7% are among the true r_c closest

### Sampling: honest-s1 (128 samplers × 1 segments, all at once; wall 13.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 128 / 128 | 9600 / 9600 | 13.37 / 13.52 / 13.53 | 2830 | 154 | 63.3 | 0.00 | 0.23 | 0.00 | 99.6% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 11.1, median 36.6, mean 40.3, p90 64.9, max 84.9
- served / sampled per node: min 0.27, median 0.88, mean 0.97, p90 1.56, max 2.04; on the wire (encoded requests and responses) served / received over all samplers 1.000; groups served by the network 9306, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.27, median 0.92, mean 1.00, p90 1.60, max 2.11; 3.1% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 8106 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 8106 | 0.10 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 1 segments, one at a time; wall 1.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.19 / 0.20 / 0.20 | 97 | 162 | 63.9 | 0.00 | 0.12 | 0.00 | 99.8% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 0.6, median 2.8, mean 2.2, p90 2.8, max 4.4
- served / sampled per node: min 0.01, median 0.07, mean 0.05, p90 0.07, max 0.11; on the wire (encoded requests and responses) served / received over all samplers 0.055; groups served by the network 581, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.03, median 0.09, mean 0.09, p90 0.11, max 0.19; 3.2% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 511 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 511 | 0.01 | 0.00 |


total run time 480 s
