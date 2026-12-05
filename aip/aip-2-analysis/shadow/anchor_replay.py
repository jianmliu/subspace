#!/usr/bin/env python3
"""AIP-2 shadow mode, part 2: replay the Bitcoin anchor rule on real Bitcoin headers.

Usage: python3 -I anchor_replay.py HEADERS.json

anchor(r) = lowest height h with MTP(h) > T(r) − Δ. For every drand round in the window, this reports:
- the anchor's depth below the Bitcoin tip known at T(r);
- how far ahead colluding beacon signers could compute the challenge: T(r) − arrival(anchor(r));
- rounds that would have to wait because the anchor block had not arrived by T(r).

Arrival of a block is approximated by the running maximum of block timestamps up to it, since
first-seen times are not public. Timestamps can be off by up to about two hours, so per-round
figures are approximate; the distribution over 60 days is what matters.
"""
import bisect, json, statistics, sys

GENESIS, PERIOD = 1692803367, 3

def main(path):
    rows = json.load(open(path))
    hs = [r['height'] for r in rows]
    mtp = [r['mtp'] for r in rows]
    arrival, m = [], 0
    for r in rows:
        m = max(m, r['time']); arrival.append(m)
    nondecreasing = sum(b < a for a, b in zip(mtp, mtp[1:]))
    print(f'{len(rows)} headers {hs[0]}-{hs[-1]}, {(rows[-1]["time"] - rows[0]["time"]) / 86400:.1f} days; '
          f'MTP decreases: {nondecreasing}; timestamps out of order: {sum(b["time"] < a["time"] for a, b in zip(rows, rows[1:]))}')
    t0 = rows[0]['time'] + 8 * 3600
    t1 = rows[-1]['time'] - 3 * 3600
    r0, r1 = (t0 - GENESIS) // PERIOD, (t1 - GENESIS) // PERIOD
    for delta_h in (2, 4, 6):
        delta = delta_h * 3600
        depths, ahead, waits = [], [], []
        for r in range(r0, r1):
            T = GENESIS + PERIOD * r
            i = bisect.bisect_right(mtp, T - delta)          # lowest index with mtp > T − Δ
            if i >= len(rows):
                break
            tip = bisect.bisect_right(arrival, T) - 1        # highest block arrived by T
            if arrival[i] > T:
                waits.append(arrival[i] - T)
            else:
                depths.append(tip - i + 1)
                ahead.append(T - arrival[i])
        n = len(depths) + len(waits)
        q = lambda xs, p: sorted(xs)[min(len(xs) - 1, int(p * len(xs)))]
        print(f'Δ = {delta_h} h over {n:,} rounds: anchor depth median {statistics.median(depths):.0f}, '
              f'1st percentile {q(depths, 0.01)}, min {min(depths)}; colluding lookahead median {statistics.median(ahead) / 3600:.2f} h, '
              f'99th percentile {q(ahead, 0.99) / 3600:.2f} h, max {max(ahead) / 3600:.2f} h; '
              f'rounds waiting for the anchor: {len(waits)} ({len(waits) / n:.2e})'
              + (f', longest wait {max(waits) / 60:.1f} min' if waits else ''))

if __name__ == '__main__':
    main(sys.argv[1])
