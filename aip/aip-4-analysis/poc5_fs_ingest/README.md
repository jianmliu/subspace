# PoC-5: checking records by Fiat–Shamir openings instead of recomputing commitments (draft results)

Follow-up to [PoC-5 step 4](../poc5_step4/README.md), finding 1: ingestion and verified reads were CPU-bound, because every party that checked a record recomputed its KZG commitment (a 2^15-point MSM, about 0.31 core-seconds per 1 MiB record, about 330 core-seconds per GiB), against 8.6 s to move 1 GiB at 1 Gbit/s.

Here the sender attaches to each record the opening of its polynomial at the Fiat–Shamir point of the publish check ([AIP-4](../../aip-4-data-domain-draft.md) Section 5a, [design](../poc-5-design.md) Section 5.4). The receiver evaluates the record at that point itself and checks the opening against the record's commitment from the chain: **11 ms instead of 306 ms per record (28×)**. The writer pays one more MSM per record. Recomputation stays available as a mode.

```bash
cargo test --release -p sp-data-domain -p pallet-data-domain \
  -p data-domain-client --features data-domain-client/mock-chain -p data-domain-operator
cargo run --release -p data-domain-operator --example fs_ingest      # RECORDS=16 REPS=8 MODES=recompute,opening
```

Measurement output: [`measure_output.txt`](./measure_output.txt).

## 1. Scheme

Notation: a record is 2^15 chunks `c_i` of 31 bytes (1,015,808 bytes). Its scalars are `v_i = 0x00 ‖ c_i` (32 bytes, big-endian, always below `r`). `g_v` is the polynomial of degree below 2^15 with `g_v(ω^i) = v_i` on the 2^15 domain. `com` is the record's commitment in the registry, `[g_v(τ)]₁`.

**Point.** This is exactly `sp_data_domain::publish::point`:

```text
z = HashToFr( "autonomys-data-domain-publish-point-v1" ‖ com ‖ BLAKE3(v_0 ‖ … ‖ v_{2^15−1}) )
HashToFr(x) = OS2IP(BLAKE3-XOF(x, 64 bytes)) mod r
```

`com` is the 48-byte compressed encoding.

**Opening.** `y = g_v(z)` (32 bytes) and `π = [q(τ)]₁` with `q = (g_v − y)/(X − z)` (48 bytes): 80 bytes per record. This is exactly a publish answer's `(y, π)` (`publish::answer`).

**Sender.**
- The writer computes `com` (inverse FFT and an MSM) and the opening (a division and a second MSM) from the same coefficient form. Each record goes to each replica as `(record, y, π)`.
- An operator serving a record returns the stored opening.
- An operator holding a record without one (ingested by recomputation) computes it once (one MSM) and caches it. This is possible because `z` depends only on the record and the commitment.

**Receiver.** `records::check`, built on `publish::verify_encoded`:
1. The record is exactly 1,015,808 bytes. Its scalars `0x00 ‖ c_i` are canonical by construction. On the publish path, where the scalars come as 32-byte values, each must decode canonically and start with `0x00`.
2. `com` comes from the chain, never from the sender. It is the entry at the record's index in the commitment list of the `create`/`update` body, and that list is checked against the registry's Merkle root (`verified_commitments`); a publish answer carries a Merkle path instead. `com` must be a valid `G1` point in the subgroup.
3. `y` must be a canonical scalar, and `π` a valid compressed `G1` point in the subgroup.
4. The receiver recomputes `z` itself, and rejects if `z` is in the domain (probability 2^15/r).
5. `y` must equal `g_v(z)`, computed from the record by the barycentric formula, and `e(com − [y]₁, [1]₂) = e(π, [τ]₂ − [z]₂)` must hold.

Steps 2 to 5 are the runtime's publish check, unchanged.

**What uses it** (`VerifyMode::Opening`):
- **Operator, ingestion.** It checks the writer's opening instead of recomputing the commitment, then stores the opening with the record (`{index}.open` on disk).
- **Operator, repair and migration.** It checks records fetched from survivors by their openings. A record obtained through a publish challenge is checked with the answer's own `(y, π)`, which is its opening.
- **Operator, publish challenges.** It answers with the stored opening: no inverse FFT and no MSM.
- **Reader.** It checks served records by opening, and published records by the answer's `(y, π)`.

