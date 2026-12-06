#!/usr/bin/env python3
"""AIP-2 timestamp fees: what must a relayer pay to land each era's commitment by its deadline?

Era `e` is timely if its commitment is in a Bitcoin block `b` with MTP(b) <= T_end + S. The relayer
posts 10 minutes after the era ends. For every era window in each period of real blocks, the
candidate blocks are those that arrive after posting and still satisfy the MTP bound (as in
../shadow/timestamp_timeliness.py). A transaction paying fee rate f is taken to be included in
candidate block b if f >= thr(b), where

  thr(b) = max(F, 10th-percentile fee rate of b)   for blocks with at least 50 transactions,
           infinity                                for smaller blocks (empty or near-empty).

If the 10th percentile lies below the relay floor P in force at the time (1 sat/vB before 2025,
0.1 sat/vB in the recent period), those transactions were zero-fee or prioritised out of band
(about one block a day in Dec 2017 has a 10th percentile of 0), and the next percentile (25th, 50th,
...) at or above P is used instead.

F is the minimum relay fee rate (1 sat/vB, or 0.1 sat/vB since Bitcoin Core 29.1/30). The 10th
percentile is used rather than the minimum because a block's minimum is often a CPFP parent, a
miner's own payout or an out-of-band (accelerated) transaction, which a relayer paying that rate
could not count on. The minimum is reported as an optimistic variant.

Strategies, all with a 237 vB transaction (1 P2TR input; see tx_vsize.py) plus the 330-sat dust:
  oracle   - the lowest rate that would have made it by the deadline: min thr over the window.
             A lower bound; needs hindsight.
  patient  - deployable, uses the slack: start at the lowest thr of the 144 blocks before posting
             (`low`); after every block, raise the bid by RBF along a geometric ramp from `low` to
             1.2 x the median thr of the last 6 blocks, reached at wall-clock T + S (about an hour
             of blocks before the MTP deadline); past that, at least the median of the last 6
             blocks' median fee rates. Uses only information available at the time.
  next     - no use of slack: pay the median fee rate of the first block after posting
             (what a "next block" wallet estimate pays).
Caps C bound the bid of `patient` (and are compared with the oracle rate): a capped relayer
misses an era if no candidate block has thr <= its bid.

Eras are sampled at four phases (every 50.4 min) to use the data fully; per-commitment statistics
are over these windows. Cost per year assumes 365.25 * 86400 / 12096 = 2,609 commitments.

Usage: python3 -I fee_windows.py DATA_DIR
"""
import bisect, gzip, json, math, os, statistics, sys, time


def load_json(path):
    """Reads PATH, or PATH.gz as committed in the repository."""
    if not os.path.exists(path) and os.path.exists(path + '.gz'):
        return json.load(gzip.open(path + '.gz', 'rt'))
    return json.load(open(path))

ERA = 12096
VSIZE = 237
DUST = 330
PER_YEAR = 365.25 * 86400 / ERA
FULL_WU = 3_900_000
MIN_TXS = 50          # smaller blocks (empty or near-empty, often mined before a template) are not counted as chances
PERIODS = [('2017_12', 'Dec 2017 peak'), ('2021_04', 'Apr-May 2021 peak'), ('2023_05', 'May 2023 BRC-20'),
           ('2024_04', 'Apr 2024 halving'), ('recent60', 'last 60 days')]
S_HOURS = (1, 3, 6, 12)
CAPS = (10, 50, 200, 1000)
REWARDS = (2_000, 5_000, 20_000, 50_000, 100_000, 250_000, 400_000)   # sats, for the coverage table
INF = math.inf

def q(xs, p):
    s = sorted(xs)
    return s[min(len(s) - 1, int(p * len(s)))]

def thr(r, F, mode, P):
    """Inclusion threshold of block r. P is the relay floor of the period: lower percentiles are
    out-of-band (zero-fee or prioritised) transactions, so the next percentile at or above P is used."""
    fr = r.get('feeRange')
    if not fr or (r.get('tx_count') or 0) < MIN_TXS:
        return INF
    pts = fr[1:6] if mode == 'p10' else fr[0:6]
    return max(F, next((x for x in pts if x >= P - 1e-9), fr[5]))

