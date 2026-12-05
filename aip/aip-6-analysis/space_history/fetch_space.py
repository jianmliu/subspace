"""Sample Subspace.SolutionRanges over mainnet history and convert it to network space.

Usage: python3 -I fetch_space.py STEP OUT.jsonl
Needs an archive node (historical state) and `pip install substrate-interface`.
"""
import datetime
import json
import sys

from substrateinterface import SubstrateInterface

STEP = int(sys.argv[1])
OUT = sys.argv[2]
MAX = 2**64 - 1
s = SubstrateInterface(url="wss://rpc-0.mainnet.autonomys.xyz/ws")
head = s.get_block_header()["header"]["number"]
print("head", head, flush=True)


def pieces(solution_range):
    # Inverse of pieces_to_solution_range: MAX / 6 / NUM_CHUNKS * NUM_S_BUCKETS / pieces,
    # NUM_CHUNKS = 2^15, NUM_S_BUCKETS = 2^16, slot probability 1/6.
    return MAX // 6 * 1 // 2**15 * 2**16 / solution_range


with open(OUT, "w") as f:
    for n in list(range(STEP, head, STEP)) + [head]:
        try:
            h = s.get_block_hash(n)
            sr = s.query("Subspace", "SolutionRanges", block_hash=h).value
            ts = s.query("Timestamp", "Now", block_hash=h).value
            p = pieces(sr["current"])
            date = datetime.datetime.fromtimestamp(ts / 1000, datetime.UTC).strftime("%Y-%m-%d")
            rec = {"block": n, "ts": ts, "date": date, "solution_range": sr["current"],
                   "pieces": p, "pib": p * 2**20 / 2**50}
        except Exception as e:
            rec = {"block": n, "error": str(e)[:200]}
        f.write(json.dumps(rec) + "\n")
        f.flush()
        print(rec.get("date"), n, round(rec.get("pib", -1), 1), rec.get("error", ""), flush=True)