## 2. Soundness

**Statement.** The relation is `R = {(com, v) : v_i = f(ω^i) for all i, where com = [f(τ)]₁ and deg f < 2^15}`. The ingestion check, the read check and the publish check all decide this one relation for the same `(com, v)`.

**Error bound.**
1. **The commitment fixes a polynomial `f`.** The reference string has exactly 2^15 `G1` powers, so in the algebraic group model a commitment produced by any party, the writer included, is `[f(τ)]₁` for a known `f` of degree at most 2^15 − 1.
2. **A passing opening gives `y = f(z)`.** By KZG evaluation binding (q-SDH), a proof `π` that passes the pairing check for `(com, z, y)` with `y ≠ f(z)` can be produced only with negligible advantage.
3. **Acceptance gives `g_v(z) = f(z)`.** The receiver computes `g_v(z)` from the record itself, so acceptance means `g_v(z) = y = f(z)`.
4. **Wrong data needs a root.** If `v` does not match `com`, then `h = g_v − f` is nonzero, of degree below 2^15, with at most 2^15 − 1 roots. The point `z` is a random-oracle output on `(com, v)`, queried after both are fixed, and `f` is fixed by `com`. So `Pr[h(z) = 0] ≤ (2^15 − 1)/r < 2^15 / 2^254.8 ≈ 2^-239.8`.
5. **Grinding is bounded.** Each attempt with new data or a new commitment is a fresh oracle query, so after `q` attempts the error is at most `q · 2^-239.8`. With 2^64 attempts (each hashes 1 MiB) it is at most 2^-175.
6. **The rest is negligible.** The 64-byte XOF output reduced mod `r` has bias about 2^-257. A point in the domain is rejected.

The total error is `q · 2^-239.8` plus the q-SDH advantage. Recomputation has no error at all; the difference is far below any other risk in the system.

**Why `z` must bind the commitment.** Suppose `z` were `H(record)` only. A dishonest writer could then:
1. pick the data `v` and compute `z`;
2. post the commitment of `f = g_v + (X − z)·k(X)` for some `k ≠ 0` with `deg f < 2^15`;
3. send `v` with a valid opening.

The operator would receipt data that does not match the commitment, and would then fail retrieval challenges and be slashed. Hashing `com` fixes `f` before `z` is known.

**Why `z` must bind the whole record.** If `z` hashed only part of the record, a sender could change two unhashed values `v_j` and `v_k` by `δ_j` and `δ_k` with `δ_j·L_j(z) + δ_k·L_k(z) = 0` after learning `z`. Here `L_j` and `L_k` are Lagrange basis polynomials. `g_v(z)`, and with it the opening, would be unchanged.

The full 1 MiB is hashed, through BLAKE3, which also needs to be collision and second-preimage resistant. The record's index and object id are not hashed, and need not be: `com` is bound to its position by the registry's Merkle root. Two equal records with equal commitments legitimately share one opening.

**Reusing the publish tag is safe, and it is what makes the reuse useful.**
- It is the same relation, the same point and the same verifier.
- The proof is a deterministic function of `(com, v)`: `z` and `y` are determined, and `π` is the unique `G1` element satisfying the pairing equation, since `[τ − z]₂ ≠ 0`.
- An opening is therefore valid in one context exactly when it is valid in another. It reveals nothing the receiver does not already have, the data in plain text, and it cannot be moved to other data.
- A separate tag would only be needed if a context hashed different inputs or proved a different statement. Retrieval challenges do both: their points come from the beacon with their own tags, and they prove a witness-encryption statement.
- With one tag, the opening an operator stores at ingestion is a valid publish answer. Answering a publish challenge then costs 0.2 ms instead of 0.32 s, and a replacement that obtains a record through a publish challenge also gets its opening.