def windows(rows, F, mode, S, price, P, cap=INF):
    """Yield one dict per era window."""
    mtp = [r['mtp'] for r in rows]
    arrival, m = [], 0
    for r in rows:
        m = max(m, r['time']); arrival.append(m)
    th = [thr(r, F, mode, P) for r in rows]
    med = [max(F, r.get('medianFee') or 0) for r in rows]
    t0, t1 = rows[0]['time'] + 86400, rows[-1]['time'] - 14 * 3600
    T = t0
    while T < t1:
        post = T + 600
        a = bisect.bisect_right(arrival, post)
        b = bisect.bisect_right(mtp, T + S)
        cands = range(a, b)
        oracle = min((th[j] for j in cands), default=INF)
        nxt = med[a] if a < b else INF
        h0 = bisect.bisect_right(arrival, post - 86400)
        bid = min(cap, min((th[j] for j in range(max(h0, a - 144), a)), default=F))
        low, pat = bid, INF
        for j in cands:
            frac = (arrival[j - 1] - post) / (T + S - post)    # share of the ramp elapsed when block j is mined
            recent = [x for x in th[max(0, j - 6):j] if x < INF] or [F]
            high = 1.2 * statistics.median(recent)              # 1.2 x the recent inclusion level (last 6 blocks)
            if frac >= 1:                                       # past the ramp: the recent median fee rate
                high = max(high, statistics.median(med[max(0, j - 6):j]))
            target = low * (max(high, low) / low) ** min(1, max(0, frac))
            bid = min(cap, max(bid, target))                   # RBF only raises the bid
            if th[j] <= bid:
                pat = bid; break
        day = str(int(T) - int(T) % 86400)
        yield dict(T=T, n=len(cands), oracle=oracle, patient=pat, next=nxt, usd=price.get(day))
        T += ERA / 4

def fmt_rate(x):
    return 'miss' if x == INF else (f'{x:.2f}' if x < 10 else f'{x:.0f}')

def summarize(ws, key):
    rates = [w[key] for w in ws]
    ok = [w for w in ws if w[key] < INF]
    sats = [w[key] * VSIZE + DUST for w in ok]
    usd = [(w[key] * VSIZE + DUST) * w['usd'] / 1e8 for w in ok if w['usd']]
    return dict(miss=len(ws) - len(ok), med=q(rates, .5), p90=q(rates, .9), p99=q(rates, .99), max=max(rates),
                sats_med=q(sats, .5), sats_p99=q(sats, .99), sats_max=max(sats), sats_mean=statistics.mean(sats),
                usd_med=q(usd, .5), usd_p99=q(usd, .99), usd_max=max(usd), usd_mean=statistics.mean(usd))

def longest_starvation(rows, F, mode, C, P):
    """Longest time between arrivals of consecutive blocks whose thr <= C (hours)."""
    arrival, m, last, worst = [], 0, None, 0
    for r in rows:
        m = max(m, r['time'])
        if thr(r, F, mode, P) <= C:
            if last is not None:
                worst = max(worst, m - last)
            last = m
    return worst / 3600

