#!/usr/bin/env python3
"""Event simulation of AIP-7's pending-validity fork choice (AIP-7 Section 4, open question 3).

One block B carries mark_live for a blob that only some honest nodes find available.
Honest nodes form two classes with identical views inside a class:
  C (convinced, share q of honest power): B valid for them from the start;
  U (unconvinced, share 1-q): B pending until the blob becomes available to them at
  time tau (adversary release or reconstruction; inf = never), or invalid after T_retry.
The adversary (share alpha of all power) authors B and always builds on B's side.
Blocks are Poisson (mean 6 s); a class sees blocks created at least d seconds ago.
Fork choice: longest valid chain; a pending block gets no weight and is not built on.
Archiving: a node archives the block K below its head; once a block at height >= h(B)
is archived the node is locked to that side (irreversible).

Rules compared:
  R0  AIP-7 as written: after T_retry B is invalid for good; archiving otherwise normal
      (never past a pending block).
  R1  AIP-7 plus (a) re-admission: after T_retry, B is invalid for fork choice but the
      node keeps sampling and re-admits B when it becomes available, unless it has
      already archived the other side; and (b) an archiving guard: a node does not
      archive past h(B) on its side while it knows a heavier chain that it rejects only
      for availability.
"""
import csv
import math
import random
import sys

BLOCK = 6.0
K = 100
T_RETRY = 60
MAX_BLOCKS = 1500


def run(alpha, q, tau, rule, d, rng, margin=6, t_retry=T_RETRY):
    pa, pc = alpha, (1 - alpha) * q  # remaining power: U
    deadline = t_retry * BLOCK
    blocks = [(0.0, 'B', 1)]  # (time, side, height); P is height 0 on both sides
    pm = [(1, 0)]  # prefix max heights (B side, N side)
    tips = {'B': 1, 'N': 0}
    lock = {'C': None, 'U': None}
    pref = {'C': 'B', 'U': 'N'}
    lock_time = {'C': None, 'U': None}
    last_disagree = 0.0
    b_archivable = [False]  # U has seen the B chain at archiving depth while not behind
    t = 0.0

    def view(t):
        i = len(blocks) - 1
        while i >= 0 and blocks[i][0] > t - d:
            i -= 1
        return pm[i] if i >= 0 else (0, 0)

    def accepts(cls, t):
        if cls == 'C':
            return True
        if lock['U'] == 'N':
            return False
        if t >= tau:
            if rule in ('R0', 'R0g'):
                return tau < deadline  # released in time
            return True
        return False

    def step(cls, t, hb, hn):
        """Update class preference and lock at time t; return (side, height)."""
        if lock[cls]:
            side = lock[cls]
        elif accepts(cls, t):
            if hb > hn:
                side = 'B'
            elif hn > hb:
                side = 'N'
            else:
                side = pref[cls]
        else:
            side = 'N'
        pref[cls] = side
        h = hb if side == 'B' else hn
        if cls == 'U' and hb - K >= 1 and hb + margin >= hn:
            b_archivable[0] = True
        if lock[cls] is None and h - K >= 1:
            ok = True
            if side == 'N' and cls == 'U' and rule == 'R2' and b_archivable[0]:
                ok = False  # a convinced node may have archived the B side: never archive past h(B)
            elif side == 'N' and cls == 'U' and not accepts('U', t):
                pending = t < deadline and not (t >= tau)
                if pending:
                    ok = False  # never archive past a pending block
                elif rule in ('R1', 'R2', 'R0g') and hn < hb + margin:
                    ok = False  # archiving guard: lead the rejected chain by `margin`
            if ok:
                lock[cls] = side
                lock_time[cls] = t
        return side, h

    n = 0
    while n < MAX_BLOCKS:
        t += rng.expovariate(1 / BLOCK)
        n += 1
        hb, hn = view(t)
        sc, _ = step('C', t, hb, hn)
        su, _ = step('U', t, hb, hn)
        if sc != su:
            last_disagree = t
        r = rng.random()
        if r < pa:
            side, h = 'B', tips['B']
        elif r < pa + pc:
            side = sc
            h = hb if side == 'B' else hn
        else:
            side = su
            h = hb if side == 'B' else hn
        blocks.append((t, side, h + 1))
        b, nn = pm[-1]
        pm.append((max(b, h + 1), nn) if side == 'B' else (b, max(nn, h + 1)))
        tips[side] = max(tips[side], h + 1)
        if lock['C'] and lock['U']:
            break
    if lock['C'] and lock['U']:
        outcome = 'agree-B' if lock['C'] == lock['U'] == 'B' else (
            'agree-N' if lock['C'] == lock['U'] else 'split')
    else:
        outcome = 'stalled'
    return outcome, last_disagree, lock_time['C'], lock_time['U']


