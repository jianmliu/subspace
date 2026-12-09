# Hash-based data availability for data segments: survey and a ZODA measurement

**Status:** research, 2026-12-08; its conclusion is applied to AIP-6, AIP-7, AIP-3 §6 and AIP-10 §2. **Question:** AIP-3/6 data segments and AIP-7 sampling are not deployed yet. Should they use hash-based commitments from the start instead of KZG, which a quantum computer breaks? **Code:** `crates/pq-das-bench` (`das-zoda-bench`). **Measurements:** [`zoda_measurements.md`](./zoda_measurements.md).

## Summary

- **What KZG does for AIP-6/7 that a plain Merkle root cannot:**
  - it proves that a writer's segment is a consistent erasure code without anyone holding the data (AIP-6's 6 KiB manifest and `extend_commitments`);
  - it gives each 16-cell sample a 48-byte proof (AIP-7).

  A hash-based replacement must prove correct encoding some other way.
- **Three hash-based approaches exist** (section 2):
  - **ZODA:** tensor codes; sampled rows and columns prove their own encoding.
  - **FRIDA:** a FRI proximity proof turned into an erasure-code commitment.
  - **Encode-and-prove with a STARK:** LeanDA, used by Ethereum's EIP-8479 draft for PeerDAS.
- **ZODA measured on our segment** (2²² BLS12-381 scalars, 4 threads):
  - **Writer:** about 16 core-s per segment, against 2,052 core-s for FK20 today, about **130 times cheaper**.
  - **Reconstruction from half the data:** about 15 s, against about 1,100 core-s, because KZG reconstruction must recompute proof sets by FK20.
  - **Sampler CPU:** 17 ms, against about 0.21 s.
  - **But each sampler downloads about 1.1 MiB per segment** at AIP-7's per-node error (2⁻³¹), against 41.6 KiB, **about 28 times more**; at 2⁻⁸⁰ it is 2.1 MiB.
  - Honest encodings were accepted, a tampered row was caught, and reconstruction matched the data, in every shape tried.
- **What decides it is AIP-7's rule that every full node samples every segment.** With ZODA as measured, per-node sampling grows from about 343 MiB to about 9.3 GiB per TiB written. That is about 0.5 GiB a day at today's target write rate, but about 580 GiB a day (about 57 Mbit/s) at late 2024's.
- **Other projects** (section 5):
  - Ethereum, Avail, EigenDA and 0G use KZG.
  - Celestia's L1 is hash-only, with bad-encoding fraud proofs.
  - Celestia's Fibre uses ZODA-style checks only for dispersal to validators, who each check their own rows.
- **The leading option is a hybrid** (section 6), measured on our segment:
  - custodians check their records with one random linear combination (a Fibre or ZODA-style check) and gossip a fraud proof on failure;
  - every full node samples 16-chunk groups with Merkle paths, as today;
  - writer about 12 core-s, against 2,052 for KZG;
  - custodian check 47 ms per record (two combinations), against 0.36 s plus a 192 KiB proof set;
  - samples of 1,184 bytes: **86.7 KiB per node and segment, about twice KZG's 41.6 KiB, rather than ZODA's 28 times**;
  - both kinds of bad encoding tested were caught.

  It adds one assumption: fraud proofs reach nodes within the pending window. It uses two independent combinations, because one is proven sound only if every record is checked ([`hybrid_security.md`](./hybrid_security.md), not externally reviewed).
- **Other options:**
  - keep KZG only for `Pending` blobs, with AIP-8's tripwire;
  - prove the encoding with a STARK (section 8). Estimated at about 1–3 times KZG's writer cost, with a 0.2–0.4 MB proof per segment, but no fraud proofs and no honest-custodian assumption.

## 1. What is being replaced

From AIP-6 and AIP-7 (PoC-1, PoC-2 and PoC-4 measurements):

