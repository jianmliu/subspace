# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 50.0 s

- writer pushed segment 0; custody filled in 188 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (25 left, 25 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 312 episodes; time to get back to 4: median 75.5 / p90 145.1 / max 253.4 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1025; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 369 s
- holders per row at the end (live nodes): {4: 107, 5: 109, 6: 11, 7: 17, 8: 10, 9: 2}
- sampling round 1 (samplers that stayed until their verdict): 31 / 31 available; time median 11.79 / p90 14.20 / max 34.15 s; per node: 60.5 requests, 2.45 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 29 / 30 available; time median 22.76 / p90 28.67 / max 30.00 s; per node: 70.7 requests, 3.23 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 1
- sampling round 3 (samplers that stayed until their verdict): 30 / 30 available; time median 13.84 / p90 21.61 / max 54.41 s; per node: 69.5 requests, 2.40 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 26 / 29 available; time median 21.56 / p90 30.00 / max 49.92 s; per node: 69.3 requests, 3.76 failed, 0.00 to reconstructors; all samples verified 28, custody rows missing at the verdict 2
- sampling round 5 (samplers that stayed until their verdict): 29 / 30 available; time median 14.02 / p90 18.40 / max 83.14 s; per node: 70.6 requests, 3.30 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 1
- sampling round 6 (samplers that stayed until their verdict): 29 / 30 available; time median 15.50 / p90 29.35 / max 37.54 s; per node: 69.6 requests, 2.60 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 1
- sampling round 7 (samplers that stayed until their verdict): 29 / 31 available; time median 13.61 / p90 22.27 / max 50.50 s; per node: 67.7 requests, 2.10 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 2
- sampling round 8 (samplers that stayed until their verdict): 30 / 32 available; time median 22.90 / p90 29.72 / max 34.82 s; per node: 59.0 requests, 0.41 failed, 0.00 to reconstructors; all samples verified 30, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|
| Answered | alive | false | 989 | 0.31 | 0.00 |
| Answered | alive | true | 15115 | 0.29 | 0.00 |
| ConnectionClosed | alive | false | 1 | 0.05 | 0.00 |
| ConnectionClosed | alive | true | 13 | 0.24 | 0.02 |
| ConnectionClosed | departed | true | 2 | 0.08 | 0.00 |
| DialFailure | alive | true | 21 | 1.02 | 0.00 |
| DialFailure | departed | false | 13 | 0.35 | 0.00 |
| DialFailure | departed | true | 424 | 0.39 | 0.00 |
| NodeStopped | alive | false | 165 | 0.00 | 0.00 |
| NodeStopped | alive | true | 15 | 0.29 | 0.02 |
| NodeStopped | departed | false | 9 | 0.00 | 0.00 |
| NodeStopped | departed | true | 3 | 0.93 | 0.00 |
| PermitTimeout | alive | true | 4 | 2.01 | 2.01 |
| Timeout | alive | false | 9 | 1.82 | 0.00 |
| Timeout | alive | true | 94 | 1.95 | 0.02 |
| Timeout | departed | true | 52 | 2.01 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 537; duration median 0.0 / p90 56.3 / max 83.1 s
