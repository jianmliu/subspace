#!/usr/bin/env python3
"""Per-node event simulation of AIP-7's pending-validity fork choice, second round.

Differences from sim.py (two classes of identical honest nodes):
  * every honest node is simulated on its own, with its own propagation delay
    (uniform 0.5-3 s), its own verdict time, and its own archiving decisions;
  * verdict times and convinced shares come from PoC-4 step 3 (das_testnet/step3/selective*):
    convinced nodes decide 3.4-9.8 s after the block, unconvinced ones get the data, if ever,
    at tau plus their own sampling time (3-10 s);
  * a balancing adversary times its releases per node and places its own blocks on the
    lighter side, to keep the two sides even;
  * several contested blocks, stacked on one chain or placed on separate branches.

Model: blocks are Poisson (mean 6 s). The adversary (share alpha) authors the contested blocks
B_1..B_M. Honest power is split equally among N nodes. A block's signature is the set of
contested blocks among its ancestors. A node's head is the highest block it has seen whose
signature contains only contested blocks it accepts and every contested block it has archived.
Archiving: once a node's head is K = 100 blocks above h(B_j), the node is locked on whether
B_j is in its chain. A split for B_j is two honest nodes locked on different sides.

Rules (as in sim.py):
  R0  AIP-7 as first written: B_j is invalid for good after T_retry = 60 blocks unless available
      before; never archive past a pending block.
  R2  AIP-7 Section 4 now: re-admission after T_retry, the archiving guard with margin m = 6.
"""
import bisect
import csv
import math
import random
import sys

BLOCK = 6.0
K = 100
T_RETRY = 60
MAX_BLOCKS = 700
# PoC-4 step 3, selective scenario: verdict_ms of convinced honest nodes (min 3351, median 8220, max 9792)
VERDICT_LO, VERDICT_HI = 3.4, 9.8


def run(rng, rule, alpha, q, tau, n_nodes=64, strategy='static', m_blocks=1, layout='chain',
        spacing=30.0, margin=6, correlated=False):
    deadline = T_RETRY * BLOCK
    N = n_nodes
    delay = [rng.uniform(0.5, 3.0) for _ in range(N)]
    # contested blocks: creation time and convinced sets
    t_create = [j * spacing for j in range(m_blocks)]
    h_b = [None] * m_blocks
    avail = [[math.inf] * m_blocks for _ in range(N)]  # time (absolute) node i finds B_j available
    order = list(range(N))
    rng.shuffle(order)
    pool = []  # balancing adversary: nodes it may still convince, per j
    for j in range(m_blocks):
        if not correlated or j == 0:
            rng.shuffle(order)
        n_conv = round(q * N)
        conv = order[:n_conv]
        if strategy == 'balance':
            start = n_conv // 2
            pool.append(list(conv[start:]))
            conv = conv[:start]
        else:
            pool.append([])
        cs = set(conv)
        for i in range(N):
            if i in cs:
                avail[i][j] = t_create[j] + rng.uniform(VERDICT_LO, VERDICT_HI)
            elif tau != math.inf:
                avail[i][j] = t_create[j] + tau + rng.uniform(3.0, 10.0)
    # blocks grouped by signature (frozenset -> bitmask int): times and prefix-max heights
    sig_times = {0: [-1.0]}
    sig_pmax = {0: [0]}
    best_real = {0: 0}
    created = 0

    def add_block(t, sig, h):
        if sig not in sig_times:
            sig_times[sig] = []
            sig_pmax[sig] = []
        pm = sig_pmax[sig]
        sig_times[sig].append(t)
        pm.append(max(h, pm[-1]) if pm else h)
        if h > best_real.get(sig, -1):
            best_real[sig] = h

    def seen(sig, t):
        ts = sig_times[sig]
        k = bisect.bisect_right(ts, t) - 1
        return sig_pmax[sig][k] if k >= 0 else -1

    lock = [[None] * m_blocks for _ in range(N)]
    guard = [[False] * m_blocks for _ in range(N)]
    head_sig = [0] * N
    head_h = [0] * N

    def accepts(i, j, t):
        if lock[i][j] is not None:
            return lock[i][j]
        if t >= avail[i][j]:
            if rule == 'R0':
                return avail[i][j] - t_create[j] < deadline
            return True
        return False

    def update(i, t):
        tv = t - delay[i]
        acc = 0
        must = 0
        for j in range(created):
            if accepts(i, j, t):
                acc |= 1 << j
            if lock[i][j]:
                must |= 1 << j
        best_h, best_s = -1, head_sig[i]
        for sig in sig_times:
            if sig & ~acc or (sig & must) != must:
                continue
            h = seen(sig, tv)
            if h > best_h or (h == best_h and sig == head_sig[i]):
                best_h, best_s = h, sig
        head_sig[i], head_h[i] = best_s, best_h
        for j in range(created):
            if lock[i][j] is not None:
                continue
            bit = 1 << j
            hbj = max((seen(s, tv) for s in sig_times if s & bit), default=-1)
            if hbj - K >= h_b[j] and hbj + margin >= best_h:
                guard[i][j] = True
            if best_h - K < h_b[j]:
                continue
            if best_s & bit:
                lock[i][j] = True
                continue
            # archiving past h(B_j) on a branch without B_j
            if not accepts(i, j, t) and t < t_create[j] + deadline and t < avail[i][j]:
                continue  # never archive past a pending block
            if rule == 'R2':
                if guard[i][j]:
                    continue
                if not accepts(i, j, t) and best_h < hbj + margin:
                    continue
            lock[i][j] = False

    t = 0.0
    nblocks = 0
    while nblocks < MAX_BLOCKS:
        # create contested blocks that are due
        while created < m_blocks and t_create[created] <= t:
            j = created
            if layout == 'chain':
                base = max((s for s in best_real if s == (1 << j) - 1), key=lambda s: best_real[s], default=0)
            else:  # parallel: on the best chain without other contested blocks
                base = 0
            h = best_real.get(base, 0) + 1
            h_b[j] = h
            add_block(t_create[j], base | (1 << j), h)
            created += 1
        t += rng.expovariate(1 / BLOCK)
        nblocks += 1
        for i in range(N):
            update(i, t)
        r = rng.random()
        if r < alpha:
            if strategy == 'balance' and created:
                hb = max((h for s, h in best_real.items() if s & 1), default=-1)
                hn = max((h for s, h in best_real.items() if not s & 1), default=-1)
                if hb < hn and pool[0]:
                    i = pool[0].pop()
                    avail[i][0] = min(avail[i][0], t)
                if hb <= hn:
                    sig = max((s for s in best_real if s & 1), key=lambda s: best_real[s])
                else:
                    sig = max((s for s in best_real if not s & 1), key=lambda s: best_real[s])
            else:
                top = (1 << created) - 1 if layout == 'chain' else None
                cands = [s for s in best_real if (top is None or s == top)] or list(best_real)
                sig = max(cands, key=lambda s: (bin(s).count('1'), best_real[s]))
            add_block(t, sig, best_real[sig] + 1)
        else:
            i = rng.randrange(N)
            add_block(t, head_sig[i], head_h[i] + 1)
        if created == m_blocks and all(lock[i][j] is not None for i in range(N) for j in range(m_blocks)):
            break
    splits = sum(1 for j in range(m_blocks)
                 if any(lock[i][j] is True for i in range(N)) and any(lock[i][j] is False for i in range(N)))
    stalled = any(lock[i][j] is None for i in range(N) for j in range(m_blocks))
    stalled_nodes = sum(1 for i in range(N) if any(lock[i][j] is None for j in range(m_blocks)))
    return splits, stalled, stalled_nodes


