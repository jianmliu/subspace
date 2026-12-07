#!/usr/bin/env python3
"""AIP-7 pending-validity fork choice, third round: measured healing times and adaptive adversaries.

One contested block B (it carries mark_live; created at t = 0 at height h(B) = 1 on the common
prefix of height 0, the fork point). Two chains: side 1 (through B) and side 0 (without B).
Every one of N = 64 honest nodes is simulated on its own, event by event:

  * Each block reaches each node at its own arrival time. An honest block reaches its author at
    once and node i after d_i (uniform 0.5-3 s, as in sim2.py). The adversary may instead
    deliver its own blocks directly to chosen nodes (after EPS = 0.05 s); everyone else then
    gets them by honest relay, d_i after the first direct delivery. Unlike sim2.py, which
    updates every node only when a block is created, a node re-evaluates on every arrival, so
    the order in which it sees blocks matters, as it does in a real network.
  * Node i finds the blob available at avail_i (convinced nodes: 3.4-9.8 s after B; the rest:
    when reconstruction or the adversary delivers it, or never).
  * Fork choice: the higher of the chains the node considers valid; on a tie the node keeps its
    head. Honest nodes build on their head. A node archives K = 100 blocks below its head; it
    "finalizes" h(B) when it archives the block at height h(B) on either side (finality time
    fin_i), and is then locked to that side.

Rules (one contested block, so the fork point is always B's parent and sim2's R2 = R3):
  R0   AIP-7 as first written: B invalid for good unless available within T_retry = 60 blocks;
       never archive past a pending block.
  R3   sim2.py's R2/R3 as implemented there: re-admission and the archiving guard with margin
       m = 6, but the guard is consulted only while B is rejected, so re-admission lifts it.
  R3p  R3 as AIP-7 Section 4 words it: once fired, the guard holds even after re-admitting B.
  R4   R3p, and a margin for every node on every fork at a mark_live block: no node archives past
       the fork point while the other chain, valid for it or not, is heavier or within m.
  R5   R4, and the guard for every node and both chains: a node that has seen either chain at
       archiving depth (K above the fork point) while it was heavier than the other or within m
       of it never archives past the fork point on a branch without that chain, whether or not it
       has the data and whichever chain it follows. A node that saw the two chains within m of
       each other at depth therefore never archives past the fork point.
  R5h  R5, and a node archives past the fork point only once its archiving condition has held
       without interruption for HOLD = 12 s (at least twice the 3 s relay bound), so that what
       any honest node saw has reached it before it decides (proposed fix).

Adversary strategies (share alpha of block production; it authors B):
  static    its blocks on B's side, published at once (sim2.py's static).
  balance   sim2.py's balancing adversary: half of the convinced set at first, one more node
            released whenever the chain through B falls behind; own blocks on the lighter side.
  overtake  sees every node's state. Phase 1: keeps the chain through B ahead (own blocks on it,
            data released to one more unconvinced node whenever that chain is publicly behind)
            until a node archives B. Phase 2: all own blocks on the other side; when that side leads by
            more than m, the data goes to every node that lacks it. Aimed at a guard that
            re-admission lifts (R3).
  rush      keeps B's chain publicly ahead (so convinced nodes stay on it, unconvinced ones on
            the other), publishes its blocks on the other side up to one block below B's chain
            and keeps the rest as a private stash (and, when that suffices, mines a private block
            on B's side). When it can, at one instant it delivers the stash
            directly to one half of the not-yet-final nodes and its B-side block (if any) to the
            other half, so that the first half sees side 0 ahead by L and the second sees side 1
            ahead by L, both at archiving depth. L = 1 (rush1) targets rules without a margin
            for convinced nodes; L = m + 1 (rushm) targets R4 and R5.
  flip      as rush, but at the moment B's chain first becomes archivable under R4 (at depth,
            ahead by m) it delivers just enough of the stash to the slower half of the convinced
            nodes that they see B ahead by m - 1, then puts every block on the other side and
            withholds the data; once that side leads by m, the held nodes may archive it. Aimed
            at R4 (a margin without persistence).
  jump      as flip, but the overtaking side stays private (published only far below B's chain)
            and goes to the held nodes in one delivery once it leads by m + 1, so that they never
            see it within m. Aimed at R5.

Data scenarios (avail_i for unconvinced nodes):
  recon     PoC-4 step 4, automatic trigger at mark_live (B is the mark_live block): per run
            tau ~ U(140, 335) s; node i at tau * (1 - 0.15 u), u ~ U(0, 1) (the unconvinced
            nodes heal in a burst ending at tau; the median node ~ 7% before the last).
  early     early start: every node has the data 139-234 s after the verdicts (per run
            E ~ U(139, 234), node i at 9.8 + E * (1 - 0.15 u)). In AIP-7 the Live block comes
            D_s = 100 blocks after Pending, so the real tau is 0; this treats the verdict as if it
            came at the Live block, a conservative stand-in.
  never     tau = inf: no reconstructor, or unrecoverable data. The adversary, which holds the
            data, can still release it to any node at any time (it is its strategy's choice).

Metrics per cell: runs that split (two honest nodes archived different sides); runs and share of
nodes not final at the horizon (700 blocks); finality time of h(B) (median, p99); "held" nodes,
which finalized h(B) more than 60 s after the first honest node or never, and their lag behind it.

Every cell has its own seed (derived from its parameters), so tables split across processes by
rule are identical to a single run.

Usage:
  python3 sim3.py control RUNS             > sim3_control.csv
  python3 sim3.py measured3 RUNS [RULES]   > sim3_measured3.csv
  python3 sim3.py adaptive RUNS [RULES [STRATEGIES]] > sim3_adaptive.csv
  python3 sim3.py margin3 RUNS [RULES]     > sim3_margin3.csv
  python3 sim3.py halt 400 R3p,R5,R5h      > sim3_halt.csv
  python3 sim3.py trace SEED STRATEGY RULE ALPHA Q DATA   (prints one run's events; SEED is an
      integer, or TABLE:N for run N of that table's cell, e.g. adaptive:153)
"""
import csv
import heapq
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
HB = 1              # h(B); the fork point is height 0
CROSS = HB + K      # a node whose head is at this height archives h(B)
RULES = ('R0', 'R3', 'R3p', 'R4', 'R5', 'R5h')
HOLD = 12.0  # R5h: seconds the archiving condition must hold (at least twice the relay delay bound)


