# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 29.6 s

- writer pushed segment 0; custody filled in 130 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (29 left, 29 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 424 episodes; time to get back to 4: median 29.9 / p90 49.9 / max 93.2 s; fewest live holders seen 2; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1190; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 350 s
- holders per row at the end (live nodes): {4: 116, 5: 102, 6: 17, 7: 14, 8: 7}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 2.34 / p90 2.38 / max 2.38 s; per node: 57.5 requests, 0.91 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 32 / 32 available; time median 5.59 / p90 7.20 / max 10.38 s; per node: 60.1 requests, 2.12 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 6.23 / p90 8.26 / max 32.98 s; per node: 60.8 requests, 1.74 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 32 / 32 available; time median 4.11 / p90 4.37 / max 5.56 s; per node: 58.7 requests, 2.03 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 31 / 31 available; time median 6.09 / p90 6.28 / max 13.71 s; per node: 58.8 requests, 1.97 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 32 / 32 available; time median 4.77 / p90 5.17 / max 16.03 s; per node: 61.6 requests, 2.75 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 31 / 31 available; time median 5.79 / p90 5.91 / max 9.09 s; per node: 56.4 requests, 1.29 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 8 (samplers that stayed until their verdict): 32 / 32 available; time median 3.25 / p90 3.34 / max 3.35 s; per node: 55.8 requests, 0.03 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 14564 | 0.13 | 0.00 |
| ConnectionClosed | alive | true | true | 1 | 0.06 | 0.00 |
| ConnectionClosed | departed | true | true | 1 | 0.49 | 0.00 |
| DialFailure | departed | false | true | 15 | 0.16 | 0.00 |
| DialFailure | departed | true | false | 3 | 0.26 | 0.00 |
| DialFailure | departed | true | true | 355 | 0.31 | 0.00 |
| NodeStopped | alive | false | true | 92 | 0.01 | 0.00 |
| NodeStopped | departed | false | true | 2 | 0.00 | 0.00 |
| Timeout | alive | true | true | 26 | 2.01 | 0.00 |
| Timeout | departed | true | false | 1 | 2.00 | 0.00 |
| Timeout | departed | true | true | 9 | 2.01 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 314 run, 227 skipped (the node's previous refresh still running); duration median 25.0 / p90 33.9 / max 44.2 s
- evictions of undialable peers from cached custodian sets: 7805 (eviction on); sets looked up again after an eviction: 3669
