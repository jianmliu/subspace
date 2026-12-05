# Bitcoin anchor rule for beacon challenges

Supports proposal Section 5.4.4, "Bitcoin anchor rule": which Bitcoin block is mixed into the challenge of each drand round, so that colluding beacon operators see challenges only a bounded time ahead while an offline forger cannot choose the anchor.

`anchor_sim.py` simulates two rules on a Poisson model of Bitcoin blocks (mean 10 minutes, honest timestamps, Bitcoin's median time past over 11 blocks, which never decreases) and prints the results in `anchor_sim_output.txt`:

- **HIGH**, the highest height whose median time past is at most `T − Δ`, is rejected: a block mined after round `r` can still satisfy it and change a past anchor (29% of rounds at `Δ` = 1 h, 0.76% at 2 h).
- **FIRST**, the lowest height whose median time past exceeds `T − Δ`, is deterministic by construction; its only risk is that the anchor is not mined yet when round `r` arrives.

```bash
python3 -I anchor_sim.py
```

| Δ | Lookahead, median / p99 / max | Anchor depth at use, median / p1 | Anchor not yet mined at T (simulated; analytic) |
|---|---|---|---|
| 2 h | 1.05 / 1.70 / 1.94 h | 6 / 0 blocks | 2.1% |
| 3 h | 2.05 / 2.70 / 2.93 h | 12 / 3 | 3.7e-4; 3.2e-4 |
| 4 h | 3.05 / 3.70 / 3.95 h | 18 / 7 | none in 300,000 trials; 3.1e-6 |
| 5 h | 4.05 / 4.70 / 4.94 h | 24 / 12 | none; 2.3e-8 |

The analytic value approximates the chance that fewer than six blocks were mined in the last `Δ`, since median time past lags the newest block by about six blocks.

Limitations: honest timestamps and a constant hash rate; miners can move timestamps within Bitcoin's rules (above the median time past, at most two hours ahead of network time), which shifts anchors slightly but needs many blocks to shift the median.