def data_times(rng, q, data, N):
    """Per-node availability times, the time each node would get the data from reconstruction
    alone (heal), and the convinced and unconvinced nodes."""
    order = list(range(N))
    rng.shuffle(order)
    n_conv = round(q * N)
    conv = set(order[:n_conv])
    if data == 'recon':
        tau = rng.uniform(140.0, 335.0)
    elif data == 'early':
        tau = 9.8 + rng.uniform(139.0, 234.0)
    else:
        tau = math.inf
    heal = [tau * (1 - 0.15 * rng.random()) if tau != math.inf else math.inf for _ in range(N)]
    avail = [rng.uniform(VERDICT_LO, VERDICT_HI) if i in conv else heal[i] for i in range(N)]
    return avail, heal, order[:n_conv], order[n_conv:]


class World:
    def __init__(self, rng, rule, alpha, q, data, strategy, N=64, margin=6, horizon=MAX_BLOCKS,
                 trace=False):
        self.rng, self.rule, self.alpha, self.N, self.m = rng, rule, alpha, N, margin
        self.horizon = horizon
        self.trace = trace
        self.d = [rng.uniform(0.5, 3.0) for _ in range(N)]
        self.avail, self.heal, self.conv0, self.unconv0 = data_times(rng, q, data, N)
        self.H = [[0, -1] for _ in range(N)]   # per node: highest seen block on side 0, side 1
        self.head = [0] * N
        self.arch = [None] * N                 # side archived past the fork point
        self.fin = [math.inf] * N
        self.g = [[False, False] for _ in range(N)]  # guard fired against side 0 / side 1
        self.ok = [None] * N                    # R5h: (side, since) while archiving is allowed
        self.persist = rule in ('R3p', 'R4', 'R5', 'R5h')    # guard survives re-admission
        self.margin_all = rule in ('R4', 'R5', 'R5h')        # margin for nodes that accept B too
        self.sym = rule in ('R5', 'R5h')                     # guard for both chains, every node
        self.hold = HOLD if rule == 'R5h' else 0.0
        self.pub = [0, 1]                       # highest block delivered to anyone, per side
        self.P = [0, 1]                         # adversary's private tips (>= pub)
        self.ev = []
        self.seq = 0
        self.t = 0.0
        self.notes = []
        self.strategy = strategy
        # events for every node: data arrival and T_retry expiry change its view
        for i in range(N):
            if self.avail[i] != math.inf:
                self.push(self.avail[i], i, None, 0)
            self.push(DEADLINE, i, None, 0)
        strategy.setup(self)
        self.deliver(1, 1, 0.0, author=None)  # B, relayed like an honest block

    # ---- events ----
    def push(self, t, i, side, h):
        self.seq += 1
        heapq.heappush(self.ev, (t, self.seq, i, side, h))

    def deliver(self, side, h, t, author=None, targets=None):
        """Publish block (side, h) at time t. targets: nodes the adversary sends it to directly."""
        self.pub[side] = max(self.pub[side], h)
        self.P[side] = max(self.P[side], h)
        if targets is None:
            for i in range(self.N):
                self.push(t if i == author else t + self.d[i], i, side, h)
        else:
            ts = set(targets)
            for i in range(self.N):
                self.push(t + EPS if i in ts else t + EPS + self.d[i], i, side, h)

    def give_data(self, i, t):
        if self.avail[i] > t:
            self.avail[i] = t
            self.push(t, i, None, 0)

    def run_events(self, until):
        ev = self.ev
        while ev and ev[0][0] <= until:
            t, _, i, side, h = heapq.heappop(ev)
            if side is not None and h > self.H[i][side]:
                self.H[i][side] = h
            self.update(i, t)

    # ---- node logic ----
    def accepts(self, i, t):
        a = self.avail[i]
        if a > t:
            return False
        return self.rule != 'R0' or a < DEADLINE

    def update(self, i, t):
        if self.arch[i] is not None:
            self.head[i] = self.arch[i]
            return
        rule, m = self.rule, self.m
        h0, h1 = self.H[i]
        acc = self.accepts(i, t)
        if h1 < 0:
            s = 0
        elif acc:
            s = 1 if h1 > h0 else 0 if h0 > h1 else self.head[i]
        else:
            s = 0
        self.head[i] = s
        g = self.g[i]
        if h1 >= 0 and rule != 'R0':
            if self.sym:
                # symmetric guard: g[x] fires when chain x is at archiving depth while heavier than
                # or within m of the other chain; it forbids archiving the other side for good,
                # whichever chain the node follows and whatever it accepts
                for x, hx, ho in ((0, h0, h1), (1, h1, h0)):
                    if hx >= CROSS and hx + m >= ho:
                        g[x] = True
            elif s == 0 and not acc and h1 >= CROSS and h1 + m >= h0:
                g[1] = True     # AIP-7's guard against the chain through B, which it rejects
        hs = h1 if s else h0
        blocked = hs < CROSS
        if blocked:
            pass
        elif s == 0 and h1 >= 0:
            if not acc:
                if t < DEADLINE:      # pending (not available yet, T_retry not over)
                    blocked = True
                if rule != 'R0' and (g[1] or h0 < h1 + m):
                    blocked = True
            else:
                if self.persist and g[1]:
                    blocked = True
                if self.margin_all and h0 < h1 + m:
                    blocked = True
        elif s == 1:
            if self.margin_all and h1 < h0 + m:
                blocked = True
            if self.sym and g[0]:
                blocked = True
        if blocked:
            self.ok[i] = None
            return
        if self.hold:
            # R5h: the condition must hold continuously for HOLD seconds on the same side
            ok = self.ok[i]
            if ok is None or ok[0] != s:
                self.ok[i] = (s, t)
                self.push(t + self.hold, i, None, 0)
                return
            if t - ok[1] < self.hold:
                return
        self.arch[i] = s
        self.fin[i] = t
        if self.trace:
            self.notes.append(f'{t:8.2f} node {i:2d} (d={self.d[i]:.2f}, conv={acc}) archives side {s} '
                              f'(view: side0 {h0}, side1 {h1})')

    # ---- main loop ----
    def run(self):
        rng = self.rng
        t = 0.0
        n = 0
        while n < self.horizon:
            tn = t + rng.expovariate(1 / BLOCK)
            self.run_events(tn)
            t = self.t = tn
            n += 1
            if rng.random() < self.alpha:
                self.strategy.adv_block(self, t)
            else:
                a = rng.randrange(self.N)
                s = self.head[a]
                h = self.H[a][s] + 1
                self.deliver(s, h, t, author=a)
                self.run_events(t)  # the author sees its own block at once
            self.strategy.after_block(self, t)
            if all(x is not None for x in self.arch):
                break
        self.run_events(t)
        sides = {x for x in self.arch if x is not None}
        split = len(sides) > 1
        stalled = sum(1 for x in self.arch if x is None)
        return split, stalled, self.fin, t


