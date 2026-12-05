#!/usr/bin/env python3
"""Simulate Bitcoin anchor rules for beacon challenges (proposal Section 5.4.4).

T(r) is the scheduled time of drand round r (genesis + 3 r seconds). MTP(x) is Bitcoin's median
time past at block x: the median of the timestamps of blocks x-10..x. Consensus requires every
block's timestamp to exceed the MTP of its parent, so MTP never decreases along the chain.

Rule HIGH (first attempt): anchor = highest h with MTP(h) <= T - DELTA.
  A block mined after T can still satisfy this, since MTP lags real time, and would then change
  the anchor of a past round: not deterministic.
Rule FIRST (proposed): anchor = lowest h with MTP(h) > T - DELTA.
  Once such a block exists, every lower block is already mined and fails the test, and MTP never
  decreases, so later blocks cannot change the answer. The only risk is availability: the
  crossing block may not be mined yet at T, and validating that round must wait for it.

Model: blocks arrive as a Poisson process with mean 10 minutes, timestamps equal mining times.
For random T reports, per rule and DELTA:
- lookahead: T minus the anchor's mining time, how long before a challenge colluding beacon
  operators would know it (negative: the anchor is mined after T, so nobody knows it at T);
- depth: Bitcoin blocks mined on top of the anchor by time T (reorganization safety);
- for HIGH, the probability that blocks mined after T change the anchor;
- for FIRST, the probability that the anchor is not yet mined at T, and the mean wait if so.
"""
import bisect, random, statistics

def chain(seed, years=3):
    rng = random.Random(seed)
    t, times = 0.0, []
    while t < 60 * 24 * 365 * years:
        t += rng.expovariate(1 / 10); times.append(t)
    mtp = [float('-inf')] * len(times)
    for x in range(10, len(times)):
        mtp[x] = statistics.median(times[x - 10:x + 1])
    for x in range(1, len(mtp)):                 # enforce monotonicity as consensus does
        mtp[x] = max(mtp[x], mtp[x - 1])
    return times, mtp

def run(times, mtp, delta, trials, seed):
    rng = random.Random(seed)
    look_f, depth_f, waits, late_h = [], [], [], 0
    for _ in range(trials):
        T = rng.uniform(times[500], times[-500])
        thr = T - delta
        first = bisect.bisect_right(mtp, thr)          # lowest h with mtp[h] > thr
        mined_by_T = bisect.bisect_right(times, T)     # blocks 0..mined_by_T-1 exist at T
        # rule HIGH on the whole chain versus on blocks mined by T
        high_all = first - 1
        known = [h for h in range(max(0, mined_by_T - 400), mined_by_T) if mtp[h] <= thr]
        if (known[-1] if known else None) != high_all: late_h += 1
        if times[first] > T: waits.append(times[first] - T)
        look_f.append(T - times[first])
        depth_f.append(max(0, mined_by_T - 1 - first))
    look_f.sort(); depth_f.sort()
    q = lambda xs, p: xs[int(p * (len(xs) - 1))]
    return dict(look_med=q(look_f, .5) / 60, look_p99=q(look_f, .99) / 60, look_max=look_f[-1] / 60,
                depth_med=q(depth_f, .5), depth_p01=q(depth_f, .01),
                late_high=late_h / trials, wait_p=len(waits) / trials,
                wait_mean=(statistics.mean(waits) if waits else 0.0))

if __name__ == '__main__':
    times, mtp = chain(1)
    print('DELTA | FIRST: lookahead median / p99 / max (h) | depth median / p1 | anchor not mined at T: probability, mean wait (min) | HIGH: late change')
    for d in (60, 120, 180, 240, 300):
        r = run(times, mtp, d, 300_000, d)
        print(f'{d/60:3.0f} h | {r["look_med"]:5.2f} / {r["look_p99"]:5.2f} / {r["look_max"]:5.2f} | '
              f'{r["depth_med"]:3d} / {r["depth_p01"]:3d} | {r["wait_p"]:.1e}, {r["wait_mean"]:5.1f} | {r["late_high"]:.1e}')
