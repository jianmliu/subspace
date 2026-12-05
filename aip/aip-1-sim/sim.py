#!/usr/bin/env python3
"""Economic simulation of AIP-1 (stake-weighted vote rewards) on sampled Autonomys mainnet data.

Usage: python3 -I sim.py BLOCKS.jsonl [BALANCES.json]

BLOCKS.jsonl: one record per sampled block, from fetch.py: {"n", "votes": [[address, reward]],
"author", "block_reward"}. BALANCES.json (optional): {address: free balance in AI3}.

Model
- Each reward address a has a space share p_a, estimated from its share of all sampled solutions
  (votes plus authored blocks).
- A simulated block draws its vote count from the sampled vote counts and its voters with
  replacement in proportion to p_a. Every vote carries the pool share V_R (the median sampled vote
  reward, 90% of the reference subsidy; the 10% proposer tax is outside the pool).
- Rules:
  R0  today: every vote pays V_R.
  R1  AIP-1 v0.1 as in the proof of concept: weight = min(stake, MAX) if stake >= MIN, else 0; the
      block's pool (votes x V_R) is split by weight; if no voter has weight, nothing is paid.
  R2  proposed v0.2: share = alpha / n + (1 - alpha) * w / sum(w) (falls back to equal split if
      sum(w) = 0), with w the stake per vote, capped: w = min(stake / E[votes of a over N blocks], k).
      Weight applies to each vote, so it must be a density: an absolute cap would still give a
      large farmer more weight per vote.
- Stake scenarios: (a) every address stakes its whole free balance (from BALANCES.json), an upper
  bound on participation by current holders; (b) a fraction f of addresses, chosen at random,
  stakes 30 or 365 days of its own R0 vote income. R2 gives full weight at a stake of one year of
  the address's own vote income (k = 365 x the vote reward, N = one day).
Reports income relative to R0 by group, the share of the vote pool that moves, unpaid issuance,
the return on stake, Gini coefficients, and an identity-splitting test.
"""
import gzip, json, random, statistics, sys
from collections import Counter, defaultdict

BLOCKS_PER_DAY = 14_400          # 6-second blocks on average (slot 1 s, probability 1/6)
SIM_BLOCKS = 60_000

def gini(xs):
    xs = sorted(x for x in xs)
    n, s = len(xs), sum(xs)
    if s == 0: return 0.0
    cum = sum((i + 1) * x for i, x in enumerate(xs))
    return (2 * cum) / (n * s) - (n + 1) / n

def load(path):
    f = gzip.open(path, 'rt') if path.endswith('.gz') else open(path)
    B = [json.loads(l) for l in f if l.strip()]
    sol = Counter()
    for b in B:
        for a, _ in b['votes']: sol[a] += 1
        if b['author']: sol[b['author']] += 1
    vr = [r for b in B for _, r in b['votes']]
    nv = [len(b['votes']) for b in B]
    return B, sol, statistics.median(vr) / 1e18 if vr else 0.0, nv

def simulate(addrs, p, nv, VR, rule, stake, MIN=0.0, MAX=float('inf'), alpha=0.0, k=None, N=BLOCKS_PER_DAY,
             seed=7, blocks=SIM_BLOCKS, split=None):
    """Returns per-address income per block (AI3) and unpaid amount per block."""
    rng = random.Random(seed)
    mean_votes = sum(nv) / len(nv)
    def weight(a):
        st = stake.get(a, 0.0)
        if st < MIN or st <= 0: return 0.0
        if rule == 'R2':
            return min(st / (p[a] * mean_votes * N), k)
        return min(st, MAX)
    W = {a: weight(a) for a in addrs}
    inc = defaultdict(float); unpaid = 0.0
    weights_list = [p[a] for a in addrs]
    for _ in range(blocks):
        n = rng.choice(nv)
        if n == 0: continue
        voters = rng.choices(addrs, weights=weights_list, k=n)
        pool = n * VR
        if rule == 'R0':
            for v in voters: inc[v] += VR
            continue
        ws = [W[v] for v in voters]; tw = sum(ws)
        if rule == 'R1':
            if tw == 0: unpaid += pool; continue
            for v, w in zip(voters, ws): inc[v] += pool * w / tw
        else:
            for v, w in zip(voters, ws):
                inc[v] += pool * (alpha / n + ((1 - alpha) * w / tw if tw > 0 else (1 - alpha) / n))
    return {a: inc[a] / blocks for a in addrs}, unpaid / blocks