**Identity points: a bug fixed along the way.**
- An all-zero record, for example a run of zeros in a payload, commits to the identity point and opens to it at every point.
- `publish::verify` decoded `com` (and the pallet decoded `π`) with `g1_decode`, which rejects the identity. So such a record failed the opening check. In the runtime, a replica holding it could not answer a publish challenge, and would have been slashed.
- Both now use `curve::g1_decode_or_identity`. It keeps the canonical-encoding, on-curve and subgroup checks and accepts the identity. The KZG check is sound with the identity.
- New tests: `records::tests::zero_record_opens` (client), which failed before the change, and `publish_answer_for_all_zero_record` (pallet).
- **Retrieval challenges, fixed afterwards.** `challenge::check_published` rejected an identity commitment, so a retrieval challenge drawn on an all-zero record could not be published, and the disputes D1 and D2 rejected identity openings, so a challenger that published a wrong `β` on such a record could not be disputed.
  - **Soundness with `com` the identity.** Every honest `β_j` is 0, every share `e(r_j·(com − β_j·[1]_1), [1]_2)` is the unit of GT, and the key is public. That is sound: by binding, the only record with that commitment is all zeros, so anyone can produce it and possession proves nothing that is not already public. The same holds today for any constant record (`com = β·[1]_1`), which was already accepted. A wrong `β_j` is still caught by D1, with the identity as opening. Ciphertexts stay required to be non-identity: an identity ciphertext would make the key public for any record.
  - **Change:** `check_published` decodes `com` with `g1_decode_or_identity`; the pallet decodes D1 and D2 openings the same way. Test `all_zero_record_challenges` (pallet): an honest challenge passes, a wrong `β` is upheld by D1, an arbitrary key hash by D2. `malformed_publications` (`sp-data-domain`) now expects the identity commitment to be accepted and an off-curve one rejected.

## 3. Implementation

| Where | What |
|---|---|
| `sp-data-domain` | `publish::verify_encoded`, the check from encoded `y` and `π`. `PublishError::Encoding`. `curve::g1_decode_or_identity`, used for `com` and `π` in the publish check. Module doc on the reuse. |
| `pallet-data-domain` | The publish answer's `π` is decoded allowing the identity (one line). New test for an all-zero record. |
| `data-domain-client::records` | `RecordOpening` (80 bytes), `open`, `commit_and_open` (one inverse FFT, two MSMs), `opening_for` (from a known commitment, one MSM), `verify_opening`, and `VerifyMode { Recompute, Opening }` with `check(setup, mode, record, com, opening)`. `PreparedObject::with_openings` and `for_mode`, plus `PreparedObject::openings`. |
| `data-domain-client::transport` | `put_record(.., data, opening: Option<RecordOpening>)`. `get_record` returns `ServedRecord { data, opening }`. Byte counters include the 80 bytes. |
| `data-domain-client::writer` | `upload` sends each record's opening when the object was prepared with them. |
| `data-domain-client::reader` | `Reader::with_mode`. In Opening mode it checks by opening, and by the answer's `(y, π)` for published records. `RecordFault::BadOpening`. `ReadReport` counts records checked each way and the time spent checking. |
| `data-domain-client::chain` | `published_answer(id)`, the whole publish answer from the block body; `published_record` is derived from it. `MockChain` keeps the whole answer. |
| `data-domain-operator` | `OperatorConfig::verify: VerifyMode`. Ingestion, repair fetch and publish-answer intake go through `records::check`, and the opening is stored. Reads return the stored opening; in Opening mode an opening is computed once and cached when a record has none. Publish answers use the stored opening. New stats: `ingest_by_opening`, `ingest_by_recompute`, `ingest_rejected`, `openings_computed`, `opening_compute_times`, `publish_answers_from_stored`. |
| `data-domain-operator::store` | `put_opening` and `get_opening`: `MemStore` keeps a second map, and `DiskStore` writes `{index}.open`. Temporary files are now `{index}.rec.tmp` and `{index}.open.tmp`. `remove` and `remove_object` drop openings too. |
| `data-domain-operator/examples/fs_ingest.rs` | The measurements below. |

**Modes.**
- `Recompute` is the step-4 path and the default of `Reader::new` and of `Sim::new`. It always recomputes the commitment. An opening that comes with the record is checked too, and a bad one rejects the record even if the data are right, so stored openings are always valid.
- `Opening` checks the opening. It falls back to recomputation when a record comes without one, from an older writer for example.

