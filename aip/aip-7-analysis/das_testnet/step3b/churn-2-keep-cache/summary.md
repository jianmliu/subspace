# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 29.7 s

- writer pushed segment 0; custody filled in 134 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (29 left, 29 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 373 episodes; time to get back to 4: median 55.5 / p90 119.3 / max 197.1 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1194; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 354 s
- holders per row at the end (live nodes): {4: 60, 5: 127, 6: 52, 7: 13, 8: 4}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 2.38 / p90 2.42 / max 2.43 s; per node: 57.8 requests, 1.56 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 31 / 31 available; time median 8.19 / p90 11.25 / max 17.36 s; per node: 63.8 requests, 3.65 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 31 / 31 available; time median 8.41 / p90 9.60 / max 15.59 s; per node: 67.3 requests, 4.71 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 31 / 31 available; time median 8.18 / p90 8.77 / max 11.84 s; per node: 64.6 requests, 3.61 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 31 / 31 available; time median 7.56 / p90 9.93 / max 14.69 s; per node: 64.5 requests, 6.10 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 31 / 31 available; time median 7.75 / p90 14.27 / max 33.42 s; per node: 68.0 requests, 4.71 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 30 / 31 available; time median 8.19 / p90 9.40 / max 58.34 s; per node: 67.9 requests, 4.74 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 1
- sampling round 8 (samplers that stayed until their verdict): 32 / 32 available; time median 9.07 / p90 9.24 / max 23.28 s; per node: 61.0 requests, 0.75 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0

### Sample requests by outcome (target departed: it left before the request)

| outcome | target | in routing table | requests | mean time (s) | mean permit wait (s) |
|---|---|---|---|---|---|
| Answered | alive | false | 814 | 0.19 | 0.00 |
| Answered | alive | true | 14452 | 0.18 | 0.00 |
| ConnectionClosed | alive | true | 11 | 0.16 | 0.00 |
| ConnectionClosed | departed | true | 4 | 0.24 | 0.00 |
| DialFailure | departed | false | 25 | 0.31 | 0.00 |
| DialFailure | departed | true | 865 | 0.39 | 0.00 |
| NodeStopped | alive | false | 162 | 0.00 | 0.00 |
| NodeStopped | alive | true | 5 | 0.10 | 0.00 |
| NodeStopped | departed | false | 11 | 0.00 | 0.00 |
| NodeStopped | departed | true | 3 | 0.66 | 0.00 |
| Timeout | alive | true | 15 | 2.01 | 0.00 |
| Timeout | departed | true | 13 | 2.01 | 0.00 |

- custody refreshes (256 lookups each, 4 at a time): 541; duration median 0.0 / p90 47.4 / max 59.0 s