def report(name, addrs, p, base, inc, unpaid, stake, total_pool):
    staked = [a for a in addrs if stake.get(a, 0) > 0]
    unstaked = [a for a in addrs if stake.get(a, 0) <= 0]
    def rel(group):
        b = sum(base[a] for a in group); x = sum(inc[a] for a in group)
        return x / b if b else float('nan')
    moved = sum(abs(inc[a] - base[a]) for a in addrs) / 2
    extra = sum(inc[a] - base[a] for a in staked)
    st = sum(stake[a] for a in staked)
    apr = extra * BLOCKS_PER_DAY * 365 / st if st else float('nan')
    # per-terabyte fairness among stakers: income per unit space, top decile vs bottom half by space
    by_size = sorted(staked, key=lambda a: p[a])
    if len(by_size) >= 20:
        lo = by_size[:len(by_size) // 2]; hi = by_size[-max(1, len(by_size) // 10):]
        per = lambda g: sum(inc[a] for a in g) / sum(p[a] for a in g)
        fair = per(hi) / per(lo)
    else:
        fair = float('nan')
    print(f'  {name}: staked addresses {len(staked)} ({sum(p[a] for a in staked):.0%} of space): income x{rel(staked):.2f}; '
          f'unstaked x{rel(unstaked):.2f}; pool moved {moved / total_pool:.0%}; unpaid {unpaid / total_pool:.0%}; '
          f'extra return on stake {apr:.1%}/yr; largest stakers earn {fair:.2f} x per TB of small stakers; income Gini {gini(inc.values()):.3f} (space {gini(p.values()):.3f})')

def main():
    B, sol, VR, nv = load(sys.argv[1])
    bal = json.load(open(sys.argv[2])) if len(sys.argv) > 2 else {}
    addrs = sorted(sol); tot = sum(sol.values())
    p = {a: sol[a] / tot for a in addrs}
    top = sorted(p.values(), reverse=True)
    print(f'{len(B)} sampled blocks, {tot} solutions, {len(addrs)} reward addresses; vote reward {VR:.4f} AI3; '
          f'votes per block mean {statistics.mean(nv):.2f}, median {statistics.median(nv)}; '
          f'top 1 / 10 / 100 addresses hold {top[0]:.1%} / {sum(top[:10]):.1%} / {sum(top[:100]):.1%} of solutions')
    br = [b['block_reward'] / 1e18 for b in B if b['block_reward']]
    mv = statistics.mean(nv)
    print(f'per block: block reward (incl. proposer tax) mean {statistics.mean(br):.4f} AI3, votes {mv:.2f} x {VR:.4f} = {mv * VR:.4f} AI3; '
          f'voters receive {mv * VR / (mv * VR + statistics.mean(br)):.0%} of farming rewards')
    base, _ = simulate(addrs, p, nv, VR, 'R0', {})
    total_pool = sum(base.values())
    daily = {a: base[a] * BLOCKS_PER_DAY for a in addrs}
    annual = {a: daily[a] * 365 for a in addrs}
    if bal:
        held = sum(1 for a in addrs if bal.get(a, 0) >= annual[a])
        print(f'balances: {len(bal)} addresses hold {sum(bal.get(a, 0) for a in addrs):,.0f} AI3 free; '
              f'{held} of {len(addrs)} hold at least one year of their own vote income')
    scenarios = []
    if bal:
        scenarios.append(('(a) every address stakes its whole free balance', {a: bal.get(a, 0.0) for a in addrs}))
    for days in (30, 365):
        for f in (0.1, 0.3, 0.6):
            rng = random.Random(int(f * 100) + days)
            st = {a: (days * daily[a] if rng.random() < f else 0.0) for a in addrs}
            scenarios.append((f'(b) {f:.0%} of addresses stake {days} days of their own vote income', st))
    K = 365 * VR   # full weight at a stake of one year of the address's own vote income
    for title, stake in scenarios:
        print(title)
        inc, un = simulate(addrs, p, nv, VR, 'R1', stake, MIN=1.0)
        report('R1 PoC (MIN 1 AI3, no cap)', addrs, p, base, inc, un, stake, total_pool)
        for alpha in (0.5, 0.8):
            inc, un = simulate(addrs, p, nv, VR, 'R2', stake, MIN=1.0, alpha=alpha, k=K)
            report(f'R2 alpha {alpha}', addrs, p, base, inc, un, stake, total_pool)

if __name__ == '__main__':
    main()
