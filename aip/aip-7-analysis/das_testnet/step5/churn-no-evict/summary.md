# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 27.6 s

- writer pushed segment 0; custody filled in 128 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (23 left, 23 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 332 episodes; time to get back to 4: median 50.8 / p90 172.9 / max 272.0 s; fewest live holders seen 1; still below 4 at the end: 8
- rows pulled by nodes that came to custody them: 931; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 403 s
- holders per row at the end (live nodes): {3: 8, 4: 120, 5: 74, 6: 32, 7: 19, 8: 3}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 2.07 / p90 2.13 / max 2.13 s; per node: 59.1 requests, 1.78 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 32 / 32 available; time median 6.07 / p90 9.65 / max 16.11 s; per node: 62.3 requests, 3.41 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 7.86 / p90 8.40 / max 13.08 s; per node: 65.2 requests, 5.06 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 29 / 31 available; time median 12.16 / p90 12.78 / max 53.21 s; per node: 65.4 requests, 4.77 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 2
- sampling round 5 (samplers that stayed until their verdict): 28 / 31 available; time median 19.88 / p90 30.00 / max 45.53 s; per node: 69.0 requests, 7.13 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 2
- sampling round 6 (samplers that stayed until their verdict): 28 / 31 available; time median 19.99 / p90 22.98 / max 78.14 s; per node: 69.9 requests, 7.74 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 2
- sampling round 7 (samplers that stayed until their verdict): 28 / 32 available; time median 20.38 / p90 30.05 / max 95.99 s; per node: 68.7 requests, 6.06 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 3
- sampling round 8 (samplers that stayed until their verdict): 29 / 32 available; time median 21.50 / p90 23.39 / max 68.92 s; per node: 65.3 requests, 2.91 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 3

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 15368 | 0.30 | 0.00 |
| ConnectionClosed | alive | true | true | 15 | 0.27 | 0.00 |
| DialFailure | departed | false | true | 49 | 0.72 | 0.00 |
| DialFailure | departed | true | true | 959 | 0.51 | 0.00 |
| NodeStopped | alive | false | true | 118 | 0.02 | 0.00 |
| NodeStopped | departed | false | true | 8 | 0.23 | 0.00 |
| Timeout | alive | false | true | 1 | 2.02 | 0.00 |
| Timeout | alive | true | true | 120 | 1.92 | 0.03 |
| Timeout | departed | false | true | 9 | 2.02 | 0.00 |
| Timeout | departed | true | true | 67 | 2.02 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 183 run, 352 skipped (the node's previous refresh still running); duration median 37.9 / p90 105.5 / max 125.8 s
- evictions of undialable peers from cached custodian sets: 0 (eviction off); sets looked up again after an eviction: 0