def cell(w, rng, runs, rule, alpha, q, tau, d=1.0, margin=6, t_retry=T_RETRY):
    res = [run(alpha, q, tau, rule, d, rng, margin, t_retry) for _ in range(runs)]
    cnt = {o: 0 for o in ('agree-B', 'agree-N', 'split', 'stalled')}
    for o, *_ in res:
        cnt[o] += 1
    dur = sorted(r[1] for r in res)
    ul = sorted(r[3] / BLOCK for r in res if r[3] is not None)
    w.writerow([rule, alpha, q, 'inf' if tau == math.inf else tau, d, margin, t_retry, runs,
                cnt['agree-B'], cnt['agree-N'], cnt['split'], cnt['stalled'],
                round(dur[len(dur) // 2], 1), round(dur[int(len(dur) * 0.99)], 1),
                round(ul[len(ul) // 2], 1) if ul else ''])
    sys.stdout.flush()


HEADER = ['rule', 'alpha', 'q', 'tau_s', 'delay_s', 'margin', 't_retry', 'runs', 'agree_B',
          'agree_N', 'split', 'stalled', 'split_dur_median_s', 'split_dur_p99_s',
          'U_lock_median_blocks']


def main():
    table = sys.argv[1]
    runs = int(sys.argv[2])
    rng = random.Random(7)
    w = csv.writer(sys.stdout)
    w.writerow(HEADER)
    if table == 'grid':  # rules x adversary x convinced share x availability time
        for rule in ('R0', 'R0g', 'R1'):
            for alpha in (0.0, 0.1, 0.25, 0.33):
                for q in (0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9):
                    for tau in (8, 31, 200, 400, 1200, math.inf):
                        cell(w, rng, runs, rule, alpha, q, tau)
    elif table == 'grid2':
        for rule in ('R2',):
            for alpha in (0.0, 0.1, 0.25, 0.33):
                for q in (0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9):
                    for tau in (8, 31, 200, 400, 1200, math.inf):
                        cell(w, rng, runs, rule, alpha, q, tau)
    elif table == 'margin2':
        for d in (1.0, 3.0):
            for margin in (0, 2, 6):
                for alpha, q in ((0.0, 0.5), (0.1, 0.45), (0.25, 0.35), (0.33, 0.25), (0.25, 0.1), (0.33, 0.05)):
                    cell(w, rng, runs, 'R2', alpha, q, math.inf, d, margin)
    elif table == 'margin':  # R1's guard margin and propagation delay near the balance point
        for d in (1.0, 3.0):
            for margin in (0, 2, 6, 12):
                for alpha, q in ((0.0, 0.5), (0.1, 0.45), (0.25, 0.35), (0.33, 0.25)):
                    cell(w, rng, runs, 'R1', alpha, q, math.inf, d, margin)
    elif table == 'tretry':  # T_retry against K under R1 and R0
        for rule in ('R0', 'R1'):
            for t_retry in (20, 60, 99, 150, 300):
                for alpha, q in ((0.0, 0.3), (0.0, 0.6), (0.25, 0.35)):
                    for tau in (200, 700, math.inf):
                        cell(w, rng, runs, rule, alpha, q, tau, t_retry=t_retry)


if __name__ == '__main__':
    main()
