# Costs of Data Domain challenges on Subspace records (PoC-5 step 1)

The cryptography of AIP-4's retrieval and publish challenges, implemented in [`crates/sp-data-domain`](../../../crates/sp-data-domain) and measured on full-size records (2^15 scalars, 1,015,808 payload bytes) with the reference string Subspace embeds.

```bash
cargo test --release -p sp-data-domain
taskset -c 0 cargo run --release -p sp-data-domain --example costs
```

Output: [`costs_output.txt`](./costs_output.txt). One core of a 2.3 GHz Xeon (cloud machine), `rust-kzg-blst` at the revision Subspace pins, `blst` 0.3.17.

## What is implemented and tested

- **Records** of the `subspace-record-v1` profile. The commitment equals the one `subspace-kzg` computes for the same scalars (the archiver's code path), and value `i` is `f(ω^i)` in natural order. This pins the scheme's open issue 2.
- **The retrieval challenge** `aigg:storage:kzg-we-challenge:v1`: tagged hashes; `challenge_id`; derivation of the record index and of points outside every power-of-two subgroup (roots of unity are rejected); encapsulation; strict decoding of the publication (scalars below `r`, `G2` points on the curve, in the subgroup, not the identity); decapsulation with openings at arbitrary points; the answer check; D1; both branches of D2 and its rejection of a bad opening. `GT` is encoded as `blst_bendian_from_fp12` (open issue 1).
- **The publish challenge** with a Fiat–Shamir point (PoC-5 design, Section 5.4): the respondent's answer, and the runtime's check by barycentric evaluation over the 2^15 domain and one KZG check. One wrong scalar fails, and so does a forger that recomputes the value for its wrong data.
- **The registry's Merkle root** over an object's record commitments, with paths.

Tests (`tests/challenge_flow.rs`): an honest replica recovers the key for `ℓ` = 1, 2 and 4, and a replica holding another record does not; D1 is upheld for a wrong `β` and only then; D2 is upheld for a ciphertext formed for another point and for an arbitrary key hash, gives `Passed` for a well-formed challenge, and is rejected with a bad opening; malformed scalars, ciphertexts, the identity, and a wrong width are rejected; derivations are deterministic and change with every input; the identifier digest matches the specification.

## Results (one core)

| Operation | Who | Time |
|---|---|---|
| Record polynomial and commitment (inverse FFT and MSM of 2^15) | writer, operator on ingestion | 290 ms |
| Derivations (record index, 4 points) | challenger, verifier | 5 µs |
| Encapsulation, per constraint (including `f(α)`) | challenger | **1.9 ms** |
| Opening at a point outside the domain (division and MSM of 2^15) | replica | **291 ms** |
| Decapsulation, per constraint (opening and one pairing) | replica | 291 ms |
| Answer check | verifier | 0.2 µs |
| D1, one KZG check at an arbitrary point | verifier | 0.85 ms |
| D2, per constraint | verifier | 1.3 ms |
| One pairing with `GT` serialization | — | 0.48 ms |
| Publish answer (point, `f(z)`, opening) | replica | 293 ms |
| Publish check (decode 2^15 scalars, hash, barycentric evaluation, KZG check) | verifier | **10.3 ms**, of which the barycentric evaluation 4.5 ms; 1 MiB of block space |
| Merkle root over 4,096 commitments (a 4 GiB object); path check | registry | 0.8 ms; 1.5 µs |

## Findings

- **Encapsulation matches FHS24** (about 2 ms per constraint on a laptop). **Decapsulation does not:** FHS24's 1 ms excludes computing the opening. On a Subspace record the opening at a fresh point is a full 2^15-point MSM, 291 ms, and it dominates the replica's work. Answering a challenge of width `ℓ` costs about `0.29 · ℓ` core-seconds.
- **`ℓ` = 1 is the right default.** Each extra constraint costs the replica another 0.29 s and adds nothing that a second challenge would not.
- **Audit capacity.** At one challenge per replica per era (`P_c`, about 3.4 hours), one core answers about 42,000 challenges an era. A replica's challenge cost therefore follows its **number of objects**, not its bytes: an operator holding 100 TiB in 1 GiB objects (about 102,000 objects) needs about 2.4 cores for audits; in 1 MiB objects it would need about 2,400. AIP-4 therefore schedules protocol challenges by volume, one per GiB held per replica per era (AIP-4 Section 5).
- **Verification is cheap.** The normal path is one hash. Disputes cost about a millisecond per constraint natively, and a publish check 10.3 ms natively, so even a Wasm slowdown of 10–30 times keeps them within a block's budget. Their runtime weights are measured in PoC-5 step 3.
- **The publish challenge's Fiat–Shamir point works in one transaction,** at 1 MiB of block space and 10.3 ms of native verification.
