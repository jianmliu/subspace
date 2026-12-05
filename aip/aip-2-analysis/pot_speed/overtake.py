#!/usr/bin/env python3
"""Private-fork overtaking time in Subspace when the attacker's proof of time is v times faster.

Model (see proposal Section 5.4.4, "Speed advantage"):
- Fork weight is the sum of (MAX - solution_range) per block (subspace-verification
  calculate_block_fork_weight). The solution range is about MAX / 2^30 or less on a network of
  petabytes, so each block weighs almost exactly MAX and fork choice is effectively block count.
- The honest chain makes 1/6 block per slot (SLOT_PROBABILITY) at 1 slot per second.
- The attacker forks at time 0 with space share q = attacker space / honest space, starting from
  the honest solution range, so it makes q/6 blocks per slot; it runs v slots per honest second.
- Each era of 2,016 fork blocks rescales its rate by the slot ratio, clamped to 4x
  (derive_next_solution_range), up to the target 1/6 per slot.
Prints the honest-time hours until the fork has more blocks than the honest chain.
"""
import sys

ERA, TARGET = 2016, 1 / 6

def overtake_hours(q, v, max_hours=24 * 365):
    t = 0.0                      # honest seconds
    fork_blocks = 0.0
    rate = q * TARGET            # fork blocks per fork slot
    while t < max_hours * 3600:
        # time to finish the current fork era
        era_time = ERA / (rate * v)
        # does the fork overtake during this era? fork(t+dt) = fork + rate v dt, honest = (t+dt)/6
        gain = rate * v - TARGET
        if gain > 0:
            dt = (t * TARGET - fork_blocks) / gain
            if dt <= era_time:
                return (t + max(dt, 0)) / 3600
        t += era_time
        fork_blocks += ERA
        rate = min(rate * 4, TARGET) if rate * 4 < TARGET or rate < TARGET else TARGET
    return None

def overtake_hours_difficulty_weighted(q, v):
    """Same race if fork weight counted expected work (proportional to 1 / solution range):
    easing then adds no weight per second, and the fork overtakes at once iff q * v > 1."""
    return 0.0 if q * v > 1 else None

if __name__ == '__main__':
    qs = [0.05, 0.1, 0.2, 0.33, 0.5, 0.8]
    vs = [1.0, 1.1, 1.25, 1.5, 2.0, 3.0, 4.0]
    print('hours until a private fork has more blocks than the honest chain (None: never within a year)')
    print('q \\ v  ' + ''.join(f'{v:>9}' for v in vs))
    for q in qs:
        row = []
        for v in vs:
            h = overtake_hours(q, v)
            row.append(f'{h:9.1f}' if h is not None else '    never')
        print(f'{q:<6} ' + ''.join(row))
    print('with difficulty-weighted fork choice the fork wins only if q * v > 1, e.g. v = 2 needs q > 0.5 '
          '(one third of all space), v = 3 needs q > 0.33 (one quarter)')
