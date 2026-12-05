#!/usr/bin/env python3
"""Per-era runtime work of AIP-3 and AIP-6 at 1x and 100x, and what spreading it over blocks costs.
Standard library only; no network access. Run: python3 -I runtime_work.py
"""
import math, random

TIB = 2**40
RAW_RECORD = 1_015_808
SEG_SOURCE = 128 * RAW_RECORD
ERA_BLOCKS = 2_016
BLOCKS_PER_DAY = 14_400
LEAF_BITS = 256          # one leaf of the live-set sum tree: 256 data indices
FANOUT_ITEM = 16         # tree nodes grouped 4 levels (16 leaves) per storage item
HASH_US = 1.0            # one 64-byte blake2/blake3 compression in the runtime, about 1 us
B_LIVE = 512             # proposed per-block budget, in leaf-word updates
random.seed(7)

def section(t):
    print(f"\n== {t}")

def scenario(label, space_pib, write_tib_day, years_of_writes=2):
    cap_tib = 0.5 * space_pib * 1024 / (2 * 25)
    live = cap_tib * TIB / SEG_SOURCE
    seg_day = write_tib_day * TIB / SEG_SOURCE
    total_ever = live + seg_day * 365 * years_of_writes     # data_index space incl. expired
    return dict(label=label, live=live, seg_day=seg_day, total=total_ever)

S = [scenario("today", 6.4, 0.13), scenario("100x", 640, 5)]   # writes: today's quota, and the review's 100x rate

section("1. Live-set sum tree: size and proofs (data_index space incl. two years of expired writes)")
for s in S:
    leaves = s["total"] / LEAF_BITS
    depth = math.ceil(math.log2(leaves))
    proof = depth * (32 + 8) + 32 + 8
    print(f"  {s['label']:>24}: live {s['live']:>12,.0f}, index space {s['total']:>12,.0f}, "
          f"depth {depth}, proof of live_v[i] {proof} B, tree {leaves * 2 * 40 / 2**20:6.1f} MiB")

section("2. Rebuilding the live-set root each era vs. updating it")
for s in S:
    rebuild_s = s["live"] * HASH_US / 1e6
    print(f"  {s['label']:>24}: rebuild over the live list {rebuild_s:7.1f} s of hashing in one block; "
          f"incremental: only changed leaves")

section("3. Changes per era, and per block when spread over the era")
for s in S:
    expiry_cap = 0.10 * s["live"]
    adds = s["seg_day"] * ERA_BLOCKS / BLOCKS_PER_DAY
    per_block = (expiry_cap + adds) / ERA_BLOCKS
    print(f"  {s['label']:>24}: hard-expiry cap {expiry_cap:>11,.0f}/era, additions {adds:>9,.0f}/era -> "
          f"{per_block:>8,.0f} segment changes per block at the cap")

section("4. Cost per block of B_LIVE leaf updates (simulated: distinct nodes and storage items touched)")
for s in S:
    leaves = int(s["total"] / LEAF_BITS)
    depth = math.ceil(math.log2(leaves))
    trials = []
    for _ in range(5):
        picks = random.sample(range(leaves), B_LIVE)
        nodes, items = set(), set()
        for leaf in picks:
            for lvl in range(depth + 1):
                nodes.add((lvl, leaf >> lvl))
                items.add((lvl // 4, leaf >> (4 * (lvl // 4) + 4)))
        trials.append((len(nodes), len(items)))
    n_nodes = sum(t[0] for t in trials) / len(trials)
    n_items = sum(t[1] for t in trials) / len(trials)
    per_era = B_LIVE * ERA_BLOCKS
    print(f"  {s['label']:>24}: {B_LIVE} leaf updates -> {n_nodes:,.0f} hashes ({n_nodes * HASH_US / 1e3:4.1f} ms), "
          f"{n_items:,.0f} storage items written; capacity {per_era:,} leaf updates per era "
          f"= {per_era / s['live'] * 100:5.2f}% of live segments if every change is a separate leaf")

section("5. Blobs awaiting Recoverable: per-segment counters kept only until then")
for s in S:
    for days in (1, 55):
        segs = s["seg_day"] * days
        print(f"  {s['label']:>24}, {days:>2} days to Recoverable: {segs:>11,.0f} segments with counters, "
              f"{segs * 16 / 2**20:8.1f} MiB at 16 B each (vs {s['live'] * 16 / 2**20:8.1f} MiB for every live segment)")

section("6. Demotion checks: every Live blob each era vs. threshold queues")
for s in S:
    blobs_all = s["live"] / 8           # mean blob of 8 segments
    print(f"  {s['label']:>24}: scan of all blobs {blobs_all:>10,.0f}/era ({blobs_all / ERA_BLOCKS:6.0f}/block); "
          f"queued: O(log) per hit, plus one check per blob whose threshold is crossed")
