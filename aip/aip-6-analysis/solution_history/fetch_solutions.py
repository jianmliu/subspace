"""Sample the block solution's history_size over mainnet history, and the archived history size.

Usage: python3 -I fetch_solutions.py KIND STEP OUT.jsonl [THREADS]
  KIND solutions: every STEP-th block, the author's solution from the header pre-digest
                  (public key, sector index, history_size; slot).
  KIND segments:  every STEP-th block, Subspace.CounterForSegmentCommitment, the number of
                  archived segments, which is the history size a sector plotted then would carry.
Needs an archive node and `pip install substrate-interface`.
"""
import json
import sys
import threading
from concurrent.futures import ThreadPoolExecutor

from substrateinterface import SubstrateInterface

URL = "wss://rpc-0.mainnet.autonomys.xyz/ws"
KIND, STEP, OUT = sys.argv[1], int(sys.argv[2]), sys.argv[3]
THREADS = int(sys.argv[4]) if len(sys.argv) > 4 else 8
local = threading.local()


def api():
    if not hasattr(local, "s"):
        local.s = SubstrateInterface(url=URL)
    return local.s


def pre_digest(header):
    # DigestItem::PreRuntime = 0x06, engine id b"SUB_", SCALE Vec<u8> of PreDigest::V0:
    # variant u8, slot u64, Solution { public_key [32], reward_address [32], sector_index u16,
    # history_size u64, ... } (sp-consensus-subspace digests.rs, subspace-core-primitives solutions.rs)
    for log in header["digest"]["logs"]:
        b = bytes.fromhex(log[2:])
        if b[0] == 6 and b[1:5] == b"SUB_":
            mode = b[5] & 3
            p = b[5 + (1, 2, 4)[mode]:]
            return {
                "slot": int.from_bytes(p[1:9], "little"),
                "public_key": p[9:41].hex(),
                "sector_index": int.from_bytes(p[73:75], "little"),
                "history_size": int.from_bytes(p[75:83], "little"),
            }
    raise ValueError("no SUB_ pre-runtime digest")


def fetch(n):
    for attempt in range(3):
        try:
            s = api()
            h = s.get_block_hash(n)
            if KIND == "solutions":
                return {"block": n, **pre_digest(s.rpc_request("chain_getHeader", [h])["result"])}
            return {"block": n, "segments": s.query("Subspace", "CounterForSegmentCommitment", block_hash=h).value}
        except Exception as e:
            err = str(e)[:200]
            local.__dict__.pop("s", None)
    return {"block": n, "error": err}


head = SubstrateInterface(url=URL).get_block_header()["header"]["number"]
blocks = list(range(STEP, head, STEP))
print("head", head, "samples", len(blocks), flush=True)
with open(OUT, "w") as f, ThreadPoolExecutor(THREADS) as ex:
    for i, rec in enumerate(ex.map(fetch, blocks)):
        f.write(json.dumps(rec) + "\n")
        if i % 500 == 0:
            f.flush()
            print(i, rec, flush=True)
