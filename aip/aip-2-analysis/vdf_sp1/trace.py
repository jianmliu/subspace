#!/usr/bin/env python3
"""Generate a Wesolowski verification trace with per-composition hints for the SP1 guest.

Usage: python3 -I trace.py BITS T OUT.bin [SEGMENT_ID]
       python3 -I trace.py --header-only BITS OUT.bin [SEGMENT_ID]   (AVDF0: derivation only)
       --rho N (either form): try Pollard rho for N steps on candidates that survive trial division,
       and prove them composite by the factor found instead of a Miller-Rabin witness

Trace format AVDF3 (see README.md). The statement is fixed by a header (segment id, 32 bytes of
public randomness, discriminant bits, iterations T, output count K). The guest derives the
discriminant D from the header itself: it is the first candidate of a hash sequence that is prime,
and the trace proves every earlier candidate composite (a small factor or a Miller-Rabin witness).
The starting form x is the fixed generator (2, 1, (1 - D)/8), so the prover chooses neither D nor x.

The guest recomputes the multi-exponentiation pi^ell * x^r itself and consumes one hint record per
composition, in the order of ../vdf_proto/vdf_proto.py's multi_power. A hint record lets the guest
check a composition with multiplications only (see program/src/main.rs).
"""
import hashlib, os, struct, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'vdf_proto'))
import vdf_proto as V
from math import gcd