**What still needs an MSM:**
- **The writer:** a commitment and an opening per record, two MSMs.
- **Retrieval challenges:** answering ingestion, audit, repair or permissionless challenges is an opening at a fresh point `α` plus decapsulation, unchanged at about 0.31 core-seconds. So is filing a D1 dispute.
- **Live latency:** the writer's ingestion challenges, one answer per replica per object, still take one MSM each.
- **Records held without an opening:** one MSM each, once, on the first read or publish challenge.
- Challengers are unchanged: encapsulation evaluates `f(α)` and needs no MSM.

## 4. Measurements

**Machine.**
- 4-core 2.3 GHz Xeon (cloud), shared with another agent's builds and tests. Load average was 2–26 during the runs; see the `uptime` lines in the output.
- The per-record figures are on one pinned core (`taskset`), three runs (n = 8, 16, 16), and agree within 3%.
- `rust-kzg-blst` is built without its `parallel` feature (one thread per MSM) and at `opt-level = "s"`, as in step 4.
- The end-to-end runs are in process: `MockChain`, three operators in memory, `LocalNetwork` with no real network, and one upload thread per replica, so each operator checks on one core.

### Per record, one core

| Operation | Median of runs |
|---|---|
| Check by recomputation (inverse FFT and a 2^15-point MSM) | **306 ms** (305–308) |
| Check by opening, total | **11.0 ms** (11.0–11.1) |
| — scalars, BLAKE3 of 1 MiB, `HashToFr` (the point `z`) | 1.1 ms |
| — decoding 2^15 scalars, barycentric `g_v(z)` (domain roots, batch inversion) | 8.7 ms |
| — decoding `y`, `π`, `com`; KZG check (two pairings) | 1.0 ms |
| Writer: commitment only | 306 ms |
| Writer: commitment and opening (one shared inverse FFT) | **617 ms** (613–623), 2.0× |
| Operator: opening of a held record from the chain's commitment (inverse FFT, MSM) | 322 ms |
| Operator: publish answer, from a stored opening / computed | **0.1–0.2 ms** / 318–342 ms |

**Can the writer's opening reuse the commitment's work?** Only the coefficient form, which comes from one inverse FFT of about 10 ms:
- The opening is the commitment to a different polynomial, `q = (g_v − y)/(X − z)`. That needs its own MSM, and `z` is known only after `com`, so the two MSMs cannot be merged.
- A batched opening would bring the writer back to about one MSM per record. A single opening of `Σ γ^k g_k` at one point hashed from all commitments and records of an upload costs one MSM per upload. But it gives no per-record openings for reads and publish answers (Section 6).
- Not tried: precomputed fixed-base tables (`FsKZGSettings::precomputation`) and the `parallel` feature, which speed up both MSMs.

### End to end, three operators

16 records: four runs. 64 records: two runs. 256 records: one run. Ranges over the runs.

| Records | Mode | Writer prepare (4 threads) | Upload to 3 operators | Operator check / record (mean) | Create to `Live` | Prepare + create to `Live` | Verified read (one thread) |
|---|---|---|---|---|---|---|---|
| 16 | Recompute | 1.3–2.6 s | 5.1–7.7 s (2.1–3.1 records/s per replica) | 315–480 ms | 6.1–8.7 s | 7.4–11.3 s | 4.9–5.3 s (303–329 ms/record) |
| 16 | **Opening** | 2.5–5.3 s | **0.18–0.34 s** (47–88 records/s per replica) | **11–19 ms** | **1.2–1.5 s** | 3.8–6.7 s | **0.20–0.21 s** (11–12 ms/record) |
| 64 | Recompute | 9.0–9.1 s | 27.1–31.2 s | 419–486 ms | 28.1–32.3 s | 37.0–41.4 s | 20.3–20.7 s |
| 64 | **Opening** | 14.0–14.1 s | **0.84–0.90 s** | **12.8–13.2 ms** | **1.8–1.9 s** | 15.9 s | **0.88–0.91 s** |
| 256 | Recompute | 21.1 s (12.1 records/s) | 91.5 s (2.8 records/s per replica) | 355 ms | 92.5 s | 113.6 s | 80.2 s (312 ms/record) |
| 256 | **Opening** | 55.6 s (4.6 records/s) | **3.3 s** (78 records/s per replica, 76 MiB/s) | **12.3 ms** | **4.3 s** | **59.9 s** | **3.5 s** (12.5 ms/record) |