| Role | KZG today |
|---|---|
| Writer | record commitments (one 2¹⁵-point MSM per record); FK20 proof sets for every 16-cell group: 0.57 core-hours per segment |
| Consistency check (AIP-6 §5.1a) | 6 KiB manifest of 128 source record commitments, `extend_commitments`, compared with the segment commitment: about 0.1 s, no data needed |
| Sampler (AIP-7) | 75 groups per segment, 568 bytes each (41.6 KiB), 1.49 ms each to verify (about 0.21 s with the manifest check); false acceptance `(3/4)^75 = 4.3 × 10⁻¹⁰` per node and segment |
| Custodian | a row (1 MiB) and its proof set (192 KiB); batched check 0.36 s |
| Reconstructor | decode (7.7 s on 3 threads for 96 rows), then FK20 for the recovered rows (about 0.31 core-hours for half a segment); in PoC-4's many-segment runs, 9–23 minutes per segment |

## 2. Approaches surveyed

Read on 2026-12-08:
- **ZODA:** the paper itself (pages 1–3, 8–13 and 16–22).
- **FRIDA:** only the abstract and a blog summary. The ePrint PDF was refused to automated fetching.
- **LeanDA and EIP-8479:** the forum posts and the benchmark supplement.

| | ZODA | FRIDA | LeanDA / EIP-8479 |
|---|---|---|---|
| Source | Evans, Mohnblatt, Angeris, [ePrint 2025/034](https://eprint.iacr.org/2025/034) (Dec 2024) | Hall-Andersen, Simkin, Wagner, [ePrint 2024/248](https://eprint.iacr.org/2024/248), CRYPTO 2024 | [LeanDA](https://ethresear.ch/t/leanda-design-and-benchmark/25642) (Meng, Wagner, Kadianakis, Risitano, Aug 2026); [EIP-8479 draft](https://ethereum-magicians.org/t/eip-8479-post-quantum-peerdas-and-variable-size-blobs/30167) (Nov 2026) |
| Idea | tensor code `G X̃ D_r̄ G'ᵀ`; the random diagonal `D_r̄`, derived from the commitment to the rows of `X = G X̃`, makes sampled rows and columns proofs of their own encoding (a Ligero-style check) | a FRI proximity proof that the committed vector is close to a Reed–Solomon codeword; any further position opens in O(log² n) | Reed–Solomon encode, Merkle-commit cells, rows and columns, and prove with a STARK (LeanVM, KoalaBear field, Poseidon) that the commitment is to a valid codeword |
| Writer | encoding plus hashing (measured here) | encoding, FRI | encoding plus a STARK: about 0.9 MiB/s on a 16-core desktop, so a 124 MiB segment would take about 140 s × 16 cores, roughly FK20's 0.57 core-hours (extrapolated, not measured) |
| Sampler | whole rows of `X` and a column of `Y`; about 1.1 MiB per segment here | the FRI proof (size not obtained) plus O(log² n) per sample | the proof (about 330–420 KB in their profiles) plus samples (about 90–340 KB at 40-bit subset soundness), for blobs of 2–9 MiB |
| Status | paper; no deployment | paper | Ethereum research; EIP draft, no external review |

**Repairability.** LeanDA's authors say FRIDA and ZODA lack it: reconstructed symbols must verify against the original, possibly malicious, commitment when they are re-inserted. KZG and LeanDA have it. They give no argument. Our reading of ZODA:
- If the encoding was honest, a reconstructor recomputes `X`, `r̄`, `Y` and `Z`, and every opening, deterministically.
- If the encoder was malicious but passed sampling, the committed `X` is only close to `G X̃`. A few committed rows may then match no re-encoding, so those positions cannot be served.

This matters for AIP-7, where reconstructors re-seed custodians.

## 3. ZODA measured on a data segment

`cargo run --release -p pq-das-bench`, on a 4-core cloud VM with load average below 1.
- **Data:** 2²² random scalars of BLS12-381, the size of a data segment's 128 source records of 2¹⁵ chunks.
- **Codes:** Reed–Solomon at rate 1/2 in both dimensions, using `subspace-erasure-coding` FFTs.
- **Commitments:** BLAKE3 Merkle trees over the rows of `X`, the columns of `Y` and the entries of `Z`.
- **Samplers** open `|S|` rows of `X` and one parity column of `Y`, with Merkle paths, and check `encode_{G'}(X_i ∘ r̄)[j] = (G y_j)_i`. At rate 1/2 the unique-decoding error is `(3/4)^|S|` (paper §4): `|S|` = 75 gives AIP-7's 4.3 × 10⁻¹⁰ and `|S|` = 193 gives 2⁻⁸⁰.

| Shape `n × n'` | Encoder total (X, commit, Y, commit, Z, commit) | Reconstruct from half the rows of `X` | Download per node, `|S|` = 75 | Sampler CPU | Download, `|S|` = 193 |
|---|---|---|---|---|---|
| 16384 × 256 | 4.1 s | 15.2 s | 1,148 KiB | 17 ms | 2,147 KiB |
| 8192 × 512 | 3.8 s | 13.6 s | 1,489 KiB | 19 ms | 3,429 KiB |
| 4096 × 1024 | 3.9 s | 12.7 s | 2,559 KiB | 31 ms | 6,383 KiB |
| 2048 × 2048 | 3.9 s | 11.9 s | 4,893 KiB | 52 ms | 12,489 KiB |

- **Checks in every shape:**
  - honest encodings were accepted;
  - replacing one parity row of `X` was caught by a sampler that drew it;
  - reconstruction from a random half of the rows of `X` reproduced the data.
- **Writer:** about 4 s on 4 threads. About a third of it is hashing `Z`'s 2²⁴ entries (1.4 s), which a design that does not open single entries could drop.
- **Download:**
  - it is dominated by the sampled rows: `|S| · n'` field elements, plus one column of `n`;
  - the optimum shape is near `n' ≈ sqrt(N/|S|)` ≈ 236 for `N` = 2²², which is why 16384 × 256 is best;
  - the floor is about `2·sqrt(|S|·N)·32` bytes, about 1.1 MiB, for 32-byte symbols;
  - a smaller base field reduces it with the square root of the symbol size. Not measured: the challenge `r̄` must then come from an extension field, which enlarges the columns of `Y`.
- **Not measured:**
  - the network level (how many samplers, custody, gossip);
  - the extension-field variant;
  - a malicious encoder that passes sampling (only a gross tamper was tested).

## 4. What it would mean for AIP-3, AIP-6 and AIP-7

- **AIP-6 consistency.** ZODA proves correct encoding by itself. It would replace the manifest and `extend_commitments` check, and the segment commitment would be the three roots. This is the hard problem a plain Merkle root left open (AIP-10, section 2), so ZODA solves it.
- **Records and plotting (AIP-3).** The data layer would view a segment as, say, a 16384 × 256 matrix. A record (2¹⁵ scalars) would then be 128 rows of `X̃`. A record's hash root for plotting (AIP-8 style) would be bound to the segment commitment through those rows. The piece format is unchanged.
- **AIP-7 sampling bandwidth, the deciding cost:**

  | Per node | KZG | ZODA, `|S|` = 75 |
  |---|---|---|
  | Per segment | 41.6 KiB | 1,148 KiB |
  | Per TiB written | about 343 MiB | about 9.3 GiB |
  | At today's target write rate | about 17 MiB a day | about 0.5 GiB a day |
  | At late 2024's target rate | about 21 GiB a day (2.1 Mbit/s) | about 580 GiB a day (about 57 Mbit/s) |

  Ways to bring it down:
  - **A smaller field:** 2–3 times less, estimated.
  - **Fewer rows per node:** sample fewer rows per node and rely on the samplers collectively, ZODA's own model. AIP-7 keeps full sampling at every node because fork choice needs each author's own check (AIP-7 §3a).
  - **Sample a share of segments,** as light clients already may.
- **Reconstruction.** Seconds instead of the FK20 recomputation that dominated PoC-4's healing (9–23 minutes per segment under load). This would remove the main bottleneck AIP-7 found, subject to the repairability question.
- **Custody.** Rows of `X` (8 KiB at `n'` = 256) or columns of `Y` would replace 1 MiB rows plus 192 KiB proof sets as the unit of custody. AIP-7's custody arithmetic would change.

## 5. How other data-availability projects handle it

Read on 2026-12-08: primary sources where noted, otherwise documentation and secondary summaries. The Espresso forum could not be reached from this environment.

| Project | Commitment | How correct encoding is ensured | Who confirms availability | Post-quantum status |
|---|---|---|---|---|
| **Ethereum PeerDAS** | KZG per blob, cell proofs | KZG | nodes custody columns and sample | draft [EIP-8479](https://ethereum-magicians.org/t/eip-8479-post-quantum-peerdas-and-variable-size-blobs/30167): Keccak-256 Merkle commitments plus a STARK (LeanDA) proving the encoding; Ethereum's roadmap targets about 2028–29 |
| **Celestia L1** ([docs](https://docs.celestia.org/learn/how-celestia-works/data-availability-layer)) | 2D Reed–Solomon; Merkle roots (namespaced Merkle trees) of every row and column; no KZG | **bad-encoding fraud proofs**: one row or column, O(n) bytes, shows a wrong encoding | light nodes sample random shares from bridge (full) nodes | commitments are hash-based; relies on some honest full node producing fraud proofs |
| **Celestia Fibre** ([blog](https://blog.celestia.org/introducing-fibre-1tb-s-of-blockspace/), Jan 2026; [spec](https://github.com/celestiaorg/celestia-app/blob/main/specs/src/fibre.md)) | Merkle commitment over 16,384 Reed–Solomon rows (4,096 original); the blog says "based on ZODA", while the spec names the codec RSEMA1D | each validator receives its assigned rows with Merkle proofs and a shared random-linear-combination (RLC) vector, and checks consistency with the encoding. The spec's words: "membership in a Merkle tree alone does not establish that a malicious publisher encoded correctly" | **no light-node sampling**. The publisher disperses rows to validators and posts their signatures (2/3 of voting power) to L1; any 4,096 rows recover the blob, from about 1/3 of honest validators. Shards are kept 4 hours by default | presented as an alternative to KZG, 881 times faster (Celestia's claim); post-quantum security not discussed; rolling out from testnet |
| **Avail** | KZG (2D) | KZG | light clients sample | research only: FRIVail ([ePrint 2025/2292](https://eprint.iacr.org/2025/2292), FRI-Binius) |
| **EigenDA** ([docs](https://layr-labs.github.io/eigenda/protocol/architecture/encoding.html)) | KZG with Reed–Solomon | KZG | restaked operators attest | no plan found |
| **0G DA** ([docs](https://docs.0g.ai/developer-hub/building-on-0g/da-deep-dive.md)) | KZG and a Merkle data root | KZG | more than 2/3 of DA nodes attest (BLS aggregate) | no plan found |
| **Polkadot** ([book](https://paritytech.github.io/polkadot/book/node/availability/index.html)) | erasure chunks under a Merkle `erasure_root` | not proven up front; found by reconstruction and approval checking, settled by disputes | each validator holds one chunk and reports it in signed bitfields | hash-based commitments |
| **Walrus** ([paper](https://arxiv.org/abs/2505.05370)) | 2D erasure coding (RedStuff) with Merkle vector commitments | storage nodes prove inconsistency when they find it | storage nodes attest on Sui | hash-based commitments |
| **Espresso** | moved from AVID with KZG to AVID-M (Merkle-based dispersal) | – | storage nodes attest | – |

What the projects have in common:
1. **Hash-only systems do not prove correct encoding up front.** They catch wrong encodings afterwards:
   - by fraud or inconsistency proofs (Celestia L1, Walrus);
   - by reconstruction and disputes (Polkadot);
   - by each receiver checking its own share against a random linear combination (Fibre, the ZODA family).

   Succinct up-front validity proofs come from KZG, or from a STARK (Ethereum's post-quantum plan).
2. **The one deployment of ZODA-style checks (Fibre) is dispersal to validators, not sampling by every node.** Each validator downloads and checks only its own rows. That avoids the per-node cost measured in section 3.
3. **Only Ethereum (STARK) and Celestia (hash-only L1, ZODA-style Fibre) have moved toward post-quantum data availability.**

## 6. A hybrid for AIP-6/7: custodians check by random linear combination, every node samples cells

AIP-7 already disperses rows to custodians. That step can carry a Fibre- or ZODA-style check, while every full node keeps sampling small cells for fork choice:

- **Commitment.** AIP-8's record roots and segment root over the 256 extended records. Each record root covers the record's 2¹⁶ s-bucket chunks, so it commits the row extension as well.
- **Random linear combination.**
  - After the segment root is fixed, `ρ_1, ρ_2 ∈ F^(2¹⁵)` are derived from it by Fiat–Shamir.
  - The writer publishes `y_l = X̃ ρ_l` for two independent combinations `l = 1, 2`, one field element per source record each: 256 elements, 8 KiB. One combination is not enough when the writer may withhold records after seeing `ρ` ([`hybrid_security.md`](./hybrid_security.md)).
  - A custodian holding extended record `i` checks three things:
    - (a) its chunks hash to its record root, and the root is under the segment root;
    - (b) the record is a codeword of the row code (re-extend its source half);
    - (c) `⟨source_i, ρ_l⟩ = (G y_l)_i` for both `l`, the RLC check of ZODA and Ligero.
- **Fraud proof.** If (b) or (c) fails, the record, its path and `y` prove a wrong encoding to anyone, at the cost of re-running the check. Custodians gossip it, and AIP-7's fork choice treats the segment as unavailable.
- **Sampling.** Every full node samples 16-cell groups as today. A sample is the 16 chunks, their path inside the record tree, and the record's path to the segment root. It checks membership only, and relies on custodians for correct encoding.
- **Assumption added:** fraud proofs reach nodes within the pending window. This is the same kind of assumption as Celestia L1's reliance on fraud proofs. An earlier version of this section also required an honest custodian for every record; [`hybrid_security.md`](./hybrid_security.md) shows that this is not needed.

### Measured

`cargo run --release -p pq-das-bench --bin das-hybrid-bench` ([`hybrid_measurements.md`](./hybrid_measurements.md)). Same machine as section 3 (4 threads, load average below 0.5), one segment of random data, BLS12-381 scalars.

| Item | Hybrid (hash) | KZG today | ZODA (section 3) |
|---|---|---|---|
| Writer | **3.1 s on 4 threads, about 12 core-s**: column extension 0.5 s, row extension 1.3 s, AIP-8 trees 1.3 s, `y` 0.03 s | FK20 2,052 core-s, plus record commitments | about 16 core-s |
| Published with the commitment | `y_1, y_2`: 256 scalars, 8 KiB (a first run with one combination: 4 KiB) | 6 KiB manifest | 3 roots |
| Custodian check per record | **47 ms** with two combinations (42 ms with one); no proof set to fetch | 0.36 s, plus a 192 KiB proof set per record | – |
| Sample | **1,184 bytes**: 16 chunks, 12-level inner path, record root, 8-level outer path; verified in 0.012 ms | 568 bytes, 1.49 ms | whole rows |
| Per node per segment (75 samples) | **86.7 KiB** | 41.6 KiB | about 1,148 KiB |
| Fraud proof | 1,032 KiB (the record's source half, path, `y_1, y_2`); verified in 45 ms | – | – |

Tamper tests:
- **A parity record replaced by a valid row codeword of unrelated data.** This passes the Merkle and row checks, and is caught by the RLC check. The other records of the same segment still pass.
- **One chunk of a record changed.** Caught by the row check.

Two consequences:
- Sampling bandwidth doubles relative to KZG, rather than growing 28 times as with ZODA. At today's target write rate that is about 35 MiB a day per node; at late 2024's, about 44 GiB a day (about 4.3 Mbit/s).
- Writer and reconstructor costs fall by two orders of magnitude.

**Security.** The full argument is in [`hybrid_security.md`](./hybrid_security.md), not externally reviewed.
- **One combination is proven sound only if every record is checked.** The writer can choose which records to withhold after seeing `ρ`, and a union bound then gives an error of about 0.11.
- **The scheme therefore uses two independent combinations,** `ρ_1, ρ_2`, with `y_1, y_2`. Every record any honest party accepts is then a record of one consistent encoding, except with probability about `(Q+1)·2⁻²⁵⁸`. The measurements above use two: `y` is 8 KiB in all, and the custodian check takes 47 ms instead of 42 ([`hybrid_measurements.md`](./hybrid_measurements.md)).
- **What the scheme needs beyond AIP-7's existing assumptions:** fraud proofs that reach nodes within the pending window. An honest custodian for every record is **not** needed. An inconsistent record either reaches an honest party and is proven wrong, or stays with the adversary, which is the withholding case AIP-7 already handles.
- **The one property weaker than KZG is repairability.** An inconsistent record held only by the adversary cannot be re-served by honest nodes, though the data remains unique and recoverable.

## 8. STARK proofs of correct encoding

Desk research of 2026-12-08, done by a research agent and not reproduced here. The FRIDA and FRIVail papers and the EIP-8479 text could not be read.

**What is measured.** The only data-availability-specific benchmark is LeanDA ([post](https://ethresear.ch/t/leanda-design-and-benchmark/25642), [supplement](https://github.com/LongMeng-Crypto/PQ-DAS/blob/V2%2FV3-Demo/PQ-DAS%20Docs/Supplementary.md); i9-14900, 16 cores):
- **What it proves:** rate-1/2 Reed–Solomon rows, cells hashed with Poseidon into row digests and column roots, and the codewords checked with one random inner product per row. That is the same Ligero-style check as our hybrid, but inside the proof.
- **Throughput:** 907 KiB/s of proving, 621 KiB/s with encoding and Merkle building.

| Payload | Proof | Proving | Verifying |
|---|---|---|---|
| 2.1 MiB | 327 KB | 3.8 s | 41 ms |
| 8.5 MiB | 389–421 KB | 9.1–12.4 s | 40–50 ms |

- **Where the cost goes:** hashing the whole codeword with Poseidon inside the proof, about 30 bytes per Poseidon call. The encoding check itself is cheap.

**Other systems** (independent hash-proving benchmarks; most use conjectured-security parameters):
- **Plonky3:** about 1.6–1.8 million Poseidon2 permutations per second on a 24-thread desktop, but only about 15,000 BLAKE3/s and about 2,000 Keccak/s.
- **Stwo** (Circle STARK, M31): about 250,000–650,000 Poseidon2/s.
- **Binius:** about 11,000 Keccak/s.
- **WHIR:** a FRI replacement with small proofs (63 KiB at degree 2²² in its abstract).
- **General-purpose zkVMs** (SP1, RISC Zero) hash far too slowly for 512 MiB. Their small final proofs are Groth16 or PLONK over pairings, so they are not post-quantum.

**Estimated for one 128 MiB segment.** This is the agent's arithmetic from the sources, not measured:

| Approach | Prover | Notes |
|---|---|---|
| KZG with FK20 (today) | 2,052 core-s | measured |
| Hybrid, section 6 | about 12 core-s | measured; adds fraud proofs and an honest-custodian assumption |
| ZODA | about 16 core-s | measured; about 1.1 MiB per sampler and segment |
| LeanDA-style, 1D rate-1/2 extension | about 1,800–3,400 core-s | linear scaling of 0.6–1.2 MiB/s on 16 cores |
| LeanDA-style over our 2D layout (512 MiB extended) | about 3,600–6,800 core-s | if all extended data is hashed in the proof |
| Poseidon2 alone in Plonky3 (lower bound) | about 130–260 core-s | conjectured parameters; no encoding, no aggregation |

- **Proof per segment:** about 15 proofs of 8.5 MiB each, about 6 MB. Recursive aggregation (leanVM, about 0.25 s per merge) brings this to one proof of about 0.2–0.4 MB, verified in about 30–50 ms.
- **Download per node:** every node that checks the encoding downloads that proof plus its samples, so 0.2–0.5 MB per segment.

**Security caveats:**
- STARKs built with Fiat–Shamir from IOPs are proven secure in the quantum random-oracle model ([ePrint 2019/834](https://eprint.iacr.org/2019/834)). Grover roughly halves hash security. LeanVM's own README puts its 124-bit digests at about 62 bits against a quantum attacker.
- The up-to-capacity proximity-gap conjectures behind many small proofs were refuted in 2025–26 ([ePrint 2025/2046](https://eprint.iacr.org/2025/2046); further papers seen only in abstracts).
- The Ethereum Foundation [requires](https://blog.ethereum.org/2025/12/18/zkevm-security-foundations) 100-bit *provable* security by May 2026 and 128-bit by the end of 2026. In the provable regime, proofs roughly double in size.

**What it means for us:**
- A STARK-proved encoding costs about what KZG costs (about 1 to 3 times its 2,052 core-s), and the proof stays at a few hundred KB.
- It gives a succinct, up-front validity proof, with no honest-custodian assumption and no fraud-proof window, and it is post-quantum.
- But it is about 150–500 times the writer cost of the hybrid. It also brings a heavy proof stack (LeanVM or Plonky3, Poseidon) into the node, and its security parameters are still moving.
- A FRIDA-style commitment, where the FRI/WHIR Merkle tree of the codeword is the commitment and nothing is hashed inside a proof, could be much cheaper. No benchmark at this size was found.

## 7. Next steps (step 1 continues)

1. ~~Measure ZODA over a small field.~~ Superseded by the hybrid (section 6), whose sampling cost is close to KZG's without it.
2. Work out ZODA's repairability against a malicious encoder, and what re-seeding needs.
3. Obtain FRIDA's concrete sizes. The paper must be read from a copy other than the blocked ePrint PDF.
4. For the hybrid:
   - have the security argument ([`hybrid_security.md`](./hybrid_security.md)) reviewed externally;
   - work out how fraud proofs propagate within AIP-7's pending window;
   - reduce fraud-proof size;
   - bind `y` to the segment header.
5. ~~Decide whether AIP-6/7 move to hashes.~~ Proposed in [`aip-6-7-revision-proposal.md`](./aip-6-7-revision-proposal.md) and **applied** on 2026-12-08 with the recommended D1–D5.
6. AIP-4 (Data Domain), the last KZG user in AIP-6's stage 1: hash-based record roots and chunk challenges proposed in [`aip-4-revision-proposal.md`](./aip-4-revision-proposal.md), awaiting decisions E1–E4.

## 中文摘要（补充：STARK）

- **实测数据**：唯一针对 DA 的 STARK 实测是以太坊的 LeanDA。它用 Poseidon 把整个码字哈希进证明，加上每行一次随机内积检查，与我们组合方案里的检查相同，只是放在证明里。16 核下证明速度约 0.9 MiB/s，8.5 MiB 数据的证明约 400 KB，验证约 45 ms；主要成本是在证明里做哈希，编码检查本身很便宜。
- **按资料推算一个 128 MiB 段**（推算，不是实测）：
  - 证明成本约 1,800–3,400 核秒（按我们的二维布局约 3,600–6,800），与 KZG 的 2,052 同一量级，是组合方案（约 12 核秒）的 150–500 倍；
  - 递归聚合后每段一个 0.2–0.4 MB 的证明，验证 30–50 ms。
- **优点**：提交时就给出简洁的正确性证明，不需要"诚实保管者"假设，也没有欺诈证明的时间窗口，且抗量子。
- **缺点**：要把一整套证明系统（LeanVM 或 Plonky3 加 Poseidon）引入节点；安全参数还在变动：2025–26 年邻近间隙猜想被推翻，以太坊基金会要求 2026 年底前达到 128 位可证明安全，证明随之约大一倍。
- **可能更便宜的方向**：FRIDA 式承诺，直接用码字的 FRI/WHIR Merkle 树做承诺、不在证明里做哈希，但目前找不到这个规模的实测。

## 中文摘要（补充：其他项目和组合方案）

- **组合方案实测**（同一台机器，4 线程）：
  - 写入者约 12 核秒（KZG 为 2,052 核秒）；
  - 保管者每条记录检查 47 ms（两个组合；KZG 为 0.36 秒，外加 192 KiB 证明集）；
  - 每个样本 1,184 字节，每节点每段 86.7 KiB（KZG 41.6 KiB，ZODA 约 1.1 MiB）；
  - 欺诈证明约 1 MiB，验证 45 ms；
  - 两种错误编码都被保管者检查发现：一种是把校验记录换成"本身是合法行码字、但与列编码不一致"的数据，另一种是改动记录里的一个 chunk。
  - 安全论证见 `hybrid_security.md`：写入者可以在看到 `ρ` 之后再决定扣留哪些记录，所以一个随机组合只在每条记录都被检查时才有证明；改用两个独立组合后，误差约 `(Q+1)·2⁻²⁵⁸`，代价是 `y` 变成 8 KiB、检查变成 47 ms。不需要“每条记录都有诚实保管者”，需要的是欺诈证明在待定期内送达。尚未经过外部审阅。


- **其他 DA 项目**：
  - 以太坊 PeerDAS、Avail、EigenDA、0G 都用 KZG；
  - 以太坊有抗量子草案 EIP-8479（Merkle 加 STARK）；Avail 只有 FRI-Binius 的研究论文；EigenDA、0G 没找到相关计划；
  - Celestia 主链只用哈希，靠编码错误的欺诈证明；Celestia Fibre（2026 年 1 月）基于 ZODA 式检查，但只是分发给验证者、由验证者签名，不让轻节点抽样；
  - Polkadot、Walrus、Espresso 也只用哈希承诺，靠事后发现和签名证明。
  - **规律**：只用哈希的系统都不在提交时证明编码正确，而是事后用欺诈证明发现；ZODA 式检查目前只用在"分发给验证者"上。
- **组合方案**：
  - 保管者对自己的记录做三项检查：Merkle 路径、行编码、随机线性组合（写入者只需公布两个 `y`，共 256 个元素、8 KiB）。检查失败就广播编码错误的欺诈证明。
  - 每个全节点照常抽样 16 格的组（单元格加 Merkle 路径），只检查成员关系。
  - 新增的假设：欺诈证明在待定期内送达（早先写的“每条记录都要有诚实保管者”经分析并不需要，见 `hybrid_security.md`）。

## 中文摘要

- **问题**：AIP-3/6 数据段和 AIP-7 抽样还没上线，要不要一开始就用哈希承诺代替 KZG？KZG 在这里起两个作用，普通 Merkle 根都做不到：一是不需要任何人持有数据，就能证明写入者的段是一致的纠删码（AIP-6 的 6 KiB 清单和 `extend_commitments`）；二是给每个 16 格样本提供 48 字节的证明（AIP-7）。
- **调研**：基于哈希的方案有三类。
  - ZODA：张量码，抽到的行和列本身就证明编码正确；已读论文。
  - FRIDA：基于 FRI 的接近性证明；论文 PDF 被拒绝自动下载，只读到摘要和博客。
  - LeanDA / 以太坊 EIP-8479 草案：Merkle 承诺加 STARK 证明编码正确。
- **对 ZODA 的实测**（我们的数据段：2²² 个 BLS12-381 标量，4 线程）：
  - 写入者每段约 16 核秒，FK20 要 2,052 核秒，便宜约 130 倍；
  - 从一半数据重建约 15 秒（KZG 要重算 FK20，约 1,100 核秒）；
  - 抽样 CPU 17 ms（KZG 约 0.21 秒）；
  - **但每个节点每段要下载约 1.1 MiB**（每节点错误率 2⁻³¹），KZG 只要 41.6 KiB，多约 28 倍；2⁻⁸⁰ 时为 2.1 MiB；
  - 诚实编码通过、篡改被发现、重建结果正确。
- **决定性因素**：AIP-7 要求每个全节点抽样每一段。按今天的目标写入速率，每节点每天约 0.5 GiB；按 2024 年底的速率约 580 GiB（约 57 Mbit/s）。
- **好处**：ZODA 自己就证明编码正确，正好补上 Merkle 根做不到的 AIP-6 一致性检查；重建从要重算 FK20（PoC-4 中每段 9–23 分钟）变成几秒。
- **可选方向**：
  - 用小域 ZODA 降低带宽，估计 2–3 倍，未测；
  - 放宽每节点的抽样要求；
  - KZG 只留给 Pending 期间、由绊线兜底，其余都用哈希；
  - 基于 STARK 的方案：写入者成本与 FK20 相当，但每个抽样者要下载几百 KB 的证明。
- **下一步**：测小域 ZODA；分析恶意写入者下的可修复性；拿到 FRIDA 的具体数字；建模 AIP-7 的网络带宽；然后再决定 AIP-6/7 的修订。