def main(data):
    now = json.load(open(os.path.join(data, 'price_now.json')))['USD']
    print(f'tx vsize {VSIZE} vB (1 P2TR input) + {DUST} sats dust; {PER_YEAR:.0f} commitments a year; '
          f'BTC/USD now {now:,}; costs in USD use the daily price of the era day (mempool.space)')
    print('inclusion threshold: 10th-percentile fee rate of blocks with >= 50 txs (next percentile if below the '
          'relay floor of the period); rates in sat/vB; S deadline by MTP; post 10 min after era end\n')
    for name, desc in PERIODS:
        path = os.path.join(data, f'blocks_{name}.json')
        if not (os.path.exists(path) or os.path.exists(path + '.gz')):
            print(f'## {desc}: no data\n'); continue
        rows = [r for r in load_json(path)]
        price = {k: v for k, v in json.load(open(os.path.join(data, f'price_{name}.json'))).items() if v}
        ps = sorted(price.values())
        full = sum((r.get('weight') or 0) >= FULL_WU for r in rows) / len(rows)
        p10 = [r['feeRange'][1] for r in rows if r.get('feeRange') and (r.get('tx_count') or 0) > 1]
        sub1 = sum(r['feeRange'][0] < 1 for r in rows if r.get('feeRange') and (r.get('tx_count') or 0) > 1) / len(rows)
        print(f'## {desc} ({name}): {len(rows)} blocks, heights {rows[0]["height"]}-{rows[-1]["height"]}, '
              f'{(rows[-1]["time"] - rows[0]["time"]) / 86400:.1f} days; full blocks {full:.0%}; '
              f'block p10 fee rate median {q(p10, .5):.2f}, p90 {q(p10, .9):.1f}, max {max(p10):.0f} sat/vB; '
              f'blocks with min fee rate < 1 sat/vB: {sub1:.0%}; BTC/USD {ps[0]:,.0f}-{ps[-1]:,.0f} (median {q(ps, .5):,.0f})')
        P = 0.1 if name == 'recent60' else 1.0     # relay floor in force in the period
        floors = (1.0, 0.1) if name == 'recent60' else (1.0,)
        for F in floors:
            print(f'  minimum relay fee F = {F} sat/vB')
            print(f'  {"S":>4} {"eras":>5} {"strategy":>8} {"miss":>4} | rate med  p90  p99  max | '
                  f'sats med  p99  max | USD med   p99   max | per year: sats(mean)  USD(mean)  USD@now')
            for S_h in S_HOURS:
                ws = list(windows(rows, F, 'p10', S_h * 3600, price, P))
                for key in ('oracle', 'patient', 'next'):
                    s = summarize(ws, key)
                    print(f'  {S_h:>3}h {len(ws):>5} {key:>8} {s["miss"]:>4} | {fmt_rate(s["med"]):>8} {fmt_rate(s["p90"]):>4} '
                          f'{fmt_rate(s["p99"]):>4} {fmt_rate(s["max"]):>4} | {s["sats_med"]:>8,.0f} {s["sats_p99"]:>7,.0f} '
                          f'{s["sats_max"]:>7,.0f} | {s["usd_med"]:>6.2f} {s["usd_p99"]:>6.2f} {s["usd_max"]:>6.2f} | '
                          f'{s["sats_mean"] * PER_YEAR:>14,.0f} {s["usd_mean"] * PER_YEAR:>10,.0f} '
                          f'{s["sats_mean"] * PER_YEAR * now / 1e8:>8,.0f}')
                wm = list(windows(rows, F, 'min', S_h * 3600, price, P))
                om = [w['oracle'] for w in wm]
                print(f'  {"":>4} optimistic threshold (block minimum): oracle rate median {fmt_rate(q(om, .5))}, '
                      f'p99 {fmt_rate(q(om, .99))}, max {fmt_rate(max(om))}')
            # cap / fee-starvation view
            for C in CAPS:
                line = []
                for S_h in S_HOURS:
                    ws = list(windows(rows, F, 'p10', S_h * 3600, price, P, cap=C))
                    om = sum(w['oracle'] > C for w in ws)
                    pm = sum(w['patient'] == INF for w in ws)
                    line.append(f'S={S_h}h oracle {om}, patient {pm}')
                print(f'  cap {C:>3} sat/vB, eras missed of {len(ws)}: ' + '; '.join(line) +
                      f'; longest gap between blocks with thr <= cap: {longest_starvation(rows, F, "p10", C, P):.1f} h')
            # reward coverage: share of eras whose commitment costs at most R (patient strategy)
            for S_h in (3, 6):
                ws = list(windows(rows, F, 'p10', S_h * 3600, price, P))
                cost = [w['patient'] * VSIZE + DUST for w in ws]
                cov = ', '.join(f'{R // 1000}k {sum(c <= R for c in cost) / len(cost):.1%}' for R in REWARDS)
                print(f'  reward coverage, patient, S={S_h}h (share of eras costing <= R sats): {cov}')
        print()
    print('## Cost to an attacker of fee-starving one era (keeping every block in the window above the bid)')
    for bid in (50, 200, 1000, 1500):
        for S_h in (3, 6):
            blocks = 6 * (S_h + 1)                 # about S + 1 h of blocks before the MTP deadline
            btc = blocks * 1_000_000 * bid / 1e8   # fill each block's ~1 MvB at the bid
            print(f'  relayer bid {bid:>4} sat/vB, S = {S_h} h: ~{blocks} blocks x 1 MvB x {bid} = {btc:,.0f} BTC '
                  f'(${btc * now / 1e6:,.1f} M at today\'s price), per era delayed')
    print()
    history(data)

def history(data):
    """Context: mempool.space all-history aggregate (about one point per day, averages of block percentiles)."""
    path = os.path.join(data, 'fee_rates_all.json')
    if not (os.path.exists(path) or os.path.exists(path + '.gz')):
        return
    d = [x for x in load_json(path) if x['timestamp'] >= 1483228800]       # since 1 Jan 2017
    print(f'## Long-run context: mempool.space daily aggregate since 2017 ({len(d)} points, integer sat/vB, '
          f'average of the blocks\' 10th percentile)')
    for C in (10, 50, 100, 200):
        days = [x for x in d if x['avgFee_10'] > C]
        print(f'  points with average 10th percentile > {C:>3} sat/vB: {len(days):>4} ({len(days) / len(d):.1%})'
              + (f', last {time.strftime("%Y-%m-%d", time.gmtime(days[-1]["timestamp"]))}' if days else ''))
    top = sorted(d, key=lambda x: -x['avgFee_10'])[:5]
    print('  highest: ' + ', '.join(f'{time.strftime("%Y-%m-%d", time.gmtime(x["timestamp"]))} '
                                    f'{x["avgFee_10"]}' for x in top))

if __name__ == '__main__':
    main(sys.argv[1])
