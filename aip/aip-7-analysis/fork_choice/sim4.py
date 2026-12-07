#!/usr/bin/env python3
"""AIP-7 fork choice, fourth round: several contested blocks, searched adversaries, heavy-tailed
propagation, and finality halts under the archiving guard R5h.

Model (extends sim3.py; see README "Fourth round"):

  * Chains are identified, as in sim2.py, by their signature: the set of contested (mark_live)
    blocks B_0..B_{n-1} among their ancestors (a bit mask). Two signatures share every block below
    their fork point fork(a, b) = min(h(B_j) : j in a XOR b) - 1. Forks inside one signature are
    merged by height (as in sim3.py). Every contested block is authored by the adversary at time
    t_j = j * spacing on the public tip of its base chain and relayed like an honest block.
  * Layouts: one (a single contested block, as sim3.py), chain2/chain3 (each B_j on the chain of
    B_{j-1}: stacked, "sequential"), par2/par3 (each B_j on the chain without any contested block:
    conflicting, "overlapping"), mixed3 (B_1 on B_0's chain, B_2 conflicting with B_0).
  * Every one of N = 64 honest nodes is simulated on its own and re-evaluates fork choice, guard
    and archiving on every block arrival, data arrival and timer (as sim3.py).
  * Propagation: node i has a base delay d_i ~ U(0.5, 3) s (sim3.py). Delay models multiply it per
    delivery by a heavy-tailed factor: lnS (log-normal, median 1, sigma S), parA (Pareto, shape A,
    minimum 1), and slowFxM (a share F of nodes have M times the base delay, for every block).
    Combinations with '+'. Deliveries are capped at 600 s. The adversary reaches chosen nodes in
    0.05 s; every other node gets its blocks by honest relay, after its own delay.
  * Data: convinced nodes (share q per blob, independent per blob, or the same set with
    'corr') decide 3.4-9.8 s after B_j; the others get the data at t_j + tau (1 - 0.15 u):
    recon  tau ~ U(141, 334) s   PoC-4 step 4, automatic trigger at mark_live
    early  tau = 9.8 + U(139, 234) s   step 4, early start (conservative: real tau is 0)
    reg    tau ~ U(305, 316) s   step 5, reconstructor registry, c = 23
    budget tau ~ U(563, 623) s   step 5, with the re-sampling budget (593 s measured)
    tauX   tau = X s (stress), never: tau = infinity (the adversary may still hand out data).

Rules, generalised to several forks (each keyed to its fork point F; a "side" of F is the set of
chains sharing the block at F + 1; its height is the highest such chain the node has seen):
  R3p  re-admission; a node that lacks the data of a chain's contested block applies the margin
       and the persistent guard against that chain (AIP-7 as worded before R5h).
  R4   R3p, and the margin for every node: no archiving past F while another side of F is heavier
       than the node's own chain or within m.
  R5   R4, and the persistent guard for every node and both sides: once a side of F was seen at
       archiving depth (K above F) while heavier than every other side or within m of it, never
       archive past F on a branch without that side. A guard at F forbids archiving any branch
       that does not contain that side's block at F + 1, from where that branch leaves it.
  R5h  R5, and archiving past a contested fork point (the parent of any contested block the
       node has seen) only after the conditions to do so held without interruption for H s
       (AIP-7 Section 4 now). Each fork point has its own hold.
  Tweaks of R5h for the halt study (reported, not proposed):
    rel     a guard is released when the node's chain has led every chain of the guarded side by
            at least 50 blocks for 600 s and the node has the data of its own chain.
    relboth as rel, but only for a node whose guards at F fired for both sides (a level race).
    gh      a guard fires only after its condition held for H without interruption.

Adversary strategies: static, balance (sim2/sim3), the adaptive ones of sim3.py (overtake, rush1,
rushm, flip, jump) applied to a target pair of chains X (the adversary's own line of contested
blocks) and Y ('first': the chain without contested blocks; 'last': X without its last contested
block; 'rival': the latest conflicting contested chain), and 'param', a parameterised strategy that
generalises rush/flip/jump for the random and evolutionary search (see Param).

Usage:
  python3 sim4.py valid1 RUNS [RULES]           one contested block, against sim3_adaptive.csv
  python3 sim4.py multi RUNS [RULES [LAYOUTS]]  several contested blocks
  python3 sim4.py search RULE[:TWEAK|:mN] SCEN SEED [GENS POP RUNS FINAL [split|halt [H]]]  evolutionary search
  python3 sim4.py tails RUNS [DELAYS [HOLDS]]   heavy-tailed propagation x hold H
  python3 sim4.py delays                        percentiles of each delay model
  python3 sim4.py halt RUNS [RULES]             halts vs alpha, healing time and H
  python3 sim4.py trace SEED STRAT RULE ALPHA Q DATA [LAYOUT [DELAY [HOLD [PARAMS]]]]
"""
import csv
import heapq
import json
import math
import random
import sys

BLOCK = 6.0
K = 100
T_RETRY = 60
DEADLINE = T_RETRY * BLOCK
MAX_BLOCKS = 700
VERDICT_LO, VERDICT_HI = 3.4, 9.8
EPS = 0.05
CAP = 600.0
INF = math.inf
RULES = ('R3p', 'R4', 'R5', 'R5h')
REL_LEAD, REL_TIME = 50, 600.0

LAYOUTS = {   # base of each contested block: 'root' = the chain without contested blocks, j = B_j's chain
    'one': ['root'],
    'chain2': ['root', 0], 'chain3': ['root', 0, 1],
    'par2': ['root', 'root'], 'par3': ['root', 'root', 'root'],
    'mixed3': ['root', 0, 'root'],
}


class Delay:
    def __init__(self, spec, rng, N):
        self.rng = rng
        self.base = [rng.uniform(0.5, 3.0) for _ in range(N)]
        self.sigma = self.shape = 0.0
        for part in spec.split('+'):
            if part == 'unif':
                continue
            if part.startswith('ln'):
                self.sigma = float(part[2:])
            elif part.startswith('par'):
                self.shape = float(part[3:])
            elif part.startswith('slow'):
                f, x = part[4:].split('x')
                for i in rng.sample(range(N), round(float(f) * N)):
                    self.base[i] *= float(x)
            else:
                raise ValueError(part)

    def __call__(self, i):
        d = self.base[i]
        if self.sigma:
            d *= math.exp(self.sigma * self.rng.gauss(0.0, 1.0))
        if self.shape:
            d *= (1.0 - self.rng.random()) ** (-1.0 / self.shape)
        return d if d < CAP else CAP


