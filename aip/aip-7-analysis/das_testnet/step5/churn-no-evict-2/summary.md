# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 30.6 s

- writer pushed segment 0; custody filled in 126 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (29 left, 29 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 524 episodes; time to get back to 4: median 20.1 / p90 59.3 / max 108.0 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1227; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 350 s
- holders per row at the end (live nodes): {4: 90, 5: 91, 6: 73, 7: 2}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 1.78 / p90 1.80 / max 1.81 s; per node: 57.3 requests, 1.22 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 32 / 32 available; time median 2.82 / p90 6.08 / max 7.33 s; per node: 61.0 requests, 2.47 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 5.45 / p90 5.76 / max 27.07 s; per node: 64.2 requests, 3.32 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 31 / 32 available; time median 6.13 / p90 6.23 / max 9.48 s; per node: 65.8 requests, 3.75 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 1
- sampling round 5 (samplers that stayed until their verdict): 31 / 31 available; time median 3.34 / p90 3.74 / max 8.08 s; per node: 60.9 requests, 3.68 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 32 / 32 available; time median 3.95 / p90 4.90 / max 9.68 s; per node: 60.5 requests, 3.16 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 31 / 31 available; time median 4.64 / p90 4.83 / max 10.56 s; per node: 58.3 requests, 2.32 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 8 (samplers that stayed until their verdict): 32 / 32 available; time median 3.29 / p90 3.41 / max 3.42 s; per node: 54.8 requests, 0.00 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 14778 | 0.10 | 0.00 |
| ConnectionClosed | alive | true | true | 5 | 0.07 | 0.00 |
| DialFailure | departed | false | true | 52 | 0.16 | 0.00 |
| DialFailure | departed | true | true | 538 | 0.22 | 0.00 |
| NodeStopped | alive | false | true | 51 | 0.01 | 0.00 |
| NodeStopped | departed | false | true | 3 | 0.00 | 0.00 |
| Timeout | alive | true | true | 29 | 2.00 | 0.00 |
| Timeout | departed | true | true | 9 | 2.00 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 318 run, 223 skipped (the node's previous refresh still running); duration median 23.6 / p90 33.8 / max 43.7 s
- evictions of undialable peers from cached custodian sets: 0 (eviction off); sets looked up again after an eviction: 0
