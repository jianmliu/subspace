# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 29.4 s

- writer pushed segment 0; custody filled in 135 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (18 left, 18 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 356 episodes; time to get back to 4: median 40.1 / p90 188.8 / max 188.8 s; fewest live holders seen 2; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 682; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 433 s
- holders per row at the end (live nodes): {4: 164, 5: 73, 6: 15, 7: 4}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 2.96 / p90 2.99 / max 3.00 s; per node: 59.5 requests, 2.19 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 31 / 31 available; time median 10.72 / p90 19.70 / max 22.02 s; per node: 65.1 requests, 1.29 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 28 / 31 available; time median 10.05 / p90 30.01 / max 36.91 s; per node: 71.7 requests, 3.94 failed, 0.00 to reconstructors; all samples verified 28, custody rows missing at the verdict 1
- sampling round 4 (samplers that stayed until their verdict): 16 / 31 available; time median 30.73 / p90 52.57 / max 124.46 s; per node: 60.5 requests, 11.32 failed, 0.00 to reconstructors; all samples verified 16, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 16 / 31 available; time median 26.36 / p90 106.16 / max 173.60 s; per node: 63.7 requests, 17.13 failed, 0.00 to reconstructors; all samples verified 16, custody rows missing at the verdict 1
- sampling round 6 (samplers that stayed until their verdict): 14 / 31 available; time median 33.76 / p90 131.86 / max 141.28 s; per node: 59.3 requests, 18.97 failed, 0.00 to reconstructors; all samples verified 14, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 11 / 32 available; time median 84.63 / p90 107.03 / max 111.17 s; per node: 47.8 requests, 18.31 failed, 0.00 to reconstructors; all samples verified 11, custody rows missing at the verdict 1
- sampling round 8 (samplers that stayed until their verdict): 11 / 32 available; time median 61.27 / p90 81.38 / max 87.33 s; per node: 35.4 requests, 12.97 failed, 0.00 to reconstructors; all samples verified 11, custody rows missing at the verdict 1

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|
| Answered | alive | false | 236 | 0.76 | 0.56 |
| Answered | alive | true | 11635 | 0.54 | 0.33 |
| ConnectionClosed | alive | false | 3 | 0.29 | 0.02 |
| ConnectionClosed | alive | true | 7 | 0.61 | 0.24 |
| ConnectionClosed | departed | false | 1 | 0.09 | 0.00 |
| DialFailure | alive | true | 6 | 1.35 | 0.80 |
| DialFailure | departed | false | 10 | 0.74 | 0.02 |
| DialFailure | departed | true | 110 | 0.22 | 0.07 |
| NodeStopped | alive | false | 131 | 0.00 | 0.00 |
| NodeStopped | alive | true | 35 | 0.41 | 0.27 |
| PermitTimeout | alive | false | 105 | 2.02 | 2.02 |
| PermitTimeout | alive | true | 1996 | 1.99 | 1.99 |
| PermitTimeout | departed | true | 6 | 2.01 | 2.01 |
| Timeout | alive | false | 11 | 1.86 | 1.75 |
| Timeout | alive | true | 385 | 2.00 | 1.54 |
| Timeout | departed | true | 20 | 2.10 | 0.67 |

- custody refreshes (256 lookups each, 4 at a time): 530; duration median 72.4 / p90 209.2 / max 327.0 s