def heal_tau(rng, data):
    if data == 'recon':
        return rng.uniform(141.0, 334.0)
    if data == 'early':
        return 9.8 + rng.uniform(139.0, 234.0)
    if data == 'reg':
        return rng.uniform(305.0, 316.0)
    if data == 'budget':
        return rng.uniform(563.0, 623.0)
    if data.startswith('tau'):
        return float(data[3:])
    return INF


class World:
    def __init__(self, rng, rule, alpha, q, data, strategy, layout='one', spacing=30.0, corr=False,
                 N=64, margin=6, hold=12.0, delay='unif', horizon=MAX_BLOCKS, tweak='', trace=False):
        self.rng, self.rule, self.alpha, self.N, self.m = rng, rule, alpha, N, margin
        self.horizon, self.trace, self.tweak = horizon, trace, tweak
        self.margin_all = rule in ('R4', 'R5', 'R5h')
        self.sym = rule in ('R5', 'R5h')
        self.hold = hold if rule == 'R5h' else 0.0
        self.gh = hold if 'gh' in tweak else 0.0
        self.delay = Delay(delay, rng, N)
        self.d = self.delay.base
        self.bases = LAYOUTS[layout]
        nb = self.nb = len(self.bases)
        self.t_b = [j * spacing for j in range(nb)]
        self.h_b = [None] * nb
        self.sig_b = [None] * nb
        self.created = 0
        self.fcache = {}
        self.mcache = {}
        # data: per node and blob
        order = list(range(N))
        self.avail = [[INF] * nb for _ in range(N)]
        self.heal = [[INF] * nb for _ in range(N)]
        self.conv = []
        for j in range(nb):
            if not corr or j == 0:
                rng.shuffle(order)
            n_conv = round(q * N)
            cs = set(order[:n_conv])
            self.conv.append(cs)
            tau = heal_tau(rng, data)
            for i in range(N):
                self.heal[i][j] = self.t_b[j] + tau * (1 - 0.15 * rng.random()) if tau != INF else INF
                self.avail[i][j] = (self.t_b[j] + rng.uniform(VERDICT_LO, VERDICT_HI)) if i in cs else self.heal[i][j]
        self.V = [{0: 0} for _ in range(N)]
        self.head = [0] * N
        self.arch_s = [0] * N
        self.arch_h = [0] * N
        self.fin = [INF] * N
        self.guards = [set() for _ in range(N)]     # (F, prefix, side) fired guards
        self.gpend = [dict() for _ in range(N)]     # gh tweak: guard -> since
        self.rel = [dict() for _ in range(N)]       # rel tweak: guard -> since the release condition holds
        self.ok = [dict() for _ in range(N)]        # R5h: fork point F -> (best, since)
        self.prox = {}                              # (F, prefix) -> {side: max hold progress}
        self.pub = {0: 0}
        self.P = {0: 0}
        self.ev = []
        self.seq = 0
        self.calls = {}
        self.t = 0.0
        self.notes = []
        self.strategy = strategy
        for i in range(N):
            for j in range(nb):
                if self.avail[i][j] != INF:
                    self.push(self.avail[i][j], i, None, 0)
                self.push(self.t_b[j] + DEADLINE, i, None, 0)
        strategy.setup(self)
        self.create(0, 0.0)

    # ---- signatures ----
    def fork(self, a, b):
        if a == b:
            return INF
        key = (a, b) if a < b else (b, a)
        f = self.fcache.get(key)
        if f is None:
            d = a ^ b
            f = min(self.h_b[j] for j in range(self.created) if d >> j & 1) - 1
            self.fcache[key] = f
        return f

    def mask(self, h):
        """Bits of contested blocks at height <= h."""
        mk = self.mcache.get(h)
        if mk is None:
            mk = 0
            for j in range(self.created):
                if self.h_b[j] <= h:
                    mk |= 1 << j
            self.mcache[h] = mk
        return mk

    def line_sig(self):
        """The adversary's own line: B_0 and the contested blocks stacked on it."""
        s = 0
        for j in range(self.created):
            b = self.bases[j]
            if j == 0 or (b != 'root' and s >> b & 1):
                s |= 1 << j
        return s

    def rival_sig(self):
        line = self.line_sig()
        for j in range(self.created - 1, -1, -1):
            if not line >> j & 1:
                return self.sig_b[j]
        return 0

    def create(self, j, t):
        b = self.bases[j]
        base = 0 if b == 'root' else self.sig_b[b]
        h = self.pub.get(base, 0) + 1
        self.h_b[j] = h
        self.sig_b[j] = base | (1 << j)
        self.created = j + 1
        self.fcache.clear()
        self.mcache.clear()
        if self.trace:
            self.notes.append(f'{t:8.2f} contested block B{j} at height {h} on chain {base:b}')
        self.deliver(self.sig_b[j], h, t)
        self.strategy.on_contested(self, j, t)

    # ---- events ----
    def push(self, t, i, sig, h):
        self.seq += 1
        heapq.heappush(self.ev, (t, self.seq, i, sig, h))

    def later(self, t, fn):
        self.seq += 1
        self.calls[self.seq] = fn
        heapq.heappush(self.ev, (t, self.seq, -1, None, 0))

    def deliver(self, sig, h, t, author=None, targets=None):
        if h > self.pub.get(sig, -1):
            self.pub[sig] = h
        if h > self.P.get(sig, -1):
            self.P[sig] = h
        dl = self.delay
        if targets is None:
            for i in range(self.N):
                self.push(t if i == author else t + dl(i), i, sig, h)
        else:
            ts = set(targets)
            for i in range(self.N):
                self.push(t + EPS if i in ts else t + EPS + dl(i), i, sig, h)

    def give_data(self, i, t, sig=None):
        """The adversary gives node i the data of every contested block in sig (default: all)."""
        ch = False
        for j in range(self.created):
            if (sig is None or sig >> j & 1) and self.avail[i][j] > t:
                self.avail[i][j] = t
                ch = True
        if ch:
            self.push(t, i, None, 0)

    def run_events(self, until):
        ev = self.ev
        V = self.V
        while ev and ev[0][0] <= until:
            t, sq, i, sig, h = heapq.heappop(ev)
            if i < 0:
                self.calls.pop(sq)(self, t)
                continue
            if sig is not None:
                if h <= V[i].get(sig, -1):
                    continue
                V[i][sig] = h
            self.update(i, t)

    # ---- node logic ----
    def acc(self, i, t):
        a = 0
        av = self.avail[i]
        for j in range(self.created):
            if av[j] <= t:
                a |= 1 << j
        return a

    def accepts(self, i, sig, t):
        return sig & ~self.acc(i, t) == 0

    def update(self, i, t):
        V = self.V[i]
        acc = self.acc(i, t)
        ah, asg = self.arch_h[i], self.arch_s[i]
        fork = self.fork
        vis = [s for s in V if fork(s, asg) >= ah]
        hd = self.head[i]
        best, bh = hd, -1
        for s in vis:
            if s & ~acc:
                continue
            h = V[s]
            if h > bh or (h == bh and s == hd):
                best, bh = s, h
        self.head[i] = best
        if self.fin[i] != INF:
            return
        m = self.m
        limit = bh - K
        if limit <= ah and max(V.values()) <= K:
            return      # no chain at archiving depth yet: nothing can fire or be archived
        # fork records among the chains this node has seen: (F, prefix) -> {side: height}
        recs = {}
        if len(vis) > 1:
            for x in range(len(vis)):
                a = vis[x]
                for y in range(x + 1, len(vis)):
                    b = vis[y]
                    F = fork(a, b)
                    pre = a & self.mask(F)
                    r = recs.get((F, pre))
                    if r is None:
                        r = recs[(F, pre)] = {}
                    mk = self.mask(F + 1)
                    for s in (a, b):
                        k = s & mk
                        if V[s] > r.get(k, -1):
                            r[k] = V[s]
        guards = self.guards[i]
        # guard firing
        if self.sym:
            for (F, pre), r in recs.items():
                sides = [(k, h) for k, h in r.items() if h > F]
                if len(sides) < 2:
                    continue
                for k, h in sides:
                    if h < F + 1 + K:
                        continue
                    ho = max(h2 for k2, h2 in sides if k2 != k)
                    g = (F, pre, k)
                    if h + m >= ho:
                        if g not in guards:
                            self.fire(i, g, t)
                    elif self.gh:
                        self.gpend[i].pop(g, None)
        if not self.sym:                       # R3p/R4: the guard against a chain the node rejects
            for o in vis:
                rej = o & ~best & ~acc
                if not rej:
                    continue
                F = fork(o, best)
                g = (F, o & self.mask(F), o & self.mask(F + 1))
                if F >= ah and V[o] >= F + 1 + K and V[o] + m >= bh and g not in guards:
                    self.fire(i, g, t)
        if limit <= ah:
            self.interrupt(i, t, self.ok[i], list(self.ok[i]))
            return
        # constraints on archiving the chain best
        for (F, pre), r in recs.items():
            if best & self.mask(F) != pre or bh <= F or F < ah:
                continue
            kb = best & self.mask(F + 1)
            others = [h for k, h in r.items() if k != kb and h > F]
            if not others:
                continue
            ho = max(others)
            if self.margin_all and bh < ho + m:
                limit = min(limit, F)
        for o in vis:
            rej = o & ~best & ~acc
            if not rej or o == best:
                continue
            F = fork(o, best)
            if F < ah or V[o] <= F:
                continue
            if any(t < self.t_b[j] + DEADLINE for j in range(self.created) if rej >> j & 1):
                limit = min(limit, F)          # pending: never archive past it
            if bh < V[o] + m:
                limit = min(limit, F)
        for g in guards:
            F, pre, k = g
            if F < ah:
                continue
            kb = best & self.mask(F + 1)
            if kb == k:
                continue
            if self.tweak.startswith('rel') and self.released(i, g, t, V, vis, best, bh, acc):
                continue
            limit = min(limit, F, fork(kb, k))
        if limit <= ah:
            self.interrupt(i, t, self.ok[i], list(self.ok[i]))
            return
        new = limit
        if self.hold:
            okd = self.ok[i]
            crosses = sorted({self.h_b[j] - 1 for j in range(self.created)
                              if any(s >> j & 1 for s in V) and ah <= self.h_b[j] - 1 < limit})
            self.interrupt(i, t, okd, [F for F, e in okd.items() if F >= limit or e[0] != best])
            new = limit
            for F in crosses:
                e = okd.get(F)
                if e is None:
                    okd[F] = (best, t)
                    self.push(t + self.hold, i, None, 0)
                    dur = 0.0
                else:
                    dur = t - e[1]
                self.progress(F, best, min(1.0, dur / self.hold))
                if dur < self.hold and new == limit:
                    new = F
            if new <= ah:
                return
        self.archive(i, best, new, t)

    def interrupt(self, i, t, okd, Fs):
        """R5h: the archiving condition at these fork points stopped holding at t; record how long
        it held (search proxy) and restart the hold."""
        for F in Fs:
            b, since = okd.pop(F)
            if self.hold:
                self.progress(F, b, min(1.0, (t - since) / self.hold))

    def progress(self, F, best, p):
        key = (F, best & self.mask(F))
        side = best & self.mask(F + 1)
        r = self.prox.setdefault(key, {})
        if p > r.get(side, 0.0):
            r[side] = p

    def fire(self, i, g, t):
        if self.gh:
            pend = self.gpend[i]
            if g not in pend:
                pend[g] = t
                self.push(t + self.gh, i, None, 0)
                return
            if t - pend[g] < self.gh:
                return
        self.guards[i].add(g)
        if self.trace:
            self.notes.append(f'{t:8.2f} node {i:2d} guard fires at F={g[0]} for side {g[2]:b}')

    def released(self, i, g, t, V, vis, best, bh, acc):
        """rel tweak: the guard g is ignored once the node's chain led the guarded side by
        REL_LEAD for REL_TIME and the node has its data (relboth: only if both sides fired)."""
        F, pre, k = g
        if self.tweak == 'relboth':
            kb = best & self.mask(F + 1)
            if (F, pre, kb) not in self.guards[i]:
                return False
        hk = max((V[s] for s in vis if s & self.mask(F + 1) == k), default=F)
        rd = self.rel[i]
        if bh >= hk + REL_LEAD and best & ~acc == 0:
            s0 = rd.setdefault(g, t)
            if s0 == t:
                self.push(t + REL_TIME, i, None, 0)
            return t - s0 >= REL_TIME
        rd.pop(g, None)
        return False

    def archive(self, i, best, h, t):
        ah = self.arch_h[i]
        for j in range(self.created):
            F = self.h_b[j] - 1
            if ah <= F < h:
                self.progress(F, best, 1.0)
        self.arch_s[i], self.arch_h[i] = best, h
        self.ok[i] = {F: e for F, e in self.ok[i].items() if F >= h}
        if self.created == self.nb and h >= max(self.h_b):
            self.fin[i] = t
            if self.trace:
                self.notes.append(f'{t:8.2f} node {i:2d} (d={self.d[i]:.2f}) final on chain {best:b} '
                                  f'(view: ' + ', '.join(f'{s:b}:{v}' for s, v in sorted(self.V[i].items())) + ')')

    # ---- main loop ----
    def run(self):
        rng = self.rng
        t = 0.0
        n = 0
        while n < self.horizon:
            tn = t + rng.expovariate(1 / BLOCK)
            while self.created < self.nb and self.t_b[self.created] <= tn:
                tc = self.t_b[self.created]
                self.run_events(tc)
                self.create(self.created, tc)
            self.run_events(tn)
            t = self.t = tn
            n += 1
            if rng.random() < self.alpha:
                self.strategy.adv_block(self, t)
            else:
                a = rng.randrange(self.N)
                s = self.head[a]
                self.deliver(s, self.V[a][s] + 1, t, author=a)
                self.run_events(t)
            self.strategy.after_block(self, t)
            if self.created == self.nb and all(f != INF for f in self.fin):
                break
        self.run_events(t)
        arch = sorted(set(zip(self.arch_s, self.arch_h)))
        split = any(self.fork(a[0], b[0]) < min(a[1], b[1]) for x, a in enumerate(arch) for b in arch[x + 1:])
        stalled = sum(1 for f in self.fin if f == INF)
        return split, stalled, self.fin, t

    def proxy(self):
        """Search fitness: for the closest fork, how far the second side got towards archiving
        (hold progress of its best node; 1 = some node archived it)."""
        best = 0.0
        for r in self.prox.values():
            if len(r) > 1:
                v = sorted(r.values())[-2]
                best = max(best, v)
        return best


