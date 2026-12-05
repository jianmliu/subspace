"""Fetch the real Bitcoin mainnet data the pallet tests use, from mempool.space.

  python3 -I fetch.py

Writes:
- headers_975734_977800.bin: 2,067 raw 80-byte headers, heights 975,734 to 977,800. The first
  eleven (to the retarget height 975,744) are the tests' checkpoint; the rest cross the next
  retarget at 977,760.
- merkle_977780.json: transactions of block 977,780 with their Merkle branches, computed here
  from the block's full txid list and checked against its header's Merkle root.

Every header is rebuilt from its fields and checked against the block hash the API reports.
"""

import hashlib
import json
import sys
import time
import urllib.request

API = "https://mempool.space/api"
FIRST, LAST = 975_734, 977_800
MERKLE_HEIGHT = 977_780


def get(path, as_json=True):
    for attempt in range(5):
        try:
            with urllib.request.urlopen(API + path, timeout=30) as r:
                data = r.read()
            return json.loads(data) if as_json else data.decode()
        except Exception as e:  # noqa: BLE001
            print(f"retry {path}: {e}", file=sys.stderr)
            time.sleep(2 ** attempt)
    raise SystemExit(f"failed: {path}")


def dsha(b):
    return hashlib.sha256(hashlib.sha256(b).digest()).digest()


def header_bytes(b):
    return (
        b["version"].to_bytes(4, "little", signed=b["version"] < 0)
        + bytes.fromhex(b["previousblockhash"])[::-1]
        + bytes.fromhex(b["merkle_root"])[::-1]
        + b["timestamp"].to_bytes(4, "little")
        + b["bits"].to_bytes(4, "little")
        + b["nonce"].to_bytes(4, "little")
    )


def headers():
    by_height = {}
    height = LAST
    while height >= FIRST:
        # Up to 15 blocks ending at `height`, newest first
        for b in get(f"/v1/blocks/{height}"):
            by_height[b["height"]] = b
        height = min(by_height) - 1
    out = bytearray()
    for h in range(FIRST, LAST + 1):
        b = by_height[h]
        raw = header_bytes(b)
        assert dsha(raw)[::-1].hex() == b["id"], h
        if h > FIRST:
            assert raw[4:36][::-1].hex() == by_height[h - 1]["id"], h
        out += raw
    with open("headers_975734_977800.bin", "wb") as f:
        f.write(out)
    print(f"headers {FIRST}..{LAST}: {len(out) // 80}")
    return by_height


def branch(txids, index):
    """Sibling hashes from leaf to root, internal byte order; odd levels duplicate the last."""
    level = [bytes.fromhex(t)[::-1] for t in txids]
    out = []
    while len(level) > 1:
        if len(level) % 2:
            level.append(level[-1])
        out.append(level[index ^ 1])
        level = [dsha(level[i] + level[i + 1]) for i in range(0, len(level), 2)]
        index //= 2
    return out, level[0]


def merkle(by_height):
    block = by_height[MERKLE_HEIGHT]
    txids = get(f"/block/{block['id']}/txids")
    assert len(txids) == block["tx_count"]
    # Pick: the coinbase, the first transaction with an OP_RETURN output, the first spending a
    # segwit input, and the last transaction (an odd leaf count duplicates it)
    picks = {0: "coinbase", len(txids) - 1: "last"}
    start = 0
    want = {"op_return", "segwit"}
    while want and start < len(txids):
        for i, tx in enumerate(get(f"/block/{block['id']}/txs/{start}")):
            index = start + i
            if "op_return" in want and any(o["scriptpubkey_type"] == "op_return" for o in tx["vout"]) and index != 0:
                picks.setdefault(index, "op_return")
                want.discard("op_return")
            if "segwit" in want and any(v.get("witness") for v in tx["vin"]) and index != 0:
                picks.setdefault(index, "segwit")
                want.discard("segwit")
        start += 25
    entries = []
    root = bytes.fromhex(block["merkle_root"])[::-1]
    for index, kind in sorted(picks.items()):
        sibs, computed = branch(txids, index)
        assert computed == root
        raw = get(f"/tx/{txids[index]}/hex", as_json=False)
        entries.append({
            "kind": kind,
            "index": index,
            "txid": txids[index],
            "raw": raw,
            "branch": [s.hex() for s in sibs],
        })
    out = {
        "height": MERKLE_HEIGHT,
        "hash": block["id"],
        "merkle_root": block["merkle_root"],
        "tx_count": len(txids),
        "transactions": entries,
    }
    with open(f"merkle_{MERKLE_HEIGHT}.json", "w") as f:
        json.dump(out, f, indent=1)
    print(f"merkle {MERKLE_HEIGHT}: {len(txids)} txs, picked {[(e['index'], e['kind']) for e in entries]}")


merkle(headers())
