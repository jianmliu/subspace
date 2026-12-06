# DAS test network: 128 nodes + writer, 1 segment(s), lookup Kademlia get_closest_peers, 3 shared CPU permits, 4 threads, connection limit 256

network up in 164.8 s

### Custody: honest-s1 (era 0, S_e = 1)

- segment 0 (stratum 0 of 1): writer pushed 256 rows, 0 refused by every custodian it found, 256 offers, offers sent in 5.9 s
- custody filled in 149 s: 1024 rows stored by custodians, 0 rejected, 0 fetches failed; custodian check 429 ms per row (wall, including queueing for the 3 shared CPU permits)
- topics custodied per node: min 1, median 8, mean 8.0, p90 13, max 21 (expected 256 · S_e · r_c / n = 8.0)
- segment 0: holders per row (holders: rows) {4: 256}
- custody MiB received per node: min 1.2, median 9.5, mean 9.5, p90 15.4, max 24.9
- custody MiB forwarded per node (replication): min 0.0, median 7.1, mean 7.1, p90 14.3, max 30.9; writer uploaded 304 MiB in total so far
- self-assigned custodians equal the true r_c closest for 256 of 256 topics; self-assigned custodians per topic (count: topics) {4: 256}
- lookups: every node looked up all 256 topics: 32768 lookups in 749.3 s wall, 11459 ms per lookup
- agreement over 30152 lookups (era 0): found set equals the self-assigned custodians in 85.1% and the true r_c closest in 85.1%; 95.7% of custodians found are self-assigned, 95.7% are among the true r_c closest

### Sampling: honest-s1 (128 samplers × 1 segments, all at once; wall 20.5 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 128 / 128 | 9600 / 9600 | 18.02 / 19.78 / 20.47 | 2800 | 164 | 89.6 | 23.98 | 26.70 | 0.00 | 74.2% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 3.3, median 44.9, mean 49.9, p90 87.6, max 157.0
- served / sampled per node: min 0.08, median 1.08, mean 1.20, p90 2.11, max 3.77; on the wire (encoded requests and responses) served / received over all samplers 1.239; groups served by the network 11511, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.08, median 1.11, mean 1.23, p90 2.16, max 3.83; 3.2% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 10472 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 8394 | 0.43 | 0.00 |
| ConnectionClosed | alive | false | false | 24 | 0.22 | 0.00 |
| ConnectionClosed | alive | true | false | 47 | 0.29 | 0.00 |
| DialFailure | alive | false | false | 912 | 0.05 | 0.00 |
| DialFailure | alive | true | false | 1 | 1.25 | 0.00 |
| Timeout | alive | false | false | 857 | 2.01 | 0.00 |
| Timeout | alive | true | false | 1229 | 2.00 | 0.00 |


### Sampling: honest-s1-solo (8 samplers × 1 segments, one at a time; wall 1.9 s)

| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 8 / 8 | 600 / 600 | 0.24 / 0.27 / 0.30 | 99 | 151 | 73.0 | 7.38 | 9.88 | 0.00 | 88.5% |

- KiB sampled per node (568 B per verified group): min 41.6, median 41.6, mean 41.6, p90 41.6, max 41.6
- KiB served per node (568 B per group served): min 0.6, median 2.2, mean 2.4, p90 3.3, max 4.4
- served / sampled per node: min 0.01, median 0.05, mean 0.06, p90 0.08, max 0.11; on the wire (encoded requests and responses) served / received over all samplers 0.058; groups served by the network 583, by the writer as reconstructor (cumulative) 0
- (served to others + answered from own custody) / sampled per node: min 0.04, median 0.08, mean 0.08, p90 0.13, max 0.15; 2.8% of a node's samples fall on rows it custodies itself (r_c / n = 3.1%)
- servers: 525 sample requests answered, 0 row extensions by FFT (0 ms each, wall incl. queueing)

Sample requests by outcome:

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | false | 525 | 0.01 | 0.00 |
| DialFailure | alive | false | false | 59 | 0.00 | 0.00 |


total run time 1088 s
