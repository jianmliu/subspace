# drand beacon verification in SP1

Measures what it costs to verify drand quicknet beacons inside the SP1 zkVM, for the proposal's comparison of a randomness beacon with proof of time (Section 5.4.4, "Alternatives without proof of time").

quicknet (`52db9ba7…e971`) signs every 3 seconds with scheme `bls-unchained-g1-rfc9380`: the signature is a BLS12-381 G1 point, the group public key a G2 point, and the message is SHA-256 of the round number as 8 big-endian bytes, hashed to G1 by RFC 9380 with DST `BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_`. A beacon is valid iff `e(σ, g2) = e(H(m), pk)`; its randomness is SHA-256 of the signature.

## Contents

| Path | Role |
|---|---|
| `quicknet_34530000_4032.jsonl.gz` | 4,032 consecutive real beacons (rounds 34,530,000–34,534,031), one era of 3.36 hours; consecutive and randomness-consistent |
| `quicknet_34537000_300.jsonl` | 300 consecutive real beacons (rounds 34,537,000–34,537,299) fetched from `api.drand.sh`; for all of them randomness equals SHA-256 of the signature |
| `trace.py` | Writes a `DRND1` input: mode (0 each beacon separately, 1 one batch), public key, count, then round and signature per beacon; `--wrong-round I` pairs signature `I` with the next round, `--tamper I` flips a signature bit |
| `program/src/verify.rs` | The verifier, shared by both guests: decompresses and subgroup-checks every point, hashes each round to G1, then either checks two pairings per beacon or, in batch mode, `e(Σ r_i σ_i, −g2) · e(Σ r_i H(m_i), pk) = 1` with 128-bit `r_i` derived by SHA-256 from the whole input, using Pippenger multi-scalar multiplication. Commits the verdict and a SHA-256 digest of the input |
| `program/` | Guest on zkcrypto's `bls12_381` 0.8 in software |
| `program_precompile/` | The same verifier on SP1's patched `bls12_381` (`patch-0.8.0-sp1-6.10.0`), which routes field arithmetic through SP1's BLS12-381 precompiles |

Build as in `../vdf_sp1` (same target spec and flags), and run with `../vdf_sp1/script` (it prints the committed verdict and digest):

```bash
python3 -I trace.py quicknet_34537000_300.jsonl 256 1 /tmp/b256.bin
```

```bash
../vdf_sp1/script/target/release/vdf-verify-script program_precompile/target/riscv64im-succinct-zkvm-elf/release/drand-verify-program-precompile /tmp/b256.bin
```

Before measuring, the same `verify.rs` compiled natively accepted all real beacons (single, 16 separately, batches of 16 and 300) and rejected the wrong-round and tampered inputs.

## Results (4 December 2026, sp1-sdk 6.10.0, SP1 prover gas)

| Input | Software (`program`) | Precompiles (`program_precompile`) |
|---|---|---|
| 1 beacon, two pairings | `2.84 × 10^7` (128-bit double-and-add) | `3.20 × 10^6` |
| 16 beacons, separately | `3.41 × 10^8` | `4.35 × 10^7` |
| 16 beacons, batch | `9.37 × 10^7` (`1.14 × 10^8` with double-and-add) | `1.00 × 10^7` |
| 64 beacons, batch | `2.56 × 10^8` (`3.75 × 10^8` with double-and-add) | `2.49 × 10^7` |
| 256 beacons, batch | `8.72 × 10^8` | `7.97 × 10^7` |
| 300 beacons, batch | `1.00 × 10^9` | `9.03 × 10^7` |
| **4,032 beacons (one era), batch** | — | **`9.78 × 10^8`** (898 million instructions; 3 minutes on 4 cores) |

Negative tests: with one beacon's round replaced by the next round, the batch commits `verified: false` (16 beacons, both guests; 4,032 beacons, precompiles), as does mode 0; a signature with a flipped bit fails to decompress and the guest exits with code 1.

Findings:

- **Precompiles cut the cost about elevenfold**, unlike the class-group guest, where SP1's `uint256` precompiles were slower: BLS12-381 has dedicated field and curve precompiles (`BLS12381_FP_MUL`, `BLS12381_FP_ADD`, and others).
- **Batching dominates:** two pairings per era instead of 8,064. A batched beacon costs about `2.4 × 10^5` gas, mostly decompression with subgroup check, hashing to G1, and its share of two multi-scalar multiplications.
- **SHA-256 stays in software.** SP1's `sha2` patch (`sha2-v0.10.8-patch-v1`) only activates on `riscv32`, and SP1 6 is RV64, so it does not apply. By our count of compression calls (about a dozen per beacon for the message hash, RFC 9380 expansion, coefficients, and the input digest) it is a minor share; not measured separately.
- **Era comparison** (prover gas, 16-GPU cluster at 25–42 million per second): AES proof of time `2.2 × 10^15` cycles; class-group VDF `4.0 × 10^10` at 1,024 bits, `9.2 × 10^10` at 2,048 (measured), `3.0 × 10^11` at 4,096 (extrapolated); drand `9.8 × 10^8`, 23–39 seconds per era on one cluster, about 300 times cheaper than the class-group VDF at 4,096 bits.

Limitations: executed, not proven; toolchain emulated as in `../vdf_sp1`; this checks only the beacon, not the proofs of space or the wall-clock slot timing of a chain that would use it.
