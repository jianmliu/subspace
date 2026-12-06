# PoC-4 step 3, scenario churn: 32 nodes + writer, 3 shared CPU permits; network up and custodians looked up in 24.8 s

- writer pushed segment 0; custody filled in 126 s; holders per row {4: 256}; the writer leaves

## Churn: one node leaves and one joins every 10 s for 300 s (25 left, 25 joined, 32 live at the end); custody refreshed from lookups every 20 s

- rows that fell below r_c = 4 live holders: 452 episodes; time to get back to 4: median 41.5 / p90 139.1 / max 369.3 s; fewest live holders seen 1; still below 4 at the end: 0
- rows pulled by nodes that came to custody them: 1036; rejected 0; churn ran 300 s (then refreshes and sampling without churn for 40 s), repairs and sampling finished at 379 s
- holders per row at the end (live nodes): {4: 136, 5: 51, 6: 54, 7: 13, 8: 2}
- sampling round 1 (samplers that stayed until their verdict): 32 / 32 available; time median 1.80 / p90 1.82 / max 1.83 s; per node: 58.2 requests, 1.59 failed, 0.00 to reconstructors; all samples verified 32, custody rows missing at the verdict 0
- sampling round 2 (samplers that stayed until their verdict): 31 / 31 available; time median 7.53 / p90 11.86 / max 15.17 s; per node: 64.8 requests, 1.00 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 3 (samplers that stayed until their verdict): 28 / 31 available; time median 12.85 / p90 28.18 / max 33.48 s; per node: 72.0 requests, 3.58 failed, 0.00 to reconstructors; all samples verified 28, custody rows missing at the verdict 0
- sampling round 4 (samplers that stayed until their verdict): 31 / 31 available; time median 6.03 / p90 13.16 / max 25.03 s; per node: 91.9 requests, 5.00 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 5 (samplers that stayed until their verdict): 31 / 31 available; time median 10.02 / p90 22.01 / max 24.37 s; per node: 67.4 requests, 2.39 failed, 0.00 to reconstructors; all samples verified 31, custody rows missing at the verdict 0
- sampling round 6 (samplers that stayed until their verdict): 25 / 31 available; time median 17.04 / p90 41.12 / max 71.85 s; per node: 67.8 requests, 8.10 failed, 0.00 to reconstructors; all samples verified 25, custody rows missing at the verdict 0
- sampling round 7 (samplers that stayed until their verdict): 24 / 31 available; time median 20.69 / p90 59.12 / max 68.68 s; per node: 67.5 requests, 7.42 failed, 0.00 to reconstructors; all samples verified 24, custody rows missing at the verdict 0
- sampling round 8 (samplers that stayed until their verdict): 21 / 32 available; time median 19.23 / p90 33.44 / max 36.77 s; per node: 64.5 requests, 9.72 failed, 0.00 to reconstructors; all samples verified 21, custody rows missing at the verdict 0
