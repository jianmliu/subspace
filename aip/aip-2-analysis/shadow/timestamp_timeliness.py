#!/usr/bin/env python3
"""AIP-2 shadow mode, part 4: can each era's Bitcoin timestamp be included in time, on real headers?

Era `e` is timely if its commitment is in a Bitcoin block `b` with MTP(b) ≤ T(end of era) + S. The
commitment can be posted once the era's last block is archived, about 100 blocks (10 minutes) later.
For every era end in the window this counts the Bitcoin blocks that arrive after posting and still
satisfy the MTP bound: the number of chances to get the transaction included, which is the margin
against fee spikes and censorship.

Usage: python3 -I timestamp_timeliness.py HEADERS.json [ERA_SECONDS=12096]
"""
import bisect, json, statistics, sys

def main(path, era=12096):
    rows = json.load(open(path))
    mtp = [r['mtp'] for r in rows]
    arrival, m = [], 0
    for r in rows:
        m = max(m, r['time']); arrival.append(m)
    t0, t1 = rows[0]['time'] + 8 * 3600, rows[-1]['time'] - 12 * 3600
    for S_h in (3, 6):
        S = S_h * 3600
        chances, first_wait = [], []
        T = t0
        while T < t1:
            post = T + 600
            a = bisect.bisect_right(arrival, post)            # first block arriving after posting
            b = bisect.bisect_right(mtp, T + S)                # blocks with MTP ≤ T + S end here
            chances.append(max(0, b - a))
            if a < len(rows):
                first_wait.append(arrival[a] - post)
            T += era
        q = lambda xs, p: sorted(xs)[min(len(xs) - 1, int(p * len(xs)))]
        print(f'S = {S_h} h over {len(chances)} eras: Bitcoin blocks available for inclusion median {statistics.median(chances):.0f}, '
              f'1st percentile {q(chances, 0.01)}, min {min(chances)}; eras with no chance: {sum(c == 0 for c in chances)}; '
              f'eras with fewer than 6 chances: {sum(c < 6 for c in chances)}; wait for the first block after posting: median '
              f'{statistics.median(first_wait) / 60:.1f} min, max {max(first_wait) / 60:.1f} min')

if __name__ == '__main__':
    main(sys.argv[1], *map(int, sys.argv[2:3]))
