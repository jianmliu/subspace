# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 26.9 s

- writer pushed segment 0; custody filled in 130 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (29 left, 29 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 356 episodes; time to get back to 4: median 28.0 / p90 61.6 / max 139.1 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1174; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 351 s
- holders per row at the end (live nodes): {4: 79, 5: 114, 6: 48, 7: 15}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 1.86 / p90 1.89 / max 1.89 s; per node: 58.8 requests, 1.09 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 32 / 32 available; time median 3.66 / p90 4.17 / max 6.87 s; per node: 60.0 requests, 2.31 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 6.00 / p90 6.12 / max 19.03 s; per node: 61.8 requests, 1.35 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 32 / 32 available; time median 4.23 / p90 4.37 / max 5.22 s; per node: 60.7 requests, 3.34 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 32 / 32 available; time median 4.32 / p90 9.15 / max 29.34 s; per node: 61.9 requests, 2.56 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 32 / 32 available; time median 5.87 / p90 6.55 / max 19.85 s; per node: 62.3 requests, 4.19 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 31 / 31 available; time median 6.40 / p90 6.52 / max 10.69 s; per node: 59.9 requests, 2.52 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 8 (samplers that stayed until their verdict): 32 / 32 available; time median 3.43 / p90 3.51 / max 3.53 s; per node: 55.2 requests, 0.00 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|---|
| Answered | alive | n/a | true | 14803 | 0.10 | 0.00 |
| ConnectionClosed | alive | true | true | 5 | 0.08 | 0.00 |
| ConnectionClosed | departed | true | true | 1 | 0.02 | 0.00 |
| DialFailure | departed | false | true | 9 | 0.37 | 0.00 |
| DialFailure | departed | true | true | 528 | 0.19 | 0.00 |
| NodeStopped | alive | false | true | 47 | 0.02 | 0.00 |
| NodeStopped | departed | false | true | 4 | 0.19 | 0.00 |
| Timeout | alive | true | true | 10 | 2.00 | 0.00 |
| Timeout | departed | true | true | 4 | 2.00 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 541; duration median 18.3 / p90 31.9 / max 40.7 s