- From the end of the upload to `Live` takes 1.0–1.1 s in both modes: 5 blocks, mostly the three ingestion-challenge answers (one MSM each).
- All 15 tests pass in both modes, so all seven scenarios behave the same.
- The writer's prepare time varies with the other agent's load: 6–12 records/s on 4 threads in Recompute mode, 3–6 in Opening mode.

### Per GiB (1,057 records), per party

| Party | Recompute (step 4) | Opening | |
|---|---|---|---|
| Writer (commitments, plus openings) | 323 core-s | **652 core-s** | 2.0× more |
| Each operator, ingestion check | 323 core-s | **11.6 core-s** | 28× less |
| Each operator, serving reads | 0 | 0 (stored openings); 340 core-s once if held without openings | |
| Each operator, publish answer | 0.32 s per record | 0.2 ms | |
| Reader, verified read | 323 core-s | **11.6 core-s** | 28× less |
| All ingestion CPU, writer and `r` = 3 operators | 1,292 core-s | **687 core-s** | 1.9× less |
| Operator cores to check at 1 Gbit/s (1 GiB in 8.6 s) | 38 | **1.35** | |

**Time to `Live` for 1 GiB.** Writer with `W` cores, operators with `P` cores each. The writer must post all commitments before operators can check anything.

```text
Recompute:  T ≈ 323/W + max(323/P, transfer) + ~1 s
Opening:    T ≈ 323/W + max(323/W, transfer, 11.6/P) + ~1 s   (openings computed after create, overlapped with upload)
            T ≈ 652/W + max(transfer, 11.6/P) + ~1 s           (as implemented: everything prepared before create)
transfer = 8.6 s per operator at 1 Gbit/s, or 25.8 s if the writer's single 1 Gbit/s uplink carries all three copies
```

| Machines | Recompute | Opening (as implemented) | Opening (pipelined) |
|---|---|---|---|
| `W` = `P` = 4 | 81 + 81 ≈ 163 s | 163 + 9…26 ≈ 173–190 s | 81 + 81 ≈ 163 s |
| `W` = 16, `P` = 4 | 20 + 81 ≈ 102 s | 41 + 9…26 ≈ 50–67 s | 20 + max(20, 9…26) ≈ 41–47 s |
| `W` = 4, `P` = 38 | 81 + 9 ≈ 90 s | 173–190 s | 163 s |

- **The PoC run.** Operators checked on one core each, against the writer's four. At 256 records, time to `Live` halved: 114 s to 60 s.
- **Equal machines.** With writer and operators on equal machines, time to `Live` does not improve. Before, one writer MSM and one operator MSM were on the critical path; after, two writer MSMs are.
- **What changes is who pays and how much in total.**
  - The writer's cost is under its own control: more cores, a GPU, or batching (Section 6).
  - Operators serve many writers. Their capacity bounds the Data Domain's ingest rate, and drops from 38 cores to 1.35 cores per Gbit/s.
  - Total ingestion CPU nearly halves, and reads become 28× cheaper.
- Design Section 7's "ingestion bound by bandwidth" now holds for operators. The writer is bound by two MSMs per record, about 650 core-seconds per GiB.

## 5. Proposed text for AIP-4

Adopted in AIP-4 (commit "AIP-4: check records by a Fiat–Shamir opening at ingestion and on reads").

**Section 4 (Ingestion), replace the "Receipts" bullet with:**

> - **Receipts.** Each operator checks the data against the record commitments and submits a signed receipt. The check does not recompute commitments. With each record the writer sends an opening of the record's polynomial at the Fiat–Shamir point `z = HashToFr(tag ‖ com ‖ H(record))` of publish answers (Section 5a), where `com` is the record's commitment in the registry. The operator evaluates the record at `z` by the barycentric formula and checks the opening against `com` (two pairings): about 11 ms per 1 MiB record, instead of 0.31 core-seconds to recompute the commitment. Data that do not match `com` would pass only if `z` were one of at most 2^15 roots of a nonzero polynomial. The operator keeps the opening with the record (80 bytes) and serves it with every read. The writer pays one more 2^15-point MSM per record (0.62 core-seconds per record in total, against 0.31). Operators then need about 1.4 cores per Gbit/s of ingestion instead of about 38.

