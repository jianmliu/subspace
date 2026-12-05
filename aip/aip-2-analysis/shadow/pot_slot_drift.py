#!/usr/bin/env python3
"""AIP-2 shadow mode, part 3: how today's proof-of-time slots relate to wall-clock time on mainnet.

AIP-2 makes slot `s` start at `chain_genesis_time + s` seconds. Today a slot ends when the PoT chain
completes its iterations, so slot time drifts with timekeeper speed and parameter changes. This reads
mainnet blocks (slot from the Subspace pre-digest, `Timestamp.Now`) and reports the realized seconds
per slot and the offset a switch to wall-clock slots would introduce.

Usage: python3 -I pot_slot_drift.py SAMPLES SPAN_BLOCKS OUT.json   (pip install substrate-interface)
"""
import json, struct, sys, time
from substrateinterface import SubstrateInterface

URL = 'https://rpc-0.mainnet.autonomys.xyz'
s = SubstrateInterface(url=URL)

def call(method, params):
    global s
    for attempt in range(6):
        try:
            return s.rpc_request(method, params)['result']
        except Exception:
            time.sleep(2 * (attempt + 1)); s = SubstrateInterface(url=URL)
    raise RuntimeError(method)

def slot_of(header):
    for log in header['digest']['logs']:
        b = bytes.fromhex(log[2:])
        if b[0] == 6 and b[1:5] == b'SUB_':
            off = 5 + {0: 1, 1: 2, 2: 4}[b[5] & 3]
            p = b[off:]
            assert p[0] == 0, 'unknown PreDigest version'
            return struct.unpack_from('<Q', p, 1)[0]
    return None

def sample(n):
    bh = call('chain_getBlockHash', [n])
    slot = slot_of(call('chain_getHeader', [bh]))
    for attempt in range(6):
        try:
            ts = s.query('Timestamp', 'Now', block_hash=bh).value
            break
        except Exception:
            time.sleep(2 * (attempt + 1))
    return dict(block=n, slot=slot, timestamp_ms=ts)

def main(samples, span, out):
    head = int(call('chain_getHeader', [])['number'], 16)
    rows = [sample(head - 10 - k * (span // samples)) for k in range(samples)]
    rows += [sample(n) for n in (1, 2, 100_000, 1_000_000) if n < head]
    rows.sort(key=lambda r: r['block'])
    json.dump(dict(head=head, rows=rows), open(out, 'w'))
    print(f'{len(rows)} samples up to block {head}')

if __name__ == '__main__':
    main(int(sys.argv[1]), int(sys.argv[2]), sys.argv[3])