HEADER = ['table', 'rule', 'strategy', 'alpha', 'q', 'tau_s', 'm', 'layout', 'correlated', 'nodes', 'runs',
          'runs_split', 'contested_split', 'runs_stalled', 'stalled_node_share']


def cell(w, rng, runs, table, rule, alpha, q, tau, strategy='static', m_blocks=1, layout='chain',
         correlated=False, n_nodes=64):
    rs = rst = cs = 0
    sn = 0
    for _ in range(runs):
        s, st, n_st = run(rng, rule, alpha, q, tau, n_nodes, strategy, m_blocks, layout, correlated=correlated)
        rs += s > 0
        cs += s
        rst += st
        sn += n_st
    w.writerow([table, rule, strategy, alpha, q, 'inf' if tau == math.inf else tau, m_blocks, layout,
                correlated, n_nodes, runs, rs, cs, rst, round(sn / (runs * n_nodes), 4)])
    sys.stdout.flush()


def main():
    table = sys.argv[1]
    runs = int(sys.argv[2])
    rng = random.Random(11)
    w = csv.writer(sys.stdout)
    w.writerow(HEADER)
    if table == 'measured':
        # convinced shares measured in PoC-4 step 3: colluding writer (unrecoverable): 0-0.17;
        # recoverable data served to a favoured half: 0.5-0.88, healed by a reconstructor at tau.
        for rule in ('R0', 'R2'):
            for strategy in ('static', 'balance'):
                for alpha in (0.1, 0.25, 0.33):
                    for q in (0.07, 0.17):
                        cell(w, rng, runs, table, rule, alpha, q, math.inf, strategy)
                    for q in (0.5, 0.75, 0.88):
                        for tau in (60, 300, 1200, math.inf):
                            cell(w, rng, runs, table, rule, alpha, q, tau, strategy)
    elif table == 'multi':
        for rule in ('R0', 'R2'):
            for layout in ('chain', 'parallel'):
                for correlated in (False, True):
                    for alpha in (0.1, 0.25, 0.33):
                        for q in (0.17, 0.5, 0.75):
                            for tau in (300, math.inf):
                                cell(w, rng, runs, table, rule, alpha, q, tau, 'static', 3, layout, correlated)


if __name__ == '__main__':
    main()
