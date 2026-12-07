# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 28.1 s

- writer pushed segment 0; custody filled in 128 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (29 left, 29 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 466 episodes; time to get back to 4: median 32.5 / p90 87.3 / max 129.9 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1158; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 350 s
- holders per row at the end (live nodes): {4: 122, 5: 95, 6: 17, 7: 15, 8: 6, 9: 1}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 1.97 / p90 1.99 / max 1.99 s; per node: 57.7 requests, 0.66 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 32 / 32 available; time median 5.87 / p90 9.51 / max 14.25 s; per node: 63.8 requests, 2.75 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 4.74 / p90 4.89 / max 7.59 s; per node: 58.5 requests, 1.68 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 31 / 31 available; time median 4.20 / p90 4.34 / max 7.62 s; per node: 62.6 requests, 2.90 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 31 / 31 available; time median 6.01 / p90 7.63 / max 11.12 s; per node: 64.1 requests, 3.55 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 32 / 32 available; time median 5.83 / p90 6.11 / max 30.42 s; per node: 62.1 requests, 2.28 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 31 / 31 available; time median 4.87 / p90 5.10 / max 10.82 s; per node: 61.5 requests, 2.58 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 8 (samplers that stayed until their verdict): 32 / 32 available; time median 3.28 / p90 3.35 / max 3.45 s; per node: 54.5 requests, 0.00 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 14895 | 0.14 | 0.00 |
| ConnectionClosed | alive | true | true | 12 | 0.11 | 0.00 |
| ConnectionClosed | departed | true | true | 4 | 0.06 | 0.00 |
| DialFailure | departed | false | true | 24 | 0.29 | 0.00 |
| DialFailure | departed | true | false | 4 | 0.57 | 0.00 |
| DialFailure | departed | true | true | 444 | 0.30 | 0.00 |
| NodeStopped | alive | false | true | 102 | 0.01 | 0.00 |
| NodeStopped | departed | false | true | 4 | 0.00 | 0.00 |
| Timeout | alive | true | true | 27 | 2.01 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 275 run, 266 skipped (the node's previous refresh still running); duration median 30.5 / p90 43.1 / max 60.3 s
- evictions of undialable peers from cached custodian sets: 9772 (eviction on); sets looked up again after an eviction: 3974
