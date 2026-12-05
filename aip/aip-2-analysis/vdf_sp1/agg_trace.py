#!/usr/bin/env python3
"""Aggregated verification trace: one Wesolowski proof for all k slot outputs of a segment.

Usage: python3 -I agg_trace.py BITS K SLOT_ITERS OUT.bin [--fake J] [--unreduced J] [--skip-prime 1] [--seg ID]

Trace format AVDF4: the AVDF3 header of trace.py (the guest derives D and x itself), then the
outputs, pi, and the hints. Slot outputs y_i = x^(2^(i*SLOT_ITERS)), i = 1..K. With 128-bit
Fiat-Shamir coefficients c_i = H(header, D, y_1..y_K, i) and a 256-bit prime
ell = H(header, D, y_1..y_K), the verifier checks
    pi^ell * x^(E mod ell) == prod_i y_i^(c_i),   E = sum_i c_i 2^(i*SLOT_ITERS).
The left side uses the multi-exponentiation of trace.py; the right side uses Pippenger with
window C = 6, skipping compositions with the identity. The guest follows the same order and
consumes one hint record per composition.

--fake J replaces y_J by y_J * x and computes every hint honestly for the fake data, so only
the batch equation can reject it. --unreduced J sends y_J as an equivalent but unreduced form
(a, b + 2a, a + b + c), and --skip-prime 1 claims the first prime candidate composite with a bogus
witness; the guest must reject both.
"""
import hashlib, os, struct, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import trace as TR
V = TR.V

COEFF_BITS, C = 128, 6

def coeffs(hdr, D, ys):
    # x is fixed by D, so the header, D, and the outputs determine the whole statement
    data = b'aigg-vdf-agg' + hdr + TR.enc_int(D) + TR.enc_forms(ys)
    base = hashlib.sha256(data).digest()
    return [int.from_bytes(hashlib.sha256(base + struct.pack('<I', i)).digest()[:COEFF_BITS // 8], 'little')
            for i in range(len(ys))]

def ell_of(hdr, D, ys):
    data = b'aigg-vdf-h2p' + hdr + TR.enc_int(D) + TR.enc_forms(ys)
    i = 0
    while True:
        n = int.from_bytes(hashlib.sha256(data + struct.pack('<I', i)).digest(), 'big') | (1 << 255) | 1
        if TR.mr(n): return n
        i += 1

def mul(a, b):  # None is the identity; compositions with it are skipped
    if a is None: return b
    if b is None: return a
    return TR.compose_hinted(a, b)

def pippenger(bases, exps):
    acc = None
    for w in reversed(range(-(-COEFF_BITS // C))):
        for _ in range(C):
            acc = mul(acc, acc) if acc is not None else None
        buckets = [None] * (1 << C)
        for b, e in zip(bases, exps):
            d = (e >> (w * C)) & ((1 << C) - 1)
            if d: buckets[d] = mul(buckets[d], b)
        running = total = None
        for d in range((1 << C) - 1, 0, -1):
            running = mul(running, buckets[d])
            total = mul(total, running)
        acc = mul(acc, total)
    return acc

def main():
    bits, k, slot = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
    out = sys.argv[4]
    opts = dict(zip(sys.argv[5::2], sys.argv[6::2]))
    fake = int(opts['--fake']) if '--fake' in opts else None
    seg_id = int(opts.get('--seg', 1))
    unreduced = int(opts['--unreduced']) if '--unreduced' in opts else None
    D, counter, proofs = TR.derive_discriminant(seg_id, TR.RAND, bits, int(opts.get('--skip-prime', 0)))
    hdr = TR.header(seg_id, TR.RAND, bits, slot, k)
    x = V.generator(D)
    ys, y = [], x
    for _ in range(k):
        y = V.evaluate(y, slot, D)
        ys.append(y)
    true_ys = list(ys)
    if fake is not None:
        ys[fake - 1] = V.compose(ys[fake - 1], x)
    cs = coeffs(hdr, D, ys)
    ell = ell_of(hdr, D, ys)
    E = sum(c << (i * slot) for i, c in enumerate(cs, start=1))
    # the prover computes pi from the true outputs; a faked output cannot be made consistent
    E_true = E
    pi = V.power(x, E_true // ell, D)
    r = E % ell
    lhs = TR.multi_power(pi, ell, x, r, D)
    rhs = pippenger(ys, cs)
    assert (lhs == rhs) == (fake is None), "batch equation should hold exactly for honest outputs"
    if unreduced is not None:
        a, b, c = ys[unreduced - 1]
        ys[unreduced - 1] = (a, b + 2 * a, a + b + c)
    buf = bytearray(b'AVDF4') + TR.enc_header(seg_id, TR.RAND, bits, slot, k, counter, proofs)
    buf += TR.enc_forms([*ys, pi])
    buf += struct.pack('<I', len(TR.HINTS))
    for h in TR.HINTS:
        for v in h: buf += TR.enc_int(v)
    open(out, 'wb').write(buf)
    print(f"D={bits} bits (candidate {counter}), K={k}, slot={slot}, fake={fake}, {len(TR.HINTS)} compositions, "
          f"{len(buf)} bytes, batch {'holds' if lhs == rhs else 'fails'}")

if __name__ == '__main__':
    main()
