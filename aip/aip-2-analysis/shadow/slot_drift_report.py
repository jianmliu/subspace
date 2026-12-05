#!/usr/bin/env python3
"""Report on pot_slot_drift.py output: realized seconds per PoT slot on mainnet, and the offset of
today's slot numbers from AIP-2's wall-clock slots `chain_genesis_time + s`.

Usage: python3 -I slot_drift_report.py POT_SLOTS.json
"""
import json, sys

def main(path):
    d = json.load(open(path))
    rows = [r for r in d['rows'] if r['slot'] is not None]
    recent = [r for r in rows if r['block'] > d['head'] - 50_000]
    def rate(a, b):
        return (b['timestamp_ms'] - a['timestamp_ms']) / 1000 / (b['slot'] - a['slot'])
    print(f'samples {len(rows)}, head {d["head"]}')
    first, last = rows[0], rows[-1]
    print(f'since block {first["block"]}: {rate(first, last):.4f} s per slot over {(last["timestamp_ms"] - first["timestamp_ms"]) / 86400000:.0f} days')
    if len(recent) > 2:
        print(f'recent {recent[-1]["block"] - recent[0]["block"]} blocks: {rate(recent[0], recent[-1]):.4f} s per slot; '
              f'{(recent[-1]["block"] - recent[0]["block"]) / ((recent[-1]["timestamp_ms"] - recent[0]["timestamp_ms"]) / 1000):.4f} blocks per s '
              f'({(recent[-1]["timestamp_ms"] - recent[0]["timestamp_ms"]) / 1000 / (recent[-1]["block"] - recent[0]["block"]):.2f} s per block)')
        rates = [rate(a, b) for a, b in zip(recent, recent[1:])]
        print(f'between consecutive recent samples: {min(rates):.4f}-{max(rates):.4f} s per slot')
    g1 = next(r for r in rows if r['block'] == 1)
    # Wall-clock slot implied by the timestamp of block 1 and its slot number
    genesis_time = g1['timestamp_ms'] / 1000 - g1['slot']
    off = (last['timestamp_ms'] / 1000 - genesis_time) - last['slot']
    print(f'if slots had been wall-clock since block 1, the head would be at slot {last["slot"] + off:,.0f} instead of {last["slot"]:,}: '
          f'offset {off:,.0f} slots ({off / 86400:.1f} days)')

if __name__ == '__main__':
    main(sys.argv[1])
