#!/usr/bin/env python3
"""Exact size of the AIP-2 timestamp transaction, by serializing it (dummy keys and signatures).

Transaction: version 2, one input (P2TR key path or P2WPKH), three outputs:
  1. OP_RETURN with the 72-byte AIP-2 payload (Section 6),
  2. P2TR change,
  3. P2TR dust output, 330 sats, to the reward recipient's Taproot key.
Weight = 4 x non-witness bytes + witness bytes; vsize = ceil(weight / 4) (BIP 141).

Usage: python3 -I tx_vsize.py
"""
import math

def varint(n):
    assert n < 0xfd
    return bytes([n])

def out(value, spk):
    return value.to_bytes(8, 'little') + varint(len(spk)) + spk

def tx(witness_items, dust=True):
    payload = b'AIP2' + bytes(4) + bytes(8) + bytes(32) + bytes(24)        # magic, genesis prefix, number, hash, segment header prefix
    assert len(payload) == 72
    op_return = b'\x6a' + bytes([len(payload)]) + payload                  # OP_RETURN, direct push (72 <= 75)
    p2tr = b'\x51\x20' + bytes(32)                                         # OP_1 <32-byte x-only key>
    txin = bytes(32) + (0).to_bytes(4, 'little') + varint(0) + (0xfffffffd).to_bytes(4, 'little')
    outs = [out(0, op_return), out(100_000, p2tr)] + ([out(330, p2tr)] if dust else [])
    base = (2).to_bytes(4, 'little') + varint(1) + txin + varint(len(outs)) + b''.join(outs) + bytes(4)
    wit = b'\x00\x01' + varint(len(witness_items)) + b''.join(varint(len(w)) + w for w in witness_items)
    parts = dict(version=4, input_count=1, input=len(txin), output_count=1,
                 op_return_output=len(outs[0]), p2tr_change_output=len(outs[1]), p2tr_dust_output=len(outs[2]) if dust else 0,
                 locktime=4)
    assert sum(parts.values()) == len(base)
    return base, wit, parts, len(op_return)

def report(name, witness_items, dust=True):
    base, wit, parts, opret_script = tx(witness_items, dust)
    weight = 4 * len(base) + len(wit)
    print(f'{name}:')
    for k, v in parts.items():
        print(f'  {k:20s} {v:4d} bytes  x4 = {4 * v:4d} WU')
    print(f'  {"non-witness total":20s} {len(base):4d} bytes  x4 = {4 * len(base):4d} WU')
    print(f'  {"marker+flag+witness":20s} {len(wit):4d} bytes  x1 = {len(wit):4d} WU  '
          f'(2 marker/flag + {len(wit) - 2} witness: items {[len(w) for w in witness_items]})')
    print(f'  weight {weight} WU, vsize {math.ceil(weight / 4)} vB (weight/4 = {weight / 4})')
    return math.ceil(weight / 4), opret_script

if __name__ == '__main__':
    v1, s = report('1 P2TR key-path input (64-byte Schnorr signature, SIGHASH_DEFAULT)', [bytes(64)])
    v2, _ = report('1 P2WPKH input (72-byte DER signature incl. sighash byte, 33-byte key)', [bytes(72), bytes(33)])
    v3, _ = report('1 P2WPKH input, low-R signature (71 bytes)', [bytes(71), bytes(33)])
    v4, _ = report('Variant: 1 P2TR input, no dust output (reward to the change output\'s key)', [bytes(64)], dust=False)
    print(f'\nOP_RETURN scriptPubKey: {s} bytes (OP_RETURN + 1-byte push opcode + 72); within the pre-v30 Bitcoin Core '
          f'-datacarriersize default of 83 bytes, so standard under old and new relay policy (one OP_RETURN output).')
    print(f'vsize: P2TR {v1} vB, P2WPKH {v2} vB ({v3} vB low-R). Dust output 330 sats is extra value, not vsize.')
    print(f'Without the dust output (reward key = change output key): {v4} vB and no 330-sat dust.')
    print(f'Spending the 330-sat dust later costs one P2TR key-path input, 57.5 vB: uneconomic above {330 / 57.5:.1f} sat/vB.')