# ---------------------------------------------------------------- strategies
class Static:
    name = 'static'

    def setup(self, w):
        pass

    def adv_block(self, w, t):
        w.deliver(1, w.pub[1] + 1, t)

    def after_block(self, w, t):
        pass


class Balance:
    """sim2.py's balancing adversary."""
    name = 'balance'

    def setup(self, w):
        conv = w.conv0
        start = len(conv) // 2
        self.pool = list(conv[start:])
        for i in self.pool:
            w.avail[i] = w.heal[i]  # held back until released or healed by reconstruction
            if w.heal[i] != math.inf:
                w.push(w.heal[i], i, None, 0)

    def adv_block(self, w, t):
        hb, hn = w.pub[1], w.pub[0]
        if hb < hn and self.pool:
            w.give_data(self.pool.pop(), t)
        s = 1 if hb <= hn else 0
        w.deliver(s, w.pub[s] + 1, t)

    def after_block(self, w, t):
        pass


class Adaptive:
    """Base for the omniscient strategies: knows every node's view, guard and archive."""

    def setup(self, w):
        self.pool = list(w.unconv0)   # nodes it may convince early by serving them
        w.rng.shuffle(self.pool)
        self.done = False

    def unfinal(self, w):
        return [i for i in range(w.N) if w.arch[i] is None]

    def mine_private(self, w, s):
        w.P[s] = max(w.P[s], w.pub[s]) + 1

    def keep_b_ahead(self, w, t):
        """Release data to one unconvinced node while B's chain is publicly behind."""
        if w.pub[1] < w.pub[0]:
            while self.pool:
                i = self.pool.pop()
                if w.avail[i] > t:
                    w.give_data(i, t)
                    break


