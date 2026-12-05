#!/usr/bin/env python3
"""Write a DRND1 input for the drand SP1 guest from quicknet beacons.

Usage: python3 -I trace.py BEACONS.jsonl N MODE OUT.bin [--tamper I]
MODE 0 verifies each beacon separately, 1 as one batch. --tamper I flips a bit of round I's
signature (it then usually fails to decompress, which the guest rejects with exit code 1),
--wrong-round I pairs signature I with the next round number (a valid point, wrong message).
"""
import json, struct, sys
PK = bytes.fromhex('83cf0f2896adee7eb8b5f01fcad3912212c437e0073e911fb90022d3e760183c8c4b450b6a0a6c3ac6a5776a2d1064510d1fec758c921cc22b0e17e63aaf4bcb5ed66304de9cf809bd274ca73bab4af5a6e9c76a4bc09e76eae8991ef5ece45a')
def main():
    path, n, mode, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
    opts = dict(zip(sys.argv[5::2], sys.argv[6::2]))
    beacons = [json.loads(l) for l in open(path) if l.strip()][:n]
    assert len(beacons) == n
    buf = bytearray(b'DRND1') + bytes([mode]) + PK + struct.pack('<I', n)
    for i, b in enumerate(beacons):
        rnd, sig = b['round'], bytearray(bytes.fromhex(b['signature']))
        if '--tamper' in opts and i == int(opts['--tamper']): sig[20] ^= 1
        if '--wrong-round' in opts and i == int(opts['--wrong-round']): rnd += 1
        buf += struct.pack('>Q', rnd) + sig
    open(out, 'wb').write(buf)
    print(f'{n} beacons, mode {mode}, {len(buf)} bytes')
if __name__ == '__main__':
    main()
