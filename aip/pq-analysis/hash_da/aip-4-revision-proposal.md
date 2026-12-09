# Proposal: revise AIP-4 to hash-based commitments and challenges

**Status:** proposal, 2026-12-09, **not yet applied to AIP-4**. It needs the author's confirmation, and decisions E1–E4 (section 1). **Basis:**
- [`aip-6-7-revision-proposal.md`](./aip-6-7-revision-proposal.md), applied on 2026-12-08: data segments are committed by AIP-8 segment roots, and AIP-4 is the last dependency on KZG in AIP-6's stage 1;
- [`hybrid_measurements.md`](./hybrid_measurements.md) for the cost of a record root (row extension and a `2^17`-hash tree, about 40 ms on one core);
- AIP-4's own measurements ([`aip-4-analysis/`](../../aip-4-analysis/)) for the KZG figures compared against.

The hash-based figures below are **estimates** derived from those measurements. AIP-4's operations have not been benchmarked with hash commitments.

## Summary

AIP-4 is not deployed, so it can drop KZG before launch, as AIP-6 and AIP-7 did. It uses KZG in four places. Each moves to AIP-8's BLAKE3 record roots and Merkle paths:

- **Create.** The call carries one 32-byte record root per record instead of a 48-byte KZG commitment. Domain state keeps one 32-byte **object root**, a Merkle root over the record roots.
- **Ingestion and reads.** Operators and readers recompute each record's root (about 40 ms per 1 MiB record) instead of checking a Fiat–Shamir opening (about 11 ms). The check becomes exact, without a probability bound, and writers no longer compute openings.
- **Retrieval challenges.** A beacon picks a record and one chunk in it. The replica answers with the chunk and its Merkle path to the object root, about 0.9 KB, checked on chain with about 30 hashes. This replaces KZG witness encryption and on-chain pairing disputes.
- **Publish challenges.** The replica still publishes the 1 MiB piece. The runtime recomputes its record root instead of checking an opening.

Stage 1 of AIP-6 and migration into data segments (AIP-4 Section 8) then share AIP-6's record roots, so AIP-6's stage 1 no longer needs KZG anywhere.

## 1. Decisions needed

| # | Decision | Proposed | Alternatives |
|---|---|---|---|
| E1 | Replace KZG witness-encryption retrieval challenges | yes, with hash-based chunk challenges, before launch | keep them, covered only by AIP-8's KZG tripwire; then stage 1 keeps a KZG commitment alongside the record roots for AIP-4 alone |
| E2 | Chunks per challenge (`k`) | 1, by the same argument as today's `ℓ = 1` (section 4) | 4–8 chunks: about 2.5–4.7 KB per answer, and no gain the next challenge would not give |
| E3 | How answers reach the chain | in full, about 0.9 KB per answer | **optimistic:** a 32-byte hash of the answer on chain, the answer served off chain, and the full answer on chain only when disputed. On-chain bytes as today, but one more dispute window and a watcher role |
| E4 | What the Create call carries | all record roots (32 bytes per record), from which the runtime computes the object root | the object root only; operators keep the record-root list and serve it. Smaller calls, but a list withheld by every replica leaves readers unable to check single records |

## 2. AIP-4 changes