# ---------------------------------------------------------------- strategies
class Strategy:
    pairmode = 'first'

    def setup(self, w):
        self.done = False

    def on_contested(self, w, j, t):
        pass

    def after_block(self, w, t):
        pass

    def XY(self, w):
        X = w.line_sig()
        if self.pairmode == 'last':
            hi = max(j for j in range(w.created) if X >> j & 1)
            Y = X & ~(1 << hi)
        elif self.pairmode == 'rival':
            Y = w.rival_sig()
        else:
            Y = 0
        return X, Y

    def tip(self, w, s):
        return w.pub.get(s, 0)

    def ptip(self, w, s):
        return max(w.P.get(s, 0), w.pub.get(s, 0))

    def mine_private(self, w, s):
        w.P[s] = self.ptip(w, s) + 1

    def unfinal(self, w, F):
        return [i for i in range(w.N) if w.arch_h[i] <= F]


class Static(Strategy):
    name = 'static'

    def adv_block(self, w, t):
        X = w.line_sig()
        w.deliver(X, self.tip(w, X) + 1, t)


class Balance(Strategy):
    name = 'balance'

    def setup(self, w):
        Strategy.setup(self, w)
        conv = list(w.conv[0])
        w.rng.shuffle(conv)
        self.pool = conv[len(conv) // 2:]
        for i in self.pool:
            w.avail[i][0] = w.heal[i][0]
            if w.heal[i][0] != INF:
                w.push(w.heal[i][0], i, None, 0)

    def adv_block(self, w, t):
        X, Y = self.XY(w)
        hb, hn = self.tip(w, X), self.tip(w, Y)
        if hb < hn and self.pool:
            w.give_data(self.pool.pop(), t, 1)
        s = X if hb <= hn else Y
        w.deliver(s, self.tip(w, s) + 1, t)


class Adaptive(Strategy):
    def setup(self, w):
        Strategy.setup(self, w)
        self.order = list(range(w.N))
        w.rng.shuffle(self.order)

    def keep_b_ahead(self, w, t, X, Y):
        if self.tip(w, X) < self.tip(w, Y):
            for i in self.order:
                if not w.accepts(i, X, t):
                    w.give_data(i, t, X)
                    break

    def cross(self, w, X, Y):
        return w.fork(X, Y) + 1 + K


class Overtake(Adaptive):
    name = 'overtake'

    def setup(self, w):
        Adaptive.setup(self, w)
        self.phase = 1

    def adv_block(self, w, t):
        X, Y = self.XY(w)
        s = X if self.phase == 1 else Y
        w.deliver(s, self.tip(w, s) + 1, t, targets=range(w.N))

    def after_block(self, w, t):
        X, Y = self.XY(w)
        F = w.fork(X, Y)
        if self.phase == 1:
            kx = X & w.mask(F + 1)
            if any(w.arch_h[i] > F and w.arch_s[i] & w.mask(F + 1) == kx for i in range(w.N)):
                self.phase = 2
                if w.trace:
                    w.notes.append(f'{t:8.2f} adversary: a node archived X; all blocks to Y now')
            else:
                self.keep_b_ahead(w, t, X, Y)
        elif not self.done and self.tip(w, Y) > self.tip(w, X) + w.m:
            self.done = True
            for i in range(w.N):
                w.give_data(i, t)


class Rush(Adaptive):
    def __init__(self, lead, pairmode='first'):
        self.L0 = lead
        self.pairmode = pairmode
        self.name = ('rush1' if lead == 1 else 'rushm') + ('' if pairmode == 'first' else '/' + pairmode)

    def setup(self, w):
        Adaptive.setup(self, w)
        self.L = 1 if self.L0 == 1 else w.m + 1

    def adv_block(self, w, t):
        X, Y = self.XY(w)
        L, C = self.L, self.cross(w, X, Y)
        if self.done:
            w.deliver(Y, self.tip(w, Y) + 1, t, targets=range(w.N))
            return
        pX, pY = self.tip(w, X), self.tip(w, Y)
        if pX <= pY:
            w.deliver(X, pX + 1, t, targets=range(w.N))
        elif self.ptip(w, Y) < max(C, pX + L):
            self.mine_private(w, Y)
        elif self.ptip(w, X) < max(C, pY + L):
            self.mine_private(w, X)
        else:
            self.mine_private(w, Y)
        self.try_fire(w, t)

    def after_block(self, w, t):
        if not self.done:
            X, Y = self.XY(w)
            self.keep_b_ahead(w, t, X, Y)
            self.feed(w, t, X, Y)
            self.try_fire(w, t)

    def feed(self, w, t, X, Y):
        top = min(self.ptip(w, Y), self.tip(w, X) - 1)
        if top > self.tip(w, Y):
            w.deliver(Y, top, t, targets=range(w.N))

    def try_fire(self, w, t):
        if self.done:
            return
        X, Y = self.XY(w)
        L, C = self.L, self.cross(w, X, Y)
        F = w.fork(X, Y)
        p1, p0 = self.ptip(w, X), self.ptip(w, Y)
        if not (p1 >= C and p1 >= self.tip(w, Y) + L and p0 >= C and p0 >= self.tip(w, X) + L):
            return
        cand = self.unfinal(w, F)
        if len(cand) < 2:
            return
        conv = [i for i in cand if w.accepts(i, X, t)]
        if not conv:
            return
        conv.sort(key=lambda i: w.d[i])
        half = len(conv) // 2
        s1 = conv[:half]
        ss1 = set(s1)
        s0 = [i for i in cand if i not in ss1]
        if not s1 and p1 == self.tip(w, X):
            return
        self.done = True
        if w.trace:
            w.notes.append(f'{t:8.2f} adversary fires: Y {self.tip(w, Y)}->{p0} to {len(s0)} nodes, '
                           f'X {self.tip(w, X)}->{p1} to {len(s1)} nodes')
        if p1 > self.tip(w, X):
            w.deliver(X, p1, t, targets=s1)
        w.deliver(Y, p0, t, targets=s0)


class Flip(Rush):
    def __init__(self, pairmode='first'):
        Rush.__init__(self, 1, pairmode)
        self.name = 'flip' + ('' if pairmode == 'first' else '/' + pairmode)

    def adv_block(self, w, t):
        X, Y = self.XY(w)
        if self.done:
            w.deliver(Y, self.tip(w, Y) + 1, t, targets=range(w.N))
            return
        if self.tip(w, X) <= self.tip(w, Y):
            w.deliver(X, self.tip(w, X) + 1, t, targets=range(w.N))
        else:
            self.mine_private(w, Y)
        self.try_fire(w, t)

    def feed(self, w, t, X, Y):
        top = min(self.ptip(w, Y), self.tip(w, X) - w.m)
        if top > self.tip(w, Y):
            w.deliver(Y, top, t, targets=range(w.N))

    def try_fire(self, w, t):
        if self.done:
            return
        X, Y = self.XY(w)
        m, C, F = w.m, self.cross(w, X, Y), w.fork(X, Y)
        pX = self.tip(w, X)
        if pX >= C and pX >= self.tip(w, Y) + m:
            target = pX - m + 1
            if self.ptip(w, Y) < target:
                return
            cand = [i for i in self.unfinal(w, F) if w.accepts(i, X, t)]
            cand.sort(key=lambda i: -w.d[i])
            self.held = cand[:max(1, len(cand) // 2)]
            self.done = True
            self.jumped = False
            if w.trace:
                w.notes.append(f'{t:8.2f} adversary: X archivable ({pX} vs {self.tip(w, Y)}); Y up to {target} '
                               f'to {len(self.held)} slow nodes')
            w.deliver(Y, target, t, targets=self.held)


class Jump(Flip):
    def __init__(self, pairmode='first'):
        Flip.__init__(self, pairmode)
        self.name = 'jump' + ('' if pairmode == 'first' else '/' + pairmode)

    def adv_block(self, w, t):
        if self.done:
            X, Y = self.XY(w)
            self.mine_private(w, Y)
            return
        Flip.adv_block(self, w, t)

    def after_block(self, w, t):
        X, Y = self.XY(w)
        if not self.done:
            Flip.after_block(self, w, t)
            return
        if not self.jumped:
            top = min(self.ptip(w, Y), self.tip(w, X) - w.m - 1)
            if top > self.tip(w, Y):
                w.deliver(Y, top, t, targets=range(w.N))
            if self.ptip(w, Y) >= self.tip(w, X) + w.m + 1:
                self.jumped = True
                if w.trace:
                    w.notes.append(f'{t:8.2f} adversary: jump, Y {self.tip(w, Y)}->{self.ptip(w, Y)} vs X {self.tip(w, X)}')
                w.deliver(Y, self.ptip(w, Y), t, targets=self.held)
        elif self.ptip(w, Y) > self.tip(w, Y):
            w.deliver(Y, self.ptip(w, Y), t, targets=range(w.N))


# ---------------------------------------------------------------- parameterised strategy
SPACE = {
    'pair': ['first', 'last', 'rival'],
    'lead': [1, 2, 3, 4, 5, 6, 7],          # public lead of X kept before firing
    'gap': [1, 2, 3, 4, 5, 6, 7, 8],        # Y published up to tip(X) - gap before firing
    'LA': list(range(0, 16)),               # group A sees X ahead of Y by LA at the fire
    'LB': list(range(0, 16)),               # group B sees Y ahead of X by LB
    'extra': [0, 0, 1, 2, 4, 8, 16, 32],    # fire when both stashes reach depth + extra
    'selA': ['fast', 'slow', 'rand', 'convfast', 'convslow'],
    'fracA': [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9],
    'dtB': [-20.0, -6.0, -2.0, 0.0, 0.0, 1.0, 3.0, 6.0, 12.0, 24.0],   # B's delivery after A's
    'post': ['Y', 'X', 'split', 'jumpY', 'jumpX', 'level'],
    'jumpL': [1, 3, 5, 6, 7, 8, 10, 13, 16],
    'data': ['none', 'A', 'all', 'late'],
    'dataT': [0.0, 6.0, 12.0, 30.0, 120.0],
    'nodata': [0, 1],                       # 1: never serve data to unconvinced nodes before the fire
}


def random_params(rng):
    return {k: rng.choice(v) for k, v in SPACE.items()}


def mutate(rng, p):
    p = dict(p)
    for _ in range(rng.choice((1, 1, 2, 3))):
        k = rng.choice(list(SPACE))
        vals = SPACE[k]
        if isinstance(vals[0], (int, float)) and not isinstance(vals[0], bool) and len(vals) > 3 and rng.random() < 0.6:
            idx = min(range(len(vals)), key=lambda x: abs(vals[x] - p[k]))
            idx = max(0, min(len(vals) - 1, idx + rng.choice((-1, 1))))
            p[k] = vals[idx]
        else:
            p[k] = rng.choice(vals)
    return p


class Param(Adaptive):
    """Phase 1: keep X publicly ahead by `lead`, publish Y up to tip(X) - gap, stash the rest
    privately on Y (and on X once Y's stash suffices). Fire when both stashes reach archiving depth
    + extra and give group A a view with X ahead by LA and group B a view with Y ahead by LB
    (B's delivery dtB s after A's). Then, per `post`: all blocks to Y or X publicly; 'split' keeps
    extending both sides privately and hands each group only its own side; 'jumpY'/'jumpX' stash
    privately and deliver to the other group once that side leads by jumpL; 'level' keeps the
    public chains level. Data to unconvinced nodes: 'A' gives group A the data of X at the fire,
    'all' everyone at fire + dataT, 'late' everyone once one side leads by > m."""
    name = 'param'

    def __init__(self, params):
        self.p = params
        self.pairmode = params['pair']

    def setup(self, w):
        Adaptive.setup(self, w)
        self.A, self.B = [], []
        self.jumped = False
        self.datagiven = False

    def adv_block(self, w, t):
        p = self.p
        X, Y = self.XY(w)
        if self.done:
            self.post(w, t, X, Y)
            return
        C = self.cross(w, X, Y) + p['extra']
        pX, pY = self.tip(w, X), self.tip(w, Y)
        if pX < pY + p['lead']:
            w.deliver(X, pX + 1, t, targets=range(w.N))
        elif self.ptip(w, Y) < max(C, pX + p['LB']):
            self.mine_private(w, Y)
        elif self.ptip(w, X) < max(C, pY + p['LA']):
            self.mine_private(w, X)
        elif self.ptip(w, Y) - pX <= self.ptip(w, X) - pY:
            self.mine_private(w, Y)
        else:
            self.mine_private(w, X)
        self.try_fire(w, t)

    def after_block(self, w, t):
        p = self.p
        X, Y = self.XY(w)
        if not self.done:
            if not p['nodata']:
                self.keep_b_ahead(w, t, X, Y)
            top = min(self.ptip(w, Y), self.tip(w, X) - p['gap'])
            if top > self.tip(w, Y):
                w.deliver(Y, top, t, targets=range(w.N))
            self.try_fire(w, t)
            return
        if p['post'] in ('jumpY', 'jumpX') and not self.jumped:
            S, O, grp = (Y, X, self.A) if p['post'] == 'jumpY' else (X, Y, self.B)
            top = min(self.ptip(w, S), self.tip(w, O) - w.m - 1)
            if top > self.tip(w, S):
                w.deliver(S, top, t, targets=range(w.N))
            if self.ptip(w, S) >= self.tip(w, O) + p['jumpL']:
                self.jumped = True
                w.deliver(S, self.ptip(w, S), t, targets=grp)
        if p['data'] == 'late' and not self.datagiven and abs(self.tip(w, X) - self.tip(w, Y)) > w.m:
            self.datagiven = True
            for i in range(w.N):
                w.give_data(i, t)

    def post(self, w, t, X, Y):
        mode = self.p['post']
        if mode == 'Y' or (mode == 'jumpY' and self.jumped):
            w.deliver(Y, self.ptip(w, Y) + 1, t, targets=range(w.N))
        elif mode == 'X' or (mode == 'jumpX' and self.jumped):
            w.deliver(X, self.ptip(w, X) + 1, t, targets=range(w.N))
        elif mode == 'jumpY':
            self.mine_private(w, Y)
        elif mode == 'jumpX':
            self.mine_private(w, X)
        elif mode == 'split':
            # extend the side whose group sees the smaller lead, hand it to that group only
            hA = min(w.V[i].get(X, 0) - w.V[i].get(Y, 0) for i in self.A) if self.A else 99
            hB = min(w.V[i].get(Y, 0) - w.V[i].get(X, 0) for i in self.B) if self.B else 99
            if hA <= hB:
                self.mine_private(w, X)
                w.deliver(X, self.ptip(w, X), t, targets=self.A)
            else:
                self.mine_private(w, Y)
                w.deliver(Y, self.ptip(w, Y), t, targets=self.B)
        else:  # level
            s = X if self.tip(w, X) <= self.tip(w, Y) else Y
            w.deliver(s, self.ptip(w, s) + 1, t, targets=range(w.N))

    def try_fire(self, w, t):
        if self.done:
            return
        p = self.p
        X, Y = self.XY(w)
        if X == Y or w.created < 1:
            return
        F = w.fork(X, Y)
        C = self.cross(w, X, Y) + p['extra']
        pX, pY = self.ptip(w, X), self.ptip(w, Y)
        if not (pX >= C and pY >= C and pX >= self.tip(w, Y) + p['LA'] and pY >= self.tip(w, X) + p['LB']):
            return
        cand = self.unfinal(w, F)
        if len(cand) < 2:
            return
        sel = p['selA']
        if sel.startswith('conv'):
            pool = [i for i in cand if w.accepts(i, X, t)] or cand
        else:
            pool = list(cand)
        if sel in ('fast', 'convfast'):
            pool.sort(key=lambda i: w.d[i])
        elif sel in ('slow', 'convslow'):
            pool.sort(key=lambda i: -w.d[i])
        else:
            w.rng.shuffle(pool)
        nA = max(1, min(len(cand) - 1, round(p['fracA'] * len(cand))))
        A = pool[:nA]
        sA = set(A)
        B = [i for i in cand if i not in sA]
        self.A, self.B = A, B
        self.done = True
        hX = max(self.tip(w, Y) + p['LA'], self.tip(w, X))
        hY = max(self.tip(w, X) + p['LB'], self.tip(w, Y))
        hX, hY = min(hX, pX), min(hY, pY)
        if w.trace:
            w.notes.append(f'{t:8.2f} adversary fires: X {self.tip(w, X)}->{hX} to {len(A)} nodes, '
                           f'Y {self.tip(w, Y)}->{hY} to {len(B)} nodes (dt {p["dtB"]})')
        if p['data'] == 'A':
            for i in A:
                w.give_data(i, t, X)
        elif p['data'] == 'all':
            w.later(t + p['dataT'], lambda ww, tt: [ww.give_data(i, tt) for i in range(ww.N)])

        def sendA(ww, tt, X=X, hX=hX, A=A):
            if hX > ww.pub.get(X, 0):
                ww.deliver(X, hX, tt, targets=A)

        def sendB(ww, tt, Y=Y, hY=hY, B=B):
            if hY > ww.pub.get(Y, 0):
                ww.deliver(Y, hY, tt, targets=B)
        dt = p['dtB']
        if dt >= 0:
            sendA(w, t)
            if dt == 0:
                sendB(w, t)
            else:
                w.later(t + dt, sendB)
        else:
            sendB(w, t)
            w.later(t - dt, sendA)


def make_strategy(name, params=None):
    base, _, pm = name.partition('/')
    pm = pm or 'first'
    if base == 'static':
        return Static()
    if base == 'balance':
        return Balance()
    if base == 'overtake':
        s = Overtake()
        s.pairmode = pm
        return s
    if base == 'rush1':
        return Rush(1, pm)
    if base == 'rushm':
        return Rush(7, pm)
    if base == 'flip':
        return Flip(pm)
    if base == 'jump':
        return Jump(pm)
    if base == 'param':
        return Param(params)
    raise ValueError(name)


def one(rng, rule, alpha, q, data, strat, params=None, **kw):
    w = World(rng, rule, alpha, q, data, make_strategy(strat, params), **kw)
    return w.run(), w


# ---------------------------------------------------------------- tables
HEADER = ['table', 'rule', 'strategy', 'alpha', 'q', 'data', 'layout', 'spacing', 'corr', 'delay', 'hold', 'margin',
          'tweak', 'runs', 'runs_split', 'runs_stalled', 'stalled_node_share', 'runs_halted', 'runs_stalled_with_data',
          'fin_p50_s', 'fin_p99_s']


def q_(xs, p):
    if not xs:
        return ''
    xs = sorted(xs)
    return round(xs[min(len(xs) - 1, int(p * len(xs)))], 1)


def seed_of(*parts):
    return '-'.join(str(x) for x in parts)


def cell(w, runs, table, rule, strat, alpha, q, data, layout='one', spacing=30.0, corr=False, delay='unif',
         hold=12.0, margin=6, tweak='', params=None, write=True):
    rng = random.Random(seed_of(table, rule, strat, alpha, q, data, layout, spacing, corr, delay, hold, margin, tweak,
                                json.dumps(params, sort_keys=True) if params else ''))
    sp = st = sn = halted = with_data = 0
    fins = []
    for _ in range(runs):
        (split, stalled, fin, tend), wd = one(rng, rule, alpha, q, data, strat, params, layout=layout, spacing=spacing,
                                             corr=corr, margin=margin, hold=hold, delay=delay, tweak=tweak)
        sp += split
        st += stalled > 0
        sn += stalled
        halted += stalled == wd.N
        with_data += any(wd.fin[i] == INF and all(a <= tend for a in wd.avail[i]) for i in range(wd.N))
        fins.extend(f for f in fin if f != INF)
    row = [table, rule, strat, alpha, q, data, layout, spacing, corr, delay, hold, margin, tweak, runs, sp, st,
           round(sn / (runs * 64), 4), halted, with_data, q_(fins, 0.5), q_(fins, 0.99)]
    if write:
        w.writerow(row)
        sys.stdout.flush()
    return row


ADAPT = ('overtake', 'rush1', 'rushm', 'flip', 'jump')


def main():
    table = sys.argv[1]
    if table == 'trace':
        a = sys.argv[2:]
        seed, strat, rule, alpha, q, data = a[:6]
        layout = a[6] if len(a) > 6 else 'one'
        delay = a[7] if len(a) > 7 else 'unif'
        hold = float(a[8]) if len(a) > 8 else 12.0
        params = json.loads(a[9]) if len(a) > 9 else None
        rng = random.Random(int(seed))
        (split, stalled, fin, tend), w = one(rng, rule, float(alpha), float(q), data, strat, params, layout=layout,
                                            delay=delay, hold=hold, trace=True)
        print('\n'.join(w.notes))
        print(f'split={split} stalled_nodes={stalled} end={tend:.0f}s archived={sorted(set(zip(w.arch_s, w.arch_h)))}')
        return
    if table == 'delays':
        out = csv.writer(sys.stdout)
        out.writerow(['delay', 'p50_s', 'p90_s', 'p99_s', 'p99.9_s', 'max_s', 'share_gt_3s', 'share_gt_6s',
                      'share_gt_12s', 'share_gt_24s'])
        for spec in DELAYS:
            rng = random.Random(spec)
            xs = []
            for _ in range(200):
                dl = Delay(spec, rng, 64)
                xs.extend(dl(i) for i in range(64) for _ in range(20))
            xs.sort()
            n = len(xs)
            out.writerow([spec] + [round(xs[int(p * n)], 2) for p in (0.5, 0.9, 0.99, 0.999)] + [round(xs[-1], 1)]
                         + [round(sum(x > c for x in xs) / n, 5) for c in (3, 6, 12, 24)])
        return
    if table == 'search':
        return search_main(sys.argv[2:])
    runs = int(sys.argv[2])
    rules = sys.argv[3].split(',') if len(sys.argv) > 3 else None
    w = csv.writer(sys.stdout)
    w.writerow(HEADER)
    if table == 'valid1':
        for rule in rules or RULES:
            for strat in ADAPT:
                for alpha in (0.33, 0.4):
                    for q in (0.17, 0.5, 0.75, 0.88):
                        cell(w, runs, table, rule, strat, alpha, q, 'never')
    elif table == 'multi':
        layouts = sys.argv[4].split(',') if len(sys.argv) > 4 else ('chain2', 'chain3', 'par2', 'par3', 'mixed3')
        for rule in rules or ('R5h',):
            for layout, spacing, corr in MULTI_CONFIGS:
                if layout not in layouts:
                    continue
                strats = ('static', 'balance') + ADAPT
                if layout.startswith(('chain', 'mixed')):
                    strats += ('rush1/last', 'flip/last', 'jump/last')
                if layout.startswith(('par', 'mixed')):
                    strats += ('rushm/rival', 'flip/rival', 'jump/rival')
                for strat in strats:
                    for alpha, data in ((0.25, 'never'), (0.33, 'never'), (0.4, 'never'), (0.4, 'recon')):
                        for q in (0.17, 0.5, 0.75):
                            cell(w, runs, table, rule, strat, alpha, q, data, layout, spacing, corr)
    elif table == 'tails':
        delays = sys.argv[4].split(',') if len(sys.argv) > 4 else DELAYS
        holds = [float(x) for x in sys.argv[5].split(',')] if len(sys.argv) > 5 else (0.0, 6.0, 12.0, 24.0, 48.0)
        strats = sys.argv[6].split(',') if len(sys.argv) > 6 else ('static', 'rush1', 'rushm', 'flip', 'jump')
        for rule in rules or ('R5h',):          # R5h with hold 0 is R5
            for delay in delays:
                for hold in holds:
                    for strat in strats:
                        for alpha in (0.33, 0.4):
                            for q in (0.5, 0.75):
                                cell(w, runs, table, rule, strat, alpha, q, 'never', delay=delay, hold=hold)
    elif table == 'halt':
        holds = [float(x) for x in sys.argv[4].split(',')] if len(sys.argv) > 4 else (6.0, 12.0, 24.0, 48.0)
        datas = sys.argv[5].split(',') if len(sys.argv) > 5 else HALT_DATA
        tweaks = sys.argv[6].split(',') if len(sys.argv) > 6 else ('',)
        for rule in rules or ('R5h',):
            for tweak in tweaks:
                for hold in holds:
                    for data in datas:
                        for alpha in (0.1, 0.2, 0.25, 0.33, 0.4):
                            for strat in ADAPT:
                                for q in (0.17, 0.5, 0.75, 0.88):
                                    cell(w, runs, table, rule, strat, alpha, q, data, hold=hold, tweak=tweak)
    elif table == 'margin4':
        for rule in rules or ('R5h',):
            for margin in (0, 2, 4, 6):
                for strat in ADAPT:
                    for alpha in (0.33, 0.4):
                        for q in (0.17, 0.5, 0.75, 0.88):
                            cell(w, runs, table, rule, strat, alpha, q, 'never', margin=margin)


MULTI_CONFIGS = (('chain2', 30.0, False), ('chain2', 30.0, True), ('chain2', 300.0, True),
                 ('chain3', 30.0, False), ('chain3', 30.0, True), ('chain3', 300.0, True),
                 ('par2', 30.0, False), ('par2', 300.0, False), ('par3', 30.0, False), ('par3', 300.0, False),
                 ('mixed3', 30.0, False), ('mixed3', 300.0, False))
DELAYS = ('unif', 'ln0.5', 'ln1', 'ln1.5', 'par3', 'par2', 'par1.5', 'slow0.1x10', 'slow0.25x10', 'slow0.1x10+ln1')
HALT_DATA = ('recon', 'early', 'reg', 'budget', 'tau700', 'tau900', 'never')

# search scenarios: name -> (alpha, q, data, layout, delay)
SCEN = {
    'a33q50': (0.33, 0.5, 'never', 'one', 'unif'),
    'a33q17': (0.33, 0.17, 'never', 'one', 'unif'),
    'a33q75': (0.33, 0.75, 'never', 'one', 'unif'),
    'a40q50': (0.4, 0.5, 'never', 'one', 'unif'),
    'a40q75': (0.4, 0.75, 'never', 'one', 'unif'),
    'a33q50recon': (0.33, 0.5, 'recon', 'one', 'unif'),
    'a40q50recon': (0.4, 0.5, 'recon', 'one', 'unif'),
    'a33q50chain3': (0.33, 0.5, 'never', 'chain3', 'unif'),
    'a33q50par3': (0.33, 0.5, 'never', 'par3', 'unif'),
    'a33q50ln1': (0.33, 0.5, 'never', 'one', 'ln1'),
    'a33q50slow': (0.33, 0.5, 'never', 'one', 'slow0.1x10'),
    'a25q50': (0.25, 0.5, 'never', 'one', 'unif'),
    'a33q50budget': (0.33, 0.5, 'budget', 'one', 'unif'),
    'a25q50budget': (0.25, 0.5, 'budget', 'one', 'unif'),
}


def evaluate(rule, scen, params, runs, seed, objective, hold=12.0):
    alpha, q, data, layout, delay = SCEN[scen]
    rng = random.Random(seed_of('search', rule, scen, seed, json.dumps(params, sort_keys=True)))
    rule, _, tweak = rule.partition(':')
    margin = 6
    if tweak[:1] == 'm' and tweak[1:].isdigit():    # RULE:mN = margin N blocks
        margin, tweak = int(tweak[1:]), ''
    sp = halt = 0
    prox = stall = 0.0
    for _ in range(runs):
        (split, stalled, fin, tend), wd = one(rng, rule, alpha, q, data, 'param', params, layout=layout, delay=delay,
                                             hold=hold, tweak=tweak, margin=margin)
        sp += split
        halt += stalled == wd.N
        stall += stalled / wd.N
        prox += wd.proxy()
    if objective == 'split':
        fit = sp / runs + 0.01 * prox / runs
    else:
        fit = halt / runs + 0.01 * stall / runs
    return fit, sp, halt, prox / runs, stall / runs


def search_main(a):
    """Evolutionary search: POP random parameter sets, each generation keeps the best quarter and
    refills with mutations; RUNS runs per evaluation (fresh seeds per generation). The best set of
    the last generation is then re-evaluated on FINAL fresh runs."""
    rule, scen, seed = a[0], a[1], int(a[2])
    gens = int(a[3]) if len(a) > 3 else 10
    pop = int(a[4]) if len(a) > 4 else 24
    runs = int(a[5]) if len(a) > 5 else 60
    final = int(a[6]) if len(a) > 6 else 2000
    objective = a[7] if len(a) > 7 else 'split'
    hold = float(a[8]) if len(a) > 8 else 12.0
    rng = random.Random(seed_of('evo', rule, scen, seed, objective))
    P = [random_params(rng) for _ in range(pop)]
    out = csv.writer(sys.stdout)
    out.writerow(['rule', 'scenario', 'objective', 'hold', 'gen', 'rank', 'fitness', 'splits', 'halts', 'proxy',
                  'stall_share', 'runs', 'params'])
    scored = []
    evals = 0
    for g in range(gens):
        scored = []
        for p in P:
            r = evaluate(rule, scen, p, runs, f'{seed}-{g}', objective, hold)
            evals += runs
            scored.append((r, p))
        scored.sort(key=lambda x: -x[0][0])
        for k, (r, p) in enumerate(scored[:3]):
            out.writerow([rule, scen, objective, hold, g, k, round(r[0], 4), r[1], r[2], round(r[3], 3),
                          round(r[4], 3), runs, json.dumps(p, sort_keys=True)])
        sys.stdout.flush()
        keep = [p for _, p in scored[:max(2, pop // 4)]]
        P = keep + [mutate(rng, rng.choice(keep)) for _ in range(pop - len(keep) - 2)] + \
            [random_params(rng) for _ in range(2)]
    for k, (r, p) in enumerate(scored[:2]):
        fr = evaluate(rule, scen, p, final, f'{seed}-final', objective, hold)
        out.writerow([rule, scen, objective, hold, 'final', k, round(fr[0], 4), fr[1], fr[2], round(fr[3], 3),
                      round(fr[4], 3), final, json.dumps(p, sort_keys=True)])
        sys.stdout.flush()
    print(f'# evaluations: {evals} runs in the search, {2 * final} in the final check', file=sys.stderr)


if __name__ == '__main__':
    main()