**Section 2 (Operations table), Read row:**

> | Read | served by operators off chain, each record with its opening; readers check it against the registry's commitments as in Section 4 |

**Section 5a (Publish challenges), "Answering", append:**

> The opening the replica received at ingestion is a valid answer, so publishing costs it block space but no computation.

**Section 6 (Repair), first bullet, after "fetches from survivors":**

> (records with their openings, checked as in Section 4)

**Costs table:**

> | Operators | … about 11 ms per ingested record (about 1 MiB) to check its opening, 12 core-seconds per GiB; 0.29 core-seconds per answered challenge … |
> | Writers | lease at the assigned operators' prices; challenge share; a commitment and an opening per record (about 0.62 core-seconds per record, 650 per GiB) |

**Security considerations, new bullet:**

> - **Ingestion and reads without recomputation.** An operator or reader accepting a record by its opening is fooled with probability at most `q · 2^15 / r` after `q` hash evaluations (about `q · 2^-240`). The point binds the registry's commitment, so a writer cannot choose a commitment after seeing the point, and the point binds the whole record.

## 6. Deviations and open points

- **One tag with publish challenges.** This is deliberate (Section 2): the stored opening is the publish answer.
- **Fallbacks.** Opening mode falls back to recomputation for a record without an opening, rather than rejecting it. Recompute mode also checks an opening that comes with the record, and rejects a bad one.
- **No pipelining.** The writer computes all commitments and openings before `create`. Computing openings after `create`, while uploading, would take one MSM per record off the critical path; see the time-to-`Live` table.
- **Batched openings, not done.** One opening per upload, of `Σ γ^k g_k` at a point hashed from all commitments and records, would cut the writer to one MSM per record plus one per upload. Operators would still check in about 9 ms per record, the barycentric evaluations. Per-record openings for reads and publish answers would then be sent later by the writer, each checked in 11 ms, or computed by operators.
- **Stored openings are trusted.** An operator does not re-check its stored opening before using it in a publish answer. It checked the opening at ingestion; a corrupted store would cost it the publish challenge.
- **In process only.** No real network and no HTTP transport (step 5). One upload thread per replica, so each operator checks on one core.
- **Barycentric evaluation**, 8.7 ms, rebuilds the domain's roots on every call (`FsFFTSettings::new`). Caching them would help native checkers. The runtime path is unchanged.
- **Zero records under retrieval challenges** remain open (Section 2).

## Tests

Command: `cargo test --release -p sp-data-domain -p pallet-data-domain -p data-domain-client --features data-domain-client/mock-chain -p data-domain-operator`. Everything passes: 2 + 5 (`sp-data-domain`), 21 (`pallet-data-domain`, 1 new), 6 (`data-domain-client`, 2 new), 15 (`data-domain-operator` e2e). `data-domain-client` without features: 4 pass.

- **The seven step-4 scenarios run in both modes** (`recompute::*` and `opening::*`), with mode-specific checks:
  - in Opening mode, ingestion and reads go by opening, and openings are stored on disk;
  - no opening is computed for reads;
  - during repair, the survivors' publish answers come from stored openings, and the replacement keeps them;
  - a corrupted read is rejected as `BadOpening`.
- **New `opening_rejects_bad_records`.** At ingestion, each of these is rejected and nothing is stored:
  - a wrong `y`;
  - a proof for another point;
  - a non-canonical `y`;
  - an invalid proof point;
  - another record's opening;
  - a tampered record with the true opening;
  - a tampered record with its own valid opening, for its own commitment;
  - record 1 sent as record 0 with its own opening.

  The honest upload then goes `Live` by openings. A replica whose stored opening is wrong is rejected on read (`BadOpening`), and the read completes from another replica.
- **New `records::tests::openings_check_and_reject`.** The same cases at the library level, in both modes, plus a short record. The operator's opening equals the writer's and is a valid publish answer.
- **New `records::tests::zero_record_opens` and `publish_answer_for_all_zero_record`.** Section 2.
- `cargo fmt` is clean. `cargo clippy --all-targets` is clean for the touched crates; the one warning is in the untouched `subspace-data-segments`. `sp-data-domain` builds without `std`.