class Overtake(Adaptive):
    name = 'overtake'

    def setup(self, w):
        super().setup(w)
        self.phase = 1

    def adv_block(self, w, t):
        s = 1 if self.phase == 1 else 0
        w.deliver(s, w.pub[s] + 1, t, targets=range(w.N))

    def after_block(self, w, t):
        if self.phase == 1:
            if any(x == 1 for x in w.arch):
                self.phase = 2
                if w.trace:
                    w.notes.append(f'{t:8.2f} adversary: a node archived B; all blocks to side 0 now')
            else:
                self.keep_b_ahead(w, t)
        elif not self.done and w.pub[0] > w.pub[1] + w.m:
            self.done = True
            for i in range(w.N):
                w.give_data(i, t)
            if w.trace:
                w.notes.append(f'{t:8.2f} adversary: side 0 leads {w.pub[0]}-{w.pub[1]}; data to every node')


class Rush(Adaptive):
    """Split the not-yet-final nodes at the archiving depth with direct deliveries of stashes."""

    def __init__(self, lead):
        self.L = lead
        self.name = 'rush1' if lead == 1 else 'rushm'

    def setup(self, w):
        super().setup(w)
        if self.L > 1:
            self.L = w.m + 1

    def adv_block(self, w, t):
        L = self.L
        if self.done:
            w.deliver(0, w.pub[0] + 1, t, targets=range(w.N))
            return
        if w.pub[1] <= w.pub[0]:
            w.deliver(1, w.pub[1] + 1, t, targets=range(w.N))   # keep B's chain publicly ahead
        elif w.P[0] < max(CROSS, w.pub[1] + L):
            self.mine_private(w, 0)                               # stash on the side without B
        elif max(w.P[1], w.pub[1]) < max(CROSS, w.pub[0] + L):
            self.mine_private(w, 1)                               # a private block at depth on B's side
        else:
            self.mine_private(w, 0)
        self.try_fire(w, t)

    def after_block(self, w, t):
        if not self.done:
            self.keep_b_ahead(w, t)
            self.feed_side0(w, t)
            self.try_fire(w, t)

    def feed_side0(self, w, t):
        """Publish the stash up to one block below B's chain, so unconvinced nodes build on it."""
        top = min(w.P[0], w.pub[1] - 1)
        if top > w.pub[0]:
            w.deliver(0, top, t, targets=range(w.N))

    def try_fire(self, w, t):
        if self.done:
            return
        L = self.L
        p1 = max(w.P[1], w.pub[1])
        # side-1 group sees p1 against pub[0]; side-0 group sees P[0] against pub[1]
        if not (p1 >= CROSS and p1 >= w.pub[0] + L and w.P[0] >= CROSS and w.P[0] >= w.pub[1] + L):
            return
        cand = self.unfinal(w)
        if len(cand) < 2:
            return
        conv = [i for i in cand if w.accepts(i, t)]
        if not conv:
            return
        # convinced nodes split by delay: the slower half gets side 0 first
        conv.sort(key=lambda i: w.d[i])
        half = len(conv) // 2
        s1 = conv[:half] if half else []
        s0 = [i for i in cand if i not in set(s1)]
        if not s1 and p1 == w.pub[1]:
            return
        self.done = True
        if w.trace:
            w.notes.append(f'{t:8.2f} adversary fires: side 0 stash to {len(s0)} nodes '
                           f'(side 0 {w.pub[0]}->{w.P[0]}), side 1 {w.pub[1]}->{p1} to {len(s1)} nodes')
        if p1 > w.pub[1]:
            w.deliver(1, p1, t, targets=s1)
        w.deliver(0, w.P[0], t, targets=s0)


