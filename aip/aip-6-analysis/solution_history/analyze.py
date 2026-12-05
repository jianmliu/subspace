"""Test AIP-6's plotting-rate estimator on mainnet block solutions.

Usage: python3 -I analyze.py mainnet_solutions_every250.jsonl mainnet_segments_every2016.jsonl \
           ../space_history/mainnet_space_every20000.jsonl
Standard library only.

For each window of K_R eras it computes:
  net      net growth of sectors a day (space history); a lower bound on plotting
  draft    AIP-6 as drafted: f x S / days, f = share of solutions with history_size > H(start)
  x2       the same with the time-averaging bias removed: 2 f x S / days
  wtd      sum(x_i) / sum(tau_i / S_i): the rate that makes the expected share at each sample,
           rate x tau_i / S_i, match what was seen (tau_i = days since the window start)
  seg      wtd, but with the window starting when segment H(start) was archived and counting
           history_size >= H(start), so sectors plotted before the next segment are not missed
"""
import bisect
import json
import math
import sys

ERA = 2016
K_R = 48
PIECES_PER_SECTOR = 1000

sol = [json.loads(line) for line in open(sys.argv[1])]
seg = [json.loads(line) for line in open(sys.argv[2])]
spc = [json.loads(line) for line in open(sys.argv[3])]
bad = [r for r in sol + seg if "error" in r]
sol = [r for r in sol if "history_size" in r]
seg = [r for r in seg if "segments" in r]
spc = [r for r in spc if "pieces" in r]
print(f"solutions {len(sol)}, segment samples {len(seg)}, space samples {len(spc)}, errors {len(bad)}")

sb = [r["block"] for r in spc]


def interp(block, key):
    i = min(max(bisect.bisect_right(sb, block) - 1, 0), len(spc) - 2)
    a, b = spc[i], spc[i + 1]
    t = (block - a["block"]) / (b["block"] - a["block"])
    return a[key] + t * (b[key] - a[key])


def day(block):
    return interp(block, "ts") / 86_400_000


def sectors(block):
    return interp(block, "pieces") / PIECES_PER_SECTOR


gb = [r["block"] for r in seg]


def history(block):
    """Archived segments at the last sampled era boundary at or before `block`."""
    return seg[max(bisect.bisect_right(gb, block) - 1, 0)]["segments"]


def archived_at(h):
    """First sampled block at which the history size had reached h (era resolution)."""
    i = next(i for i, r in enumerate(seg) if r["segments"] >= h)
    return seg[i]["block"]


# Sanity: a solution's history_size can never exceed the archived history at its block.
over = [r for r in sol if r["history_size"] > history(r["block"]) + 1]
print(f"solutions claiming history_size above the archived count (+1 for era sampling): {len(over)}")

# How far behind the newest sectors are: lag between archived history and the highest
# history_size seen among recent solutions.
print("\nhistory size: archived vs highest seen in the era's sampled solutions")
for r in seg[:: len(seg) // 12] + [seg[-2]]:
    near = [s["history_size"] for s in sol if r["block"] <= s["block"] < r["block"] + ERA]
    if near:
        print(f"  block {r['block']:>9}  archived {r['segments']:>5}  highest seen {max(near):>5}  n {len(near)}")

sbk = [r["block"] for r in sol]


def window(b0):
    b1 = b0 + K_R * ERA
    xs = sol[bisect.bisect_left(sbk, b0): bisect.bisect_left(sbk, b1)]
    if not xs:
        return None
    h0 = history(b0)
    d0, d1 = day(b0), day(b1)
    days = d1 - d0
    s1 = sectors(b1)
    new = [r["history_size"] > h0 for r in xs]
    f = sum(new) / len(new)
    wden = sum((day(r["block"]) - d0) / sectors(r["block"]) for r in xs)
    wtd = sum(new) / wden
    # Window from the archiving of segment h0: sectors with history_size >= h0 were plotted after it.
    a0 = archived_at(h0)
    da = day(a0)
    new_s = [r["history_size"] >= h0 for r in xs]
    sden = sum((day(r["block"]) - da) / sectors(r["block"]) for r in xs)
    return {
        "b0": b0, "date": spc[min(bisect.bisect_right(sb, b0), len(spc) - 1)]["date"], "n": len(xs),
        "S": s1, "f": f, "se_f": math.sqrt(f * (1 - f) / len(xs)),
        "net": (s1 - sectors(b0)) / days,
        "draft": f * s1 / days, "x2": 2 * f * s1 / days, "wtd": wtd,
        "seg": sum(new_s) / sden, "lead": d0 - da,
    }


rows = [w for b0 in range(ERA, sbk[-1] - K_R * ERA, K_R * ERA) if (w := window(b0))]
print(f"\nwindows of K_R = {K_R} eras ({K_R * ERA} blocks), sectors a day")
print(" start       n     S(end)     f    ±se      net      draft         x2        wtd        seg  seg lead d")
for w in rows:
    print(f" {w['date']} {w['n']:>4} {w['S']:>10.3e} {w['f']:.3f} {w['se_f']:.3f} {w['net']:>10.3e} "
          f"{w['draft']:>10.3e} {w['x2']:>10.3e} {w['wtd']:>10.3e} {w['seg']:>10.3e} {w['lead']:>5.2f}")

growth = [w for w in rows if w["net"] > 0]
print("\nwindows with net growth: estimator / net growth (should be >= 1; near 1 when nothing expires)")
for k in ("draft", "x2", "wtd", "seg"):
    q = sorted(w[k] / w["net"] for w in growth)
    print(f"  {k:>5}: median {q[len(q) // 2]:.2f}, min {q[0]:.2f}, max {q[-1]:.2f}, below 1 in {sum(x < 1 for x in q)} of {len(q)}")


# Age profile: at a date T, the share of solutions (one week of samples from T) whose sector was
# plotted after T - L, i.e. history_size >= the history size archived at T - L. Anchoring the
# window's start in the past and measuring at its end avoids the time-averaging bias, and the
# implied mean plotting rate over L is share x S / L.
def block_at(d):
    i = min(max(bisect.bisect_right([day(r["block"]) for r in spc], d) - 1, 0), len(spc) - 2)
    a, b = spc[i], spc[i + 1]
    da, db = a["ts"] / 86_400_000, b["ts"] / 86_400_000
    return int(a["block"] + (d - da) / (db - da) * (b["block"] - a["block"]))


print("\nage profile of plotted space: share of solutions plotted in the last L days, and the mean rate it implies")
print("    T (week from)    S      " + "".join(f"   L={L:<3}d share  rate/day" for L in (7, 30, 90, 365)))
for date_block in [189_000, 600_000, 1_000_000, 2_000_000, 3_000_000, 4_500_000, 6_000_000, 7_500_000,
                   9_000_000, 10_000_000, sbk[-1] - K_R * ERA // 7 * 7]:
    b1 = date_block + 7 * 14_400
    xs = sol[bisect.bisect_left(sbk, date_block): bisect.bisect_left(sbk, b1)]
    s = sectors(date_block)
    d = day(date_block)
    cells = []
    for L in (7, 30, 90, 365):
        if d - L < day(spc[0]["block"]):
            cells.append(f"{'-':>21}")
            continue
        h = history(block_at(d - L))
        share = sum(r["history_size"] >= h for r in xs) / len(xs)
        cells.append(f"{share:>11.3f} {share * s / L:>9.2e}")
    date = spc[min(bisect.bisect_right(sb, date_block), len(spc) - 1)]["date"]
    print(f"  {date} {len(xs):>4} {s:>9.2e} " + "".join(cells))
