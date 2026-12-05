#!/usr/bin/env python3
"""Storage tickets for AIP-6 Section 5.4: rates, volume and cost. Standard library only.

Model (AIP-6 Section 5.4):
- A ticket is a data-slot audit whose chunk lies within the ticket range r_t, for a piece of a
  segment that is Live but not yet Plotted. Each stored copy of such a piece (a replica) yields
  tickets at rate lam per day, which the chain sets from r_t.
- New data-slot fills spread uniformly over the N live segments, so a segment gains
  a = F / N replica-pieces a day, where F is the network's data-slot fills a day.
- Plotted needs enough tickets for its confidence bounds, about E_P = 48 at eps_P = 1e-3, and a
  mean replication since Live of at least R_bar_P = R_min / 2 (with replicas growing linearly,
  the current replication is then about R_min). The era's lam is chosen so that a segment
  collects E_P tickets by the time it reaches R_min: lam = 2 E_P a / (256 R_min)^2.
- A segment is assumed to use 2 E_P tickets before it becomes Plotted (conservative).
Run: python3 -I ticket_capacity.py
"""
import math

BLOCKS_PER_DAY, SLOTS_PER_DAY = 14_400, 86_400
SOLUTIONS_PER_DAY = 14_400 * (1 + 9.93)
PIECES_PER_SECTOR, PHI = 1_000, 0.5
SEGMENT_TIB = 128 * 1_015_808 / 2**40
E_P, R_MIN = 48, 2
TICKETS_PER_SEGMENT = 2 * E_P
TICKET_BYTES, VERIFY_MS_BATCHED, VERIFY_MS_SINGLE = 500, 0.5, 3.0
HISTORY_GIB_PER_DAY = 0.496

def lam(F, N):
    a = F / N
    return 2 * E_P * a / (256 * R_MIN) ** 2, a

print("== Ticket rate and time to Plotted")
cases = [
    ("today: 10,000 sectors/day, 6.9e9 pieces, N = 541k", 10_000, 6.9e9, 541_000),
    ("100x space and plotting, N = 54.1M", 1_000_000, 6.9e11, 54_100_000),
    ("early-2025 plotting (1.4e7/day) at today's N", 14_000_000, 6.0e11, 541_000),
    ("today's plotting, small live set N = 10k", 10_000, 6.9e9, 10_000),
]
for label, sectors_day, pieces, N in cases:
    F = sectors_day * PIECES_PER_SECTOR * (1 - PHI)
    l, a = lam(F, N)
    per_piece_consensus = SOLUTIONS_PER_DAY / pieces
    t_star = 256 * R_MIN / a
    print(f"- {label}")
    print(f"    fills/day {F:.2e}; per segment {a:.3g} replica-pieces/day; R_min={R_MIN} reached after {t_star:,.1f} days")
    print(f"    ticket rate {l:.3g}/replica-piece/day = {l / per_piece_consensus:,.0f}x the consensus rate per piece")
    hits = SOLUTIONS_PER_DAY * (1 - PHI) * 1 / N  # consensus data-slot hits/day on a fully fresh segment
    print(f"    evidence per segment at t*: tickets {E_P} vs consensus hits {hits * t_star / 2:.3g} over the same time")

print(f"\n== Volume: {TICKETS_PER_SEGMENT} tickets per segment that becomes Plotted")
for tib_day in (0.1, 0.3, 10, 130):
    segs = tib_day / SEGMENT_TIB
    t = TICKETS_PER_SEGMENT * segs
    print(f"  {tib_day:>5} TiB/day = {segs:>11,.0f} segments/day -> {t:>12,.0f} tickets/day ({t / BLOCKS_PER_DAY:8.1f} per block); "
          f"{t * TICKET_BYTES / 2**30:7.3f} GiB/day ({t * TICKET_BYTES / 2**30 / HISTORY_GIB_PER_DAY:5.2f}x today's history growth); "
          f"verify {t * VERIFY_MS_BATCHED / 3.6e6:6.2f}-{t * VERIFY_MS_SINGLE / 3.6e6:6.2f} core-hours/day")

print("\n== Stage E1 (tickets in blocks), budget T_blk tickets per block")
for t_blk in (8, 16):
    per_day = t_blk * BLOCKS_PER_DAY
    segs = per_day / TICKETS_PER_SEGMENT
    print(f"  T_blk = {t_blk}: {per_day:,} tickets/day, {per_day * TICKET_BYTES / 2**30:.3f} GiB/day "
          f"({per_day * TICKET_BYTES / 2**30 / HISTORY_GIB_PER_DAY:.2f}x history growth); "
          f"supports {segs:,.0f} segments/day = {segs * SEGMENT_TIB:.2f} TiB/day")
