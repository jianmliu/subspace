#!/usr/bin/env python3
"""Monte Carlo race between the honest chain and a private fork, under two fork-choice rules.

- block-count weight: each block adds about MAX (today's MAX - solution_range, see overtake.py);
- difficulty weight: each block adds weight proportional to 1 / solution_range.
Honest chain: 1 slot per second, win probability 1/6 per slot, fixed difficulty.
Fork: space share q relative to honest space, v slots per honest second, win probability
q * f / 6 per slot where f is its difficulty easing factor; every 2,016 fork blocks f is
multiplied by (slots used / expected slots) clamped to [1/4, 4] (derive_next_solution_range).
Under difficulty weight a fork block adds 1 / f (honest blocks add 1).
Reports the probability that the fork is ever heavier within the window (checked every 60 s)
once the honest chain is at least DEPTH blocks past the fork point (Subspace's confirmation depth
of 100 blocks), so that brief early leads of a few blocks do not count.
"""
import sys
import numpy as np

ERA, P = 2016, 1 / 6
STEP = 60  # honest seconds per simulation step
DEPTH = 100

def race(q, v, hours, trials=2000, seed=1):
    rng = np.random.default_rng(seed)
    steps = int(hours * 3600 / STEP)
    hon = np.zeros(trials)
    w_count = np.zeros(trials); w_diff = np.zeros(trials)
    f = np.ones(trials); era_blocks = np.zeros(trials); era_slots = np.zeros(trials)
    won_count = np.zeros(trials, bool); won_diff = np.zeros(trials, bool)
    for _ in range(steps):
        hon += rng.binomial(STEP, P, trials)
        slots = STEP * v
        p = np.minimum(q * f * P, 1.0)
        b = rng.binomial(int(round(slots)), p)
        w_count += b
        w_diff += b / f
        era_blocks += b; era_slots += slots
        done = era_blocks >= ERA
        if done.any():
            factor = np.clip(era_slots[done] / (era_blocks[done] / P), 0.25, 4.0)
            f[done] *= factor
            era_blocks[done] = 0; era_slots[done] = 0
        deep = hon >= DEPTH
        won_count |= deep & (w_count > hon)
        won_diff |= deep & (w_diff > hon)
    return won_count.mean(), won_diff.mean()

if __name__ == '__main__':
    cases = [(0.1, 1.0), (0.1, 1.1), (0.33, 1.1), (0.1, 3.0), (0.2, 2.0), (0.33, 2.0), (0.33, 3.0), (0.5, 1.5), (0.5, 2.5)]
    for hours in (24, 24 * 14):
        print(f'window {hours} h: P(fork ever heavier at depth >= {DEPTH}), block-count weight vs difficulty weight (2,000 runs)')
        for q, v in cases:
            a, b = race(q, v, hours)
            print(f'  q={q:<5} v={v:<4} q*v={q*v:<5.2f} block-count {a:6.3f}   difficulty {b:6.3f}')
