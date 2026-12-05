#!/usr/bin/env python3
"""Arithmetic behind aip/scale-review-100x.md. Standard library only; no network access.

Inputs are the drafts' own parameters and the mainnet snapshot of 2026-12-05 quoted in them.
Run: python3 -I scale_check.py
"""
import math

BLOCKS_PER_DAY = 14_400          # 6 s blocks on average
VOTES_PER_BLOCK = 9.93           # AIP-1 sample mean (target 9)
PHI = 0.5                        # AIP-3 history share of a sector
SOLUTIONS_PER_DAY = BLOCKS_PER_DAY * (1 + VOTES_PER_BLOCK)
DATA_SLOT_SOLUTIONS_PER_DAY = 72_000   # AIP-6 Section 5.4

RAW_RECORD = 1_015_808           # bytes of source data per record
RECORDS_PER_SEGMENT = 128        # source records per data segment
COMMITMENTS_PER_SEGMENT = 128 * 48
TIB = 2**40
HISTORY_GIB_TODAY, HISTORY_MONTHS = 377, 25

def solution_range(pieces, slot_probability=(1, 6)):
    """subspace-core-primitives pieces_to_solution_range, with Record::NUM_CHUNKS = 2^15 and
    Record::NUM_S_BUCKETS = 2^16."""
    sr = (2**64 - 1) // slot_probability[1] * slot_probability[0] // 2**15 * 2**16
    return sr // pieces

def section(title):
    print(f"\n== {title}")

section("1. Solutions are a fixed-bandwidth measurement")
print(f"solutions per day (blocks + votes): {SOLUTIONS_PER_DAY:,.0f}; data-slot solutions: {DATA_SLOT_SOLUTIONS_PER_DAY:,}")
print("AIP-6 expected hits per day = 72,000 x f_b x n_b / N")
for n_live, label in [(541_000, "today's capacity (64 TiB)"), (54_100_000, "100x capacity")]:
    for n_b in (1, 64, 4096):
        for f_b in (1.0, 0.1):
            hits = DATA_SLOT_SOLUTIONS_PER_DAY * f_b * n_b / n_live
            per_seg = hits / n_b
            print(f"  N={n_live:>11,} ({label}) blob of {n_b:>4} segments, f_b={f_b}: "
                  f"{hits:9.4f} hits/day, {per_seg:.5f} per segment per day "
                  f"(first hit per segment after ~{1 / per_seg:,.0f} days)")
print("AIP-1 V(p): votes per day of a farmer with a given share of space")
for share in (1 / 20_000, 1 / 2_000_000):
    print(f"  share {share:.1e}: {BLOCKS_PER_DAY * VOTES_PER_BLOCK * share:.3f} votes/day")

section("2. AIP-2 fork weight u128::MAX / solution_range against u128")
blocks_per_year = BLOCKS_PER_DAY * 365
for label, pieces in [("today, 6.9e9 pieces (~6.4 PiB)", 6.9e9),
                      ("100x, 6.9e11 pieces", 6.9e11),
                      ("2025 peak, 562.5 PiB", 562.5 * 2**50 / 2**20)]:
    sr = solution_range(int(pieces))
    w = (2**128 - 1) // sr
    blocks_to_overflow = (2**128 - 1) // w
    print(f"  {label}: solution_range = 2^{math.log2(sr):.1f}, weight per block = 2^{math.log2(w):.1f}, "
          f"u128 overflows after {blocks_to_overflow:,.0f} blocks = {blocks_to_overflow / blocks_per_year:.1f} years")

section("3. AIP-6 record commitments enter block history")
today = HISTORY_GIB_TODAY / (HISTORY_MONTHS * 30.4)
print(f"block history growth today: {today:.2f} GiB/day ({HISTORY_GIB_TODAY} GiB in {HISTORY_MONTHS} months)")
for tib_day in (0.1, 10, 130):
    segments = tib_day * TIB / (RECORDS_PER_SEGMENT * RAW_RECORD)
    gib = segments * COMMITMENTS_PER_SEGMENT / 2**30
    print(f"  {tib_day:>5} TiB/day: {segments:>11,.0f} segments/day, {gib:6.2f} GiB/day of commitments "
          f"({gib / today:5.2f}x today's history growth), {segments * COMMITMENTS_PER_SEGMENT / BLOCKS_PER_DAY / 1024:4.0f} KiB per block")

section("4. AIP-3 / AIP-6 capacity and per-era work")
# Capacity is (1 - phi) x space / (2 x 25): half of each sector's slots, two pieces (source and
# parity) per source record, replication 25. With 1,015,808 source bytes per ~1 MiB piece, 6.4 PiB
# gives 63.5 TiB; the drafts round this to 64 TiB (541,000 segments). The rows below use that
# convention, 64 TiB per 6.4 PiB, and scale it with space, so they match the drafts' figures.
for label, pib in [("today", 6.4), ("100x", 640), ("2025 peak", 562.5)]:
    cap_tib = 64 * pib / 6.4
    segments = cap_tib * TIB / (RECORDS_PER_SEGMENT * RAW_RECORD)
    print(f"  {label:>9}: space {pib} PiB -> capacity {cap_tib:,.0f} TiB of source data, "
          f"{segments:,.0f} live segments; hard expiry at 10%/era = {0.1 * segments:,.0f} segments per era")

section("5. AIP-7 sampling load")
sample, k = 664, 75
per_node_per_segment = sample * k
for nodes in (1_000, 10_000, 100_000):
    served = nodes * per_node_per_segment
    print(f"  {nodes:>7,} sampling nodes: {served / 1e6:8.1f} MB served per 124 MiB segment "
          f"({served / (RECORDS_PER_SEGMENT * RAW_RECORD):5.2f}x the source data)")
for tib_day in (0.05, 5, 64):
    segments = tib_day * TIB / (RECORDS_PER_SEGMENT * RAW_RECORD)
    print(f"  per node at {tib_day} TiB/day: {segments * per_node_per_segment / 2**30:7.2f} GiB/day of samples")

section("6. AIP-5 ciphertexts in AIP-3 data segments")
ct_gib = 7.88
for parties, paths in [(3, 1), (3, 2)]:
    per_stake = ct_gib * parties * paths
    stakes_capacity = 64 * 1024 / per_stake
    days_lo, days_hi = per_stake / 1024 / 0.13, per_stake / 1024 / 0.06
    print(f"  n={parties}, paths={paths}: {per_stake:.1f} GiB per stake; 64 TiB holds {stakes_capacity:,.0f} stakes; "
          f"one stake uses {days_lo:.2f}-{days_hi:.2f} days of today's quota; "
          f"400 stakes use {400 * days_lo:.0f}-{400 * days_hi:.0f} days")

section("7. AIP-4 domain state for record commitments")
print(f"  48 bytes per record: {TIB / RAW_RECORD * 48 / 1e6:.0f} MB of domain state per TiB of objects")