---

## 中文摘要

**PoC-5：用 Fiat–Shamir 打开证明代替重算承诺来校验记录（结果草稿）**

- **问题**：第 4 步发现入库和带校验的读取受 CPU 限制。每个校验记录的一方都要重算 KZG 承诺：一次 2^15 点 MSM，每条 1 MiB 记录约 0.31 核秒，每 GiB 约 330 核秒，而 1 Gbit/s 传 1 GiB 只要 8.6 秒。
- **方案**：
  - 发送方给每条记录附上多项式在 `z = HashToFr(tag ‖ com ‖ BLAKE3(全部标量))` 处的打开证明 `(y, π)`，共 80 字节。这个 `z` 与公布挑战的 Fiat–Shamir 点完全相同。
  - 接收方先检查长度和编码，`com` 必须取自链上（承诺列表经注册表 Merkle 根核对），不能取自发送方。然后自己算出 `z`，用重心公式由记录本身算出 `g_v(z)`，检查它等于 `y`，再做一次两次配对的 KZG 校验。
  - 运营者把打开证明与记录一起存盘，读取时一并返回，应答公布挑战时直接复用，不需要任何 MSM。
  - 原有的重算路径作为 `VerifyMode::Recompute` 保留，供对比和审计。
- **安全性**：
  - 在 AGM 和 q-SDH 下，通过校验即 `g_v(z) = f(z)`。数据不符时 `z` 必须是一个次数小于 2^15 的非零多项式的根，在随机预言机模型下概率 ≤ 2^15/r ≈ 2^-240；穷举 `q` 次也只有 `q · 2^-240`。
  - `z` 必须绑定承诺：否则写入者可以在知道 `z` 之后再选承诺，坑害运营者。
  - `z` 必须绑定整条记录：否则可以改动未哈希的两个值来抵消。
  - 与公布挑战共用标签是安全的：同一关系、同一证明，而且证明由 `(com, v)` 唯一确定。正因如此，入库时存下的打开证明就是公布应答。
  - 顺带修复一个 bug：全零记录的承诺和打开证明都是无穷远点，原来公布校验会拒绝它，持有这种记录的副本无法应答公布挑战，会被罚没。现已允许无穷远点。取回挑战对全零承诺仍然拒绝，留作待办。
- **测量**（4 核，与他人共用）：
  - 单核每条记录：重算校验 306 ms，打开证明校验 11.0 ms（28 倍），其中哈希 1.1 ms、重心求值 8.7 ms、配对 1.0 ms。
  - 写入者计算承诺加打开证明 617 ms，约为原来的 2 倍：两次 MSM 无法合并，只共享一次逆 FFT。
  - 公布应答从 0.32 秒降到 0.2 毫秒。
  - 端到端 256 条记录、3 个运营者：上传从 91.5 秒降到 3.3 秒，从创建到 Live 从 92.5 秒降到 4.3 秒，读取从 80 秒降到 3.5 秒；含写入者准备的总时间从 114 秒降到 60 秒。
- **每 GiB 外推**：
  - 每个运营者入库校验 323 → 11.6 核秒，读者同样；写入者 323 → 652 核秒；入库总 CPU（写入者加 3 个运营者）1,292 → 687 核秒。
  - 运营者按 1 Gbit/s 入库需要的核数从 38 个降到 1.35 个。
  - 写入者与运营者机器相同时，到 Live 的时间不变：关键路径从“写入者一次 MSM 加运营者一次 MSM”变成“写入者两次 MSM”。但成本转到写入者一侧，由写入者自己决定投入多少，例如更多核、GPU 或批量打开。
- **测试**：第 4 步的 7 个端到端场景在两种模式下都通过（共 15 个测试）；新增负面测试：错误的打开证明、别的记录的打开证明、与承诺不符的记录，在入库和读取时都被拒绝。
- **建议的 AIP-4 修改**：第 4 节“回执”改为按打开证明校验；第 2 节读取一并返回打开证明；第 5a 节注明入库时的打开证明即公布应答；第 6 节修复时按打开证明校验；成本表补充写入者每条记录约 0.62 核秒、运营者每条记录约 11 ms；安全考虑新增一条。