def enc_int(v):
    mag = abs(v).to_bytes((abs(v).bit_length() + 7) // 8, 'little') if v else b''
    return bytes([1 if v < 0 else 0]) + struct.pack('<I', len(mag)) + mag

MR_BASES = (2, 3, 5, 7, 11, 13, 17, 19, 23, 29)
def mr(n):
    if n < 2: return False
    for p in MR_BASES:
        if n % p == 0: return n == p
    d, s = n - 1, 0
    while d % 2 == 0: d //= 2; s += 1
    for a in MR_BASES:
        x = pow(a, d, n)
        if x in (1, n - 1): continue
        for _ in range(s - 1):
            x = x * x % n
            if x == n - 1: break
        else: return False
    return True

def mr_round(n, a):
    """True if n is a strong probable prime to base a."""
    d, s = n - 1, 0
    while d % 2 == 0: d //= 2; s += 1
    x = pow(a, d, n)
    if x in (1, n - 1): return True
    for _ in range(s - 1):
        x = x * x % n
        if x == n - 1: return True
    return False

# ---------------- statement header and discriminant ----------------
def header(seg_id, rand, bits, T, K):
    assert len(rand) == 32
    return struct.pack('<Q', seg_id) + rand + struct.pack('<IQI', bits, T, K)

def disc_candidate(seg_id, rand, bits, i):
    seed = b'aigg-vdf-disc' + struct.pack('<Q', seg_id) + rand
    h = b''.join(hashlib.sha256(seed + i.to_bytes(4, 'big') + j.to_bytes(2, 'big')).digest()
                 for j in range((bits + 255) // 256))
    n = int.from_bytes(h, 'big') >> (len(h) * 8 - bits)
    return (n | (1 << (bits - 1))) | 7        # p = 7 mod 8, so D = -p = 1 mod 8

def rho(n, iters):
    """Pollard-Brent rho: a nontrivial factor of n found within about iters steps, or None."""
    for c in (1, 3, 5):
        y, r, q, g, m = 2, 1, 1, 1, 128
        x = ys = y
        while g == 1 and r <= iters:
            x = y
            for _ in range(r): y = (y * y + c) % n
            k = 0
            while k < r and g == 1:
                ys = y
                for _ in range(min(m, r - k)):
                    y = (y * y + c) % n
                    q = q * abs(x - y) % n
                g = gcd(q, n); k += m
            r *= 2
        if g == n:
            g = 1
            while g == 1:
                ys = (ys * ys + c) % n
                g = gcd(abs(x - ys), n)
        if 1 < g < n: return g
    return None

SMALL_PRIMES = [p for p in range(3, 1 << 16, 2) if all(p % q for q in range(3, int(p ** 0.5) + 1, 2))]

RHO_ITERS = 0   # > 0: try Pollard rho for that many steps before falling back to a Miller-Rabin witness

def derive_discriminant(seg_id, rand, bits, skip=0):
    """Return (D, counter, proofs): D = -p for the first prime candidate p, with a compositeness
    proof (0, factor) or (1, Miller-Rabin witness) for every earlier candidate. skip > 0 is a
    negative test: it passes over that many primes with a bogus witness, which the guest must reject."""
    proofs, i = [], 0
    while True:
        n = disc_candidate(seg_id, rand, bits, i)
        f = next((q for q in SMALL_PRIMES if n % q == 0), None)
        if f is not None:
            proofs.append((0, f))
        elif mr(n) and V.is_probable_prime(n):
            if skip == 0: return -n, i, proofs
            skip -= 1
            proofs.append((1, 2))
        else:
            f = rho(n, RHO_ITERS) if RHO_ITERS else None
            if f is not None:
                proofs.append((0, f))
            else:
                a = next(a for a in range(2, 1000) if not mr_round(n, a))
                proofs.append((1, a))
        i += 1

def enc_header(seg_id, rand, bits, T, K, counter, proofs):
    buf = bytearray(header(seg_id, rand, bits, T, K))
    buf += struct.pack('<I', counter)
    assert len(proofs) == counter
    for tag, v in proofs: buf += bytes([tag]) + enc_int(v)
    return buf

def enc_forms(forms):
    return b''.join(enc_int(v) for f in forms for v in f)

def hash_to_prime(hdr, D, forms):
    data = b'aigg-vdf-h2p' + hdr + enc_int(D) + enc_forms(forms)
    i = 0
    while True:
        n = int.from_bytes(hashlib.sha256(data + struct.pack('<I', i)).digest(), 'big')
        n |= (1 << 255) | 1
        if mr(n): return n
        i += 1

def mat_mul(M, N):
    (a, b, c, d), (e, f, g, h) = M, N
    return (a * e + b * g, a * f + b * h, c * e + d * g, c * f + d * h)

def reduce_with_matrix(f):
    a, b, c = f
    M = (1, 0, 0, 1)
    def norm(a, b, c, M):
        if -a < b <= a: return a, b, c, M
        r = (a - b) // (2 * a)
        return a, b + 2 * r * a, a * r * r + b * r + c, mat_mul(M, (1, r, 0, 1))
    a, b, c, M = norm(a, b, c, M)
    while a > c or (a == c and b < 0):
        s = (c + b) // (2 * c)
        a, b, c = c, -b + 2 * s * c, c * s * s - b * s + a
        M = mat_mul(M, (0, -1, 1, s))
        a, b, c, M = norm(a, b, c, M)
    return (a, b, c), M

HINTS = []
def compose_hinted(f1, f2):
    a1, b1, c1 = f1; a2, b2, c2 = f2
    g = (b2 + b1) // 2; h = (b2 - b1) // 2
    g1, p, q = V.xgcd(a1, a2)
    w, e, fco = V.xgcd(g1, g)
    if w < 0: w, e, fco = -w, -e, -fco
    bx, by, bz = e * p, e * q, fco
    s, t, u = a1 // w, a2 // w, g // w
    mu, v = V.solve_mod(t * u, h * u + s * c1, s * t)
    lmb, _ = V.solve_mod(t * v, h - t * mu, s)
    k = mu + v * lmb
    l = (k * t - h) // s
    m = (t * u * k - h * u - c1 * s) // (s * t)
    A, B, C = s * t, w * u - (k * t + l * s), k * l - w * m
    (a3, b3, c3), (al, be, ga, de) = reduce_with_matrix((A, B, C))
    assert (a3, b3, c3) == V.compose(f1, f2)
    HINTS.append((w, bx, by, bz, s, t, u, k, l, m, al, be, ga, de, a3, b3, c3))
    return (a3, b3, c3)

def multi_power(f1, e1, f2, e2, D):
    f12 = compose_hinted(f1, f2)
    r = V.identity(D)
    for i in reversed(range(max(e1.bit_length(), e2.bit_length()))):
        r = compose_hinted(r, r)
        x, y = (e1 >> i) & 1, (e2 >> i) & 1
        if x and y: r = compose_hinted(r, f12)
        elif x: r = compose_hinted(r, f1)
        elif y: r = compose_hinted(r, f2)
    return r

RAND = hashlib.sha256(b'aigg-vdf-prototype-randomness').digest()   # stands in for public randomness

def main():
    global RHO_ITERS
    if '--rho' in sys.argv:
        i = sys.argv.index('--rho'); RHO_ITERS = int(sys.argv[i + 1]); del sys.argv[i:i + 2]
    if sys.argv[1] == '--header-only':      # AVDF0: discriminant derivation only
        bits, out = int(sys.argv[2]), sys.argv[3]
        seg_id = int(sys.argv[4]) if len(sys.argv) > 4 else 1
        D, counter, proofs = derive_discriminant(seg_id, RAND, bits)
        open(out, 'wb').write(b'AVDF0' + enc_header(seg_id, RAND, bits, 0, 1, counter, proofs))
        nf = sum(1 for t, v in proofs if t == 0 and v >= 1 << 16)
        print(f"D={bits} bits, candidate {counter}, {sum(t for t, _ in proofs)} MR witnesses, {nf} factors found by rho")
        return
    bits, T, out = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    seg_id = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    D, counter, proofs = derive_discriminant(seg_id, RAND, bits)
    hdr = header(seg_id, RAND, bits, T, 1)
    x = V.generator(D)
    y = V.evaluate(x, T, D)
    ell = hash_to_prime(hdr, D, [x, y])
    pi = V.power(x, (1 << T) // ell, D)
    r = pow(2, T, ell)
    assert multi_power(pi, ell, x, r, D) == y
    buf = bytearray(b'AVDF3') + enc_header(seg_id, RAND, bits, T, 1, counter, proofs)
    buf += enc_forms([y, pi])
    buf += struct.pack('<I', len(HINTS))
    for hrec in HINTS:
        for v in hrec: buf += enc_int(v)
    open(out, 'wb').write(buf)
    print(f"D={bits} bits (candidate {counter}, {sum(1 for t, _ in proofs if t)} MR witnesses), T={T}, ell={ell.bit_length()} bits, {len(HINTS)} compositions, {len(buf)} bytes")

if __name__ == '__main__':
    main()