class Flip(Rush):
    """Hold the slower convinced nodes just below R4's margin, then overtake with the other side."""
    name = 'flip'

    def __init__(self):
        Rush.__init__(self, 1)
        self.name = 'flip'

    def setup(self, w):
        Adaptive.setup(self, w)
        self.L = 1

    def adv_block(self, w, t):
        if self.done:
            w.deliver(0, w.pub[0] + 1, t, targets=range(w.N))
            return
        if w.pub[1] <= w.pub[0]:
            w.deliver(1, w.pub[1] + 1, t, targets=range(w.N))
        else:
            self.mine_private(w, 0)
        self.try_fire(w, t)

    def feed_side0(self, w, t):
        top = min(w.P[0], w.pub[1] - w.m)   # keep B's chain ahead by m publicly
        if top > w.pub[0]:
            w.deliver(0, top, t, targets=range(w.N))

    def try_fire(self, w, t):
        if self.done:
            return
        m = w.m
        if w.pub[1] >= CROSS and w.pub[1] >= w.pub[0] + m:
            target = w.pub[1] - m + 1
            if w.P[0] < target:
                return
            cand = [i for i in self.unfinal(w) if w.accepts(i, t)]
            cand.sort(key=lambda i: -w.d[i])
            held = cand[:max(1, len(cand) // 2)]
            self.held = held
            self.done = True
            if w.trace:
                w.notes.append(f'{t:8.2f} adversary: B archivable ({w.pub[1]} vs {w.pub[0]}); side 0 up to '
                               f'{target} to {len(held)} slow convinced nodes; then all blocks to side 0')
            w.deliver(0, target, t, targets=held)


class Jump(Flip):
    """Flip, but the overtaking side is kept private and delivered to the held nodes in one jump,
    so they never see it within m of the chain through B (aimed at R5)."""

    def __init__(self):
        Flip.__init__(self)
        self.name = 'jump'

    def adv_block(self, w, t):
        if self.done:
            self.mine_private(w, 0)
            return
        Flip.adv_block(self, w, t)

    def after_block(self, w, t):
        if not self.done:
            Flip.after_block(self, w, t)
            return
        if not self.jumped:
            # publish the stash only far below B's chain; jump when it leads by m + 1
            top = min(w.P[0], w.pub[1] - w.m - 1)
            if top > w.pub[0]:
                w.deliver(0, top, t, targets=range(w.N))
            if w.P[0] >= w.pub[1] + w.m + 1:
                self.jumped = True
                if w.trace:
                    w.notes.append(f'{t:8.2f} adversary: jump, side 0 {w.pub[0]}->{w.P[0]} vs side 1 {w.pub[1]}')
                w.deliver(0, w.P[0], t, targets=self.held)
        else:
            if w.P[0] > w.pub[0]:
                w.deliver(0, w.P[0], t, targets=range(w.N))

    def try_fire(self, w, t):
        was = self.done
        Flip.try_fire(self, w, t)
        if self.done and not was:
            self.jumped = False


STRATS = {'static': Static, 'balance': Balance, 'overtake': Overtake,
          'rush1': lambda: Rush(1), 'rushm': lambda: Rush(7), 'flip': Flip, 'jump': Jump}


def one(rng, rule, alpha, q, data, strat, trace=False, margin=6):
    w = World(rng, rule, alpha, q, data, STRATS[strat](), margin=margin, trace=trace)
    return w.run(), w


HEADER = ['table', 'rule', 'strategy', 'alpha', 'q', 'data', 'margin', 'nodes', 'runs', 'runs_split',
          'runs_stalled', 'stalled_node_share', 'fin_p50_s', 'fin_p99_s', 'runs_held', 'held_node_share',
          'held_lag_p50_s', 'held_lag_p90_s', 'held_lag_max_s']
HELD = 60.0  # a node is "held" if it finalizes h(B) more than 60 s (10 blocks) after the first node


def q_(xs, p):
    if not xs:
        return ''
    xs = sorted(xs)
    return round(xs[min(len(xs) - 1, int(p * len(xs)))], 1)


def cell(w, runs, table, rule, strat, alpha, q, data, N=64, margin=6):
    """Stall metrics: stalled = not final at the horizon (700 blocks, about 4,200-6,300 s);
    held = finalized h(B) more than HELD s after the first honest node did, or never; its lag is
    fin_i - min_j fin_j (the finality delay the guard or the race caused, net of the slower chain
    growth that withheld or wasted adversarial blocks cause for everyone)."""
    rng = random.Random(f'{table}-{rule}-{strat}-{alpha}-{q}-{data}' + ('' if margin == 6 else f'-m{margin}'))
    splits = stalled_runs = stalled_nodes = held = held_runs = 0
    fins = []
    lags = []
    for _ in range(runs):
        (split, stalled, fin, tend), world = one(rng, rule, alpha, q, data, strat, margin=margin)
        splits += split
        stalled_runs += stalled > 0
        stalled_nodes += stalled
        first = min(fin)
        h_run = 0
        for f in fin:
            if f == math.inf:
                h_run += 1
                continue
            fins.append(f)
            if f - first > HELD:
                h_run += 1
                lags.append(f - first)
        held += h_run
        held_runs += h_run > 0
    w.writerow([table, rule, strat, alpha, q, data, margin, N, runs, splits, stalled_runs,
                round(stalled_nodes / (runs * N), 4), q_(fins, 0.5), q_(fins, 0.99), held_runs,
                round(held / (runs * N), 4), q_(lags, 0.5), q_(lags, 0.9),
                round(max(lags), 1) if lags else ''])
    sys.stdout.flush()


def main():
    table = sys.argv[1]
    if table == 'trace':
        seed, strat, rule, alpha, q, data = sys.argv[2:8]
        alpha, q = float(alpha), float(q)
        if ':' in seed:
            # TABLE:N replays run N (from 0) of that table's cell with these parameters
            tbl, k = seed.split(':')
            rng = random.Random(f'{tbl}-{rule}-{strat}-{alpha}-{q}-{data}')
            for _ in range(int(k)):
                one(rng, rule, alpha, q, data, strat)
        else:
            rng = random.Random(int(seed))
        (split, stalled, fin, tend), w = one(rng, rule, alpha, q, data, strat, trace=True)
        print('\n'.join(w.notes))
        print(f'split={split} stalled_nodes={stalled} end={tend:.0f}s sides={[w.arch.count(s) for s in (0, 1)]}')
        return
    runs = int(sys.argv[2])
    rules = sys.argv[3].split(',') if len(sys.argv) > 3 else RULES
    strats = sys.argv[4].split(',') if len(sys.argv) > 4 else None
    w = csv.writer(sys.stdout)
    if table != 'halt':
        w.writerow(HEADER)
    if table == 'control':
        for rule in rules:
            cell(w, runs, table, rule, 'static', 0.0, 1.0, 'never')
    elif table == 'measured3':
        for rule in rules:
            for strat in ('static', 'balance'):
                for alpha in (0.1, 0.25, 0.33):
                    for q in (0.5, 0.75, 0.88):
                        for data in ('recon', 'early'):
                            cell(w, runs, table, rule, strat, alpha, q, data)
                    for q in (0.0, 0.07, 0.17):
                        cell(w, runs, table, rule, strat, alpha, q, 'never')
    elif table == 'margin3':
        for rule in rules:
            for margin in (6, 12):
                for strat in ('rush1', 'flip', 'jump'):
                    for alpha in (0.33, 0.4):
                        for q in (0.5, 0.75):
                            cell(w, runs, table, rule, strat, alpha, q, 'never', margin=margin)
    elif table == 'halt':
        # the adaptive table's runs again (same seeds), pooled over strategies and q: how many
        # stalls are network-wide, and how many leave nodes stalled although they have the data
        w.writerow(['rule', 'data', 'alpha', 'runs', 'runs_stalled', 'runs_half_stalled', 'runs_all_stalled',
                    'runs_stalled_with_data'])
        for rule in rules:
            for data, alphas in (('recon', (0.4,)), ('never', (0.25, 0.33, 0.4))):
                for alpha in alphas:
                    c = [0] * 5
                    for strat in ('overtake', 'rush1', 'rushm', 'flip', 'jump'):
                        for q in (0.17, 0.5, 0.75, 0.88):
                            rng = random.Random(f'adaptive-{rule}-{strat}-{alpha}-{q}-{data}')
                            for _ in range(runs):
                                (split, st, fin, tend), wd = one(rng, rule, alpha, q, data, strat)
                                with_data = any(wd.arch[i] is None and wd.avail[i] <= tend for i in range(wd.N))
                                for k, v in enumerate((1, st > 0, st >= wd.N // 2, st == wd.N, with_data)):
                                    c[k] += v
                    w.writerow([rule, data, alpha] + c)
                    sys.stdout.flush()
    elif table == 'adaptive':
        for rule in rules:
            for strat in strats or ('overtake', 'rush1', 'rushm', 'flip', 'jump'):
                for alpha in (0.1, 0.25, 0.33, 0.4):
                    for q in (0.17, 0.5, 0.75, 0.88):
                        for data in ('recon', 'never'):
                            cell(w, runs, table, rule, strat, alpha, q, data)


if __name__ == '__main__':
    main()