| Section | Today | Proposed |
|---|---|---|
| Abstract | "retrieval challenges based on KZG witness encryption" | "retrieval challenges based on Merkle proofs against the object root" |
| §2 Create | record commitments (KZG, Subspace record format), 48 bytes per record | record roots (AIP-8, the same record format), 32 bytes per record; state keeps the object root `object_root = MerkleRoot(record_leaf(root_0), …)` with AIP-8's domain-separated leaves and nodes |
| §2 Read | each record with its opening | each record alone; the reader recomputes its root and checks it against the record-root list (or a path to the object root) |
| §4 Receipts | writer sends an opening at `z = HashToFr(tag ‖ com ‖ H(record))`; operator checks it with two pairings, about 11 ms per record; error bound `q · 2^-240` | operator extends the record, computes its root, and compares it with the registry's record root: about 40 ms per record, exact. The writer sends nothing beyond the records |
| §5 Protocol | `aigg:storage:kzg-we-challenge:v1`: a key encrypted to fresh evaluation points; answer = the key, checked with one hash; pairings on chain in disputes, through host functions in the domain executor and `sp-domains-fraud-proof` | **Chunk challenge:** the challenge fixes `(object, record, chunk)` from the beacon after it is issued. The answer is the chunk, its 16-level path to the record root, the record root, and the record's path to the object root. The runtime checks it with about 30 BLAKE3 hashes. No disputes and no host functions |
| §5 Why (cost per answer) | an opening of a 1 MiB record at a fresh point: 0.29 core-seconds, about 2.4 cores per 100 TiB held | read the record and rebuild its tree: about 0.04 core-seconds, about 0.34 cores per 100 TiB. A replica that stores record trees can answer with a disk read, at about 4× the storage per record (fewer if it keeps only the upper levels) |
| §5 `ℓ` | constraints per challenge, 1 | replaced by `k`, chunks per challenge, 1 (E2) |
| §5 permissionless challenges | by anyone holding the data | by anyone: the challenger needs only the object root |
| §5a Answering | the piece plus an opening at a Fiat–Shamir point; 10.3 ms native, about 50 ms in Wasm, 31.8 ms benchmarked weight | the piece; the runtime extends it and computes its root: about 40 ms native, Wasm **not measured** (the same measurement as AIP-6's fraud proof, D3). Block space is unchanged at 1 MiB |
| §6 Repair | records with their openings, checked as in §4 | records, checked by their roots as in §4 |
| §8 Blob availability (stage 1) | the Sealed object shares the record commitments with AIP-6 | the Sealed object's record roots are the data segment's record roots; each attesting replica also runs AIP-6's record check (§5.1a), as AIP-6 already requires |
| §8 Migration | "the record format is the same, so no re-encoding of commitments is needed" | the same, with record roots: the writer adds the parity records and the segment root of AIP-6 |
| §9 Parameters | `ℓ` = 1, 0.29 core-seconds each; `d_pub` covers about 50 ms of Wasm | `k` = 1; `d_pub` set from the Wasm measurement of the publish answer |
| Backward compatibility | registering pairing host functions in `sp-domains-fraud-proof` if on-chain pairing disputes are enabled | **not needed**: no pairings anywhere |
| Security | ingestion by opening (`q · 2^-240`); all-zero records and the identity point; constant records | ingestion is exact; the identity-point rule goes away; constant records unchanged; new: what a challenge reveals (section 4) |
| Costs | see section 3 | see section 3 |
| Reference implementation | PoC-5 built with KZG (`crates/data-domain-operator`, `crates/data-domain-client`, the pallet) | to be redone: ingestion check, challenge answer and verification, publish answer |
| References | `aigg:storage:kzg-we-challenge:v1`; Fleischhacker, Hall-Andersen and Simkin [FHS24] | no longer needed by AIP-4; AIP-8 for record roots |

## 3. Costs, before and after

| Item | KZG (measured, AIP-4) | Hash (estimate) |
|---|---|---|
| Create call | 48 bytes per record, 51 KB per GiB | 32 bytes per record, 32 KB per GiB (E4 as proposed) |
| Domain state per object | about 310 bytes with three replicas | about 342 bytes: the same plus the 32-byte object root |
| Writer | a commitment and an opening per record: 0.62 core-seconds, about 650 per GiB | a record root per record: about 0.04 core-seconds, about 41 per GiB |
| Operator ingestion | about 11 ms per record; about 1.4 cores per Gbit/s | about 40 ms per record; about **4.8 cores per Gbit/s** (more expensive) |
| Answering a challenge | 0.29 core-seconds; about 2.4 cores per 100 TiB | about 0.04 core-seconds; about 0.34 cores per 100 TiB |
| On-chain answer | a key revealed and checked with one hash; a commitment and a key hash per challenge (about 80 bytes) | about 0.9 KB, checked with about 30 hashes (E3 as proposed) |
| On-chain bytes per 100 TiB held | about 102,400 challenges per era: about 8 MB per era | about 92 MB per era, about 46 KB per block; at 1 PiB about 460 KB per block of a 5 MiB block. Under E3's optimistic variant, about 3.3 MB per era |
| Disputes | 0.85–1.3 ms native per constraint, 7–8 ms benchmarked weight | none |
| Publish answer | 10.3 ms native; 31.8 ms benchmarked weight; 1 MiB | about 40 ms native; Wasm not measured; 1 MiB |
| Reader | about 11 ms per record; 256 MiB in 3.5 s | about 40 ms per record; 256 MiB in about 10 s on one core, parallel across records |

The figures per answer assume a 1 GiB object (1,024 records, a 10-level object path): chunk 32 bytes, record path 512, record root 32, object path 320. An era is 2,016 blocks.

## 4. Security notes

- **One chunk per challenge is enough.** A record is the Subspace record format: its 2^15 source chunks are extended to 2^16, and any half determines the rest. A replica that holds at least half of a record's chunks can rebuild the record, so it holds the data. A replica that holds less than half has lost it, and a random chunk is then missing with probability at least 1/2. A replica holding 100 TiB answers about 102,400 challenges per era, so deleting any measurable fraction of its records, wholly or in part, is caught within an era. This is the argument for `ℓ = 1` today, where an opening at a fresh point also needs at least half the record.
- **No precomputation.** The chunk is fixed by the beacon after the challenge is issued, as the evaluation points are today. Fetching from another replica on demand (outsourcing) is not prevented by either scheme; independence profiles and the bond are the defense, as now.
- **What a challenge reveals.** An answer publishes one 32-byte chunk of the record. A witness-encryption challenge publishes nothing. Objects that must stay private must be encrypted by the writer, which they should be already, since operators see the data. AIP-4 should state this as a rule.
- **Ingestion is exact.** A record is accepted only if its recomputed root equals the registry's. The probability bound and the identity-point rule of today's opening check go away.
- **Consistency of the writer's roots** matters only where records are erasure-coded across records: in AIP-6's stage 1 and in migration. There AIP-6's record check (§5.1a) and fraud proof apply. A plain Data Domain object has no cross-record code, and a wrong record root only makes the writer's own object unreadable.
- **Constant records** are unchanged: a challenge on a constant record passes without the data, as today.
- **Quantum.** The chunk challenge rests on BLAKE3 alone (about 128-bit preimage resistance against quantum search). Nothing in AIP-4 then rests on BLS12-381 or on a trusted setup.

## 5. Other AIPs and documents

- **AIP-6.** Stage 1 no longer needs KZG for AIP-4. Its note that AIP-4 is the last dependency (revision proposal, section 2, "Stage 1 and AIP-4") is resolved.
- **AIP-5.** Its Autonomys path depends on AIP-4's `OperatorDropped` event, not on the form of the challenge, and is unaffected. Its Bitcoin path (scheme Annex A) defines its own challenge circuit. Whether that circuit refers to AIP-4's KZG challenges must be checked in the scheme before AIP-5 is revised. AIP-5's slashing itself rests on Bitcoin's signatures and on witness encryption, and stays outside this proposal.
- **AIP-10.** Its list of what stays on KZG shrinks to AIP-5.
- **pq-analysis.** Section 0 and the risk table: AIP-4's challenges move to hashes.

## 6. What stays open after the revision

- The Wasm cost of recomputing a record root in a publish answer, together with AIP-6's fraud proof.
- Benchmarks of ingestion, challenge answers and on-chain checks with hash commitments: the figures above are estimates.
- E3: whether on-chain bytes at large holdings justify the optimistic variant.
- AIP-5's Bitcoin-path challenge circuit (section 5).

## 中文摘要

- **状态**：2026-12-09 的修订提议，**尚未改进 AIP-4**，需作者确认 E1–E4。下面的哈希方案数字是根据已有测量估算的，AIP-4 本身还没用哈希承诺实测。
- **做法**：AIP-4 用 KZG 的四处全部改成 AIP-8 的 BLAKE3 记录根和 Merkle 路径。
  - **创建**：每条记录 32 字节记录根，链上状态只存 32 字节的对象根。
  - **写入和读取检查**：直接重算记录根（每条约 40 ms），校验是确定的，写入者也不用再算打开证明。
  - **取回挑战**：信标选出记录和其中一个 chunk，副本给出 chunk 和到对象根的 Merkle 路径（约 0.9 KB），链上约 30 次哈希。不再有见证加密、配对争议和配对 host function。
  - **公开挑战**：仍公布 1 MiB piece，运行时重算记录根。
- **待决定**：
  - E1：在上线前替换取回挑战（建议是）；
  - E2：每次挑战抽 1 个 chunk（建议）；
  - E3：应答完整上链，约 0.9 KB（建议），或乐观模式（只上链 32 字节哈希，有争议时才放完整证明）；
  - E4：创建调用带全部记录根（建议），或只带对象根。
- **成本（估计）**：
  - 写入者从约 650 降到约 41 核秒/GiB；
  - 应答挑战从 0.29 降到约 0.04 核秒，每 100 TiB 从约 2.4 核降到约 0.34 核；
  - 运营方写入检查从约 1.4 升到约 4.8 核/Gbit/s；
  - 挑战上链量从每 100 TiB 每 era 约 8 MB 升到约 92 MB（约每块 46 KB），这是主要代价；
  - 公开挑战在 Wasm 里的成本未测。
- **安全**：
  - 每次抽 1 个 chunk 就够：记录是 2 倍纠删码，副本留着至少一半 chunk 就能还原记录；不到一半就丢了数据，抽中的 chunk 缺失概率至少 1/2。理由与现在 `ℓ = 1` 相同。
  - 每次挑战会公开 32 字节数据，须保密的对象要由写入者加密，这条要写进 AIP-4。
  - 写入检查变成精确校验，单位元规则不再需要。
  - 整个 AIP-4 只依赖 BLAKE3。
- **其他**：
  - AIP-6 一期从此完全不用 KZG；
  - AIP-5 的 Autonomys 路径只看 `OperatorDropped`，不受影响；Bitcoin 路径（方案 Annex A）自己的挑战电路需另行检查；
  - PoC-5 的写入检查、挑战和公开挑战要按哈希方案重做。
