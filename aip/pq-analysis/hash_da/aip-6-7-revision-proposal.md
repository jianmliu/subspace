# Proposal: revise AIP-6 and AIP-7 to hash-based commitments

**Status:** proposal, 2026-12-08. **Applied** the same day with the recommended decisions D1–D5 (D1 hash commitments in both stages, D2 `t = 2`, D3 a whole-record fraud proof, D4 `y_digest` on chain, D5 zeroed KZG fields) to AIP-6, AIP-7, AIP-3 §6, AIP-10 §2 and AIP-8's open question 3. AIP-4's revision is still separate. **Basis:**
- [`README.md`](./README.md) (survey, ZODA and hybrid measurements, STARK research);
- [`hybrid_security.md`](./hybrid_security.md) (security argument, not externally reviewed).

## Summary

Neither AIP-6 nor AIP-7 is deployed, so they can use hash-based commitments from the start instead of KZG, with no migration later. The change:
- **Commitment.** Each data segment is committed by AIP-8's BLAKE3 Merkle **segment root** over its 256 record roots. Blocks carry it, with a 32-byte digest of the two random-combination vectors `y_1, y_2`: **64 bytes per segment**, against 48 today.
- **Consistency.** It is checked by whoever holds a record:
  - an AIP-7 custodian, an AIP-6 stage-1 replica or a reconstructor checks the record's Merkle path, its row encoding, and two random linear combinations;
  - a failed check is a **fraud proof**, gossiped and accepted on chain, and it makes the blob `Dropped` or `Demoted`.

  This replaces the 6 KiB manifest check and `extend_commitments`.
- **Samples.** A 16-chunk group with Merkle paths (**1,184 bytes**, against 568), checked by membership only.
- **No FK20 and no proof sets.** The writer's cost falls from 2,052 core-s to about 12 core-s per segment. Custodians hold 1 MiB per record instead of 1.19 MiB, and check it in 47 ms instead of 0.36 s. Reconstruction no longer recomputes proofs.

**The costs of the change:**
- per-node sampling about doubles: 86.7 KiB per segment, against 41.6;
- a fraud proof of about 1 MiB;
- a network assumption: fraud proofs arrive within the pending window;
- weaker repairability for records only the adversary holds.

## 1. Decisions needed

| # | Decision | Proposed | Alternatives |
|---|---|---|---|
| D1 | Adopt hash-based commitments for data segments, in both stages | yes, from the start | keep KZG for `Pending` blobs only, behind AIP-8's tripwire |
| D2 | Number of random combinations `t` | 2 (`hybrid_security.md`, section 5) | 1, only with a stronger proof than exists |
| D3 | On-chain fraud proof | the failing record's source half (1 MiB), its path, `y_1, y_2`; weight set from Wasm measurement (not yet done) | a column proof (about 200 KiB), which needs one cell of the bad record (`hybrid_security.md`, section 8); both later |
| D4 | Where `y_1, y_2` live | a 32-byte digest in `add_segments` and the data segment header; the vectors (8 KiB) in the segment manifest on the DSN | full vectors in blocks: 8 KiB per segment, rejected for block-history growth (AIP-6 §2) |
| D5 | Data pieces' KZG fields (record commitment, witness: 96 bytes) | kept in the piece format, set to zero for data pieces until the next piece-format change | reuse the 96 bytes for the record root and part of its path |

## 2. AIP-6 changes

| Section | Today | Proposed |
|---|---|---|
| §2 `add_segments` | `segment_commitments: [KzgCommitment]`, 48 bytes per segment; the runtime checks each is a G1 point | `segments: [(segment_root: Blake3Hash, y_digest: Blake3Hash)]`, 64 bytes per segment. `segment_root` is AIP-8's root over the 256 record roots; `y_digest = H("aip6/y" ‖ y_1 ‖ y_2)`. The writer derives `ρ_l = H(segment_root, l)` and computes `y_l = X̃ ρ_l`. 1 TiB of source data needs about 541 KB per 8,457 segments, against 406 KB |
| §3 header | `DataSegmentHeader { …, segment_commitment, … }` | `{ …, segment_root, y_digest, … }`. Nodes still derive it from extrinsics alone |
| §4 publication | pieces with KZG record commitment and witness; FK20 proof sets (192 KiB per record) for stage 2; a 6 KiB commitment manifest | Pieces hold the record; the KZG fields are zero (D5). No proof sets. The **segment manifest** holds the 256 record roots (8 KiB) and `y_1, y_2` (8 KiB), and is checked against `segment_root` and `y_digest` |
| §4 checking pieces | record against record commitment, record commitment against segment commitment by witness (about 0.29 s) | compute the record root (row extension and tree, about 40 ms); check it against the manifest's list, and the list against `segment_root` |
| §5.1 states | `Dropped` and `Demoted` on a proof of inconsistency | unchanged, triggered by the new fraud proof |
| §5.1a consistency | the manifest, `extend_commitments` and the segment commitment, checkable without the data | A segment is **consistent** when every record satisfies, for `l = 1, 2`: (a) it is under `segment_root`; (b) its parity half is the row extension of its source half; (c) `⟨source_i, ρ_l⟩ = (G y_l)_i`. A holder of a record checks it at intake. **Before `Live`:** a stage-1 replica holds every record and checks them all; in stage 2, AIP-7 custodians check their records. **Fraud proof:** `prove_inconsistent { blob_id, segment, record_index, source_half, record_path, y_1, y_2 }` (about 1 MiB, D3), valid when the record fails (b) or (c); the runtime re-runs the check. Effects and bounty unchanged. Soundness: no valid proof exists against an honest segment, short of a hash collision |
| §5.1a why commitments cannot be lost | record commitments live in pieces | record roots are recomputed from records; the same argument holds |
| §5.4 tickets, data-slot solutions | data-slot solutions open KZG witnesses against the data segment commitment | data-slot solutions carry AIP-10's 832-byte Merkle proof against the data segment's `segment_root` (AIP-10 extended to data slots) |
| §8 parameters | – | add `t = 2` combinations; remove the KZG-related values |
| Security | consistency by KZG; fraud proof of record commitments | point to `hybrid_security.md`: agreement with two combinations; fraud-proof soundness and timing; repairability |
| Costs | writer: KZG record commitments, FK20; 48 bytes per segment in blocks; 6 KiB manifest | writer about 12 core-s per segment (row and column extension, trees, `y`); 64 bytes per segment in blocks; 16 KiB manifest; piece check about 40 ms |

**Stage 1 and AIP-4.**
- Stage-1 replicas hold whole objects, so they check every record directly and need nothing else.
- AIP-4's Sealed objects today share the record commitments, which their KZG witness-encryption retrieval challenges use. That makes AIP-4 the one dependency left on KZG in stage 1.
- AIP-4's separate revision (hash-based publish and retrieval challenges, listed earlier) should land with this one, or stage 1 keeps a KZG commitment alongside for AIP-4 only.

## 3. AIP-7 changes

| Section | Today | Proposed |
|---|---|---|
| Abstract, "Proofs from the writer" | the writer computes FK20 proofs | the writer computes record roots, the segment root and `y_1, y_2`; there are no per-cell proofs |
| §1 grid | 256 rows × 65,536 cells; groups of 16 cells by coset | unchanged grid. Groups are **16 consecutive s-bucket chunks**, so that one inner Merkle path proves a group |
| §2 samples | 568 bytes: indices, 16 cells, 48-byte multi-proof; checked against the row commitment from the manifest | **1,184 bytes:** indices, 16 chunks (512 bytes), the group's 12-level path to the record root, the record root, and its 8-level path to `segment_root`. Checked by hashing (about 0.01 ms) |
| §3 consistency | every sampler checks the manifest and `extend_commitments` | **samplers check membership only.** A node treats a segment with a valid fraud proof as invalid; it neither marks the blob `Live` nor builds on a block that does |
| §3 detection | `(3/4)^k` for an unrecoverable segment | unchanged for withheld data. Inconsistent records are handled by fraud proofs (`hybrid_security.md`, section 7) |
| §4 fork choice | pending validity, re-admission, archiving guard | Add: a block marking `Live` a blob for which the node holds a valid fraud proof is invalid, and stays so. Fraud proofs are gossiped on `/subspace/das-fraud-proof/0.1.0`, one per (segment, record), verified before relaying. Timing: the proof must arrive before a `mark_live` block reaches archiving depth, at least `D_s` + `K` blocks after `Pending`, against seconds of gossip |
| §5 what a custodian holds | the record (1 MiB) and its proof set (192 KiB); a batched proof-set check, 0.36 s | **the record only**; the intake check of AIP-6 §5.1a, about **47 ms**. On failure it gossips the fraud proof and submits it on chain if no one has |
| §5 reconstructors | decode, then recompute proof sets by FK20 (most of the healing time in PoC-4: 9–23 minutes per segment under load) | decode from accepted records, re-encode, re-seed: seconds of work. A record whose re-encoding does not match its committed root cannot be re-served (repairability, `hybrid_security.md`, section 8). It stays unavailable, and the data remains unique |
| §5 "the writer computes the proofs", "wrong proofs", "proof sets are temporary" | FK20 bullets | removed |
| §5 who serves | proof lookup and row extension | chunks with paths from the record tree, kept from intake (2¹⁶ leaves) or recomputed on demand (about 40 ms) |
| §7 parameters | `c` = 16 and FK20 costs | `c` = 16 chunks per group (sample size); `t` = 2; FK20 rows removed |
| Rationale | "the writer computes the proofs", "groups of 16 cells" (FK20 trade-off) | replaced by: why hash commitments (no trusted setup, post-quantum, cheap writer and reconstruction); why fraud proofs and not up-front proofs (STARK cost, README section 8); group size now trades sample size against the number of paths |
| Security | KZG binding; manifest consistency | add: agreement with two combinations; fraud-proof soundness and propagation; repairability; the cases of `hybrid_security.md` section 7 |
| Costs | writer FK20 0.57 core-hours per segment; 41.6 KiB sampling per segment; 1.49 ms per sample; proof sets 19% of data in caches | writer about 12 core-s per segment; **86.7 KiB** per node and segment (about 35 MiB a day at today's target rate, 44 GiB at late 2024's); about 0.01 ms per sample; no proof sets; custodian intake 47 ms per record |

## 4. Other AIPs and documents

- **AIP-3 §6.** The data-slot proof-of-space seed binds the record root instead of the record commitment: `blake3("autonomys-data-slot-v2" ‖ sector_id ‖ piece_offset ‖ v ‖ record_root)`. The same anti-mask-reuse argument holds, since the root is just as specific to the record.
- **AIP-10.** Its data-slot exception (section 2) goes away: data slots use the same Merkle proof against their data segment's root.
- **AIP-8.** Data segments are born with roots, so its open question 3 (data segments) is answered.
- **AIP-4.** Separate revision (section 2 above).
- **PoC measurements to redo:**
  - PoC-1, Q1 (data segments from commitments alone);
  - PoC-2's data-slot verification costs;
  - PoC-4's custody intake, sampling and healing figures, which were measured with KZG and FK20.

  The fork-choice simulation does not depend on the commitment scheme.

## 5. What stays open after the revision

1. External review of `hybrid_security.md`.
2. Wasm cost of the on-chain fraud proof (D3), and weights.
3. The column fraud proof and samplers keeping accepted samples (repairability exposure).
4. Fraud-proof propagation measured on the PoC-4 test network under load. **Measured** (PoC-4 design Section 11k, [`das_testnet/hash`](../../aip-7-analysis/das_testnet/hash/README.md)): every one of 32 nodes held a valid proof 4.9 s after an inconsistent writer started pushing, 11.3 s while all nodes sampled; offering proofs before sending them keeps it to about one 1 MiB proof per node.
5. Records committed as non-codewords. The fraud proof of §5.1a carried only the source half, which cannot prove a record whose committed chunks are not a row codeword: the recomputed root differs, so membership fails. AIP-6 now takes all `2^16` committed chunks as evidence for that case, but holders receive only the source half and so cannot make it. Found while porting PoC-4; it needs custodians that hold the full extended record, or the column fraud proof (item 3).

## 中文摘要

- **建议**：AIP-6/7 都还没上线，可以从一开始就用哈希承诺代替 KZG，免去以后再迁移。
  - **承诺**：每个数据段用 AIP-8 的 BLAKE3 段根，外加两个随机组合向量的 32 字节摘要，每段 64 字节上链（现在是 48 字节）。
  - **一致性**：由持有记录的一方检查（AIP-7 保管者、一期副本、重建者）：Merkle 路径、行编码、两个随机组合。检查失败就是欺诈证明，在网络上广播并可上链，使 blob 变成 `Dropped` 或 `Demoted`。这取代了 6 KiB 清单和 `extend_commitments` 的检查。
  - **样本**：16 个连续 chunk 加 Merkle 路径，1,184 字节（现在 568），只检查成员关系。
  - **去掉 FK20 和证明集**：写入者每段从 2,052 核秒降到约 12 核秒；保管者只存记录本身，检查从 0.36 秒变成 47 ms；重建不再需要重算证明。
- **代价**：每节点抽样带宽约翻倍（每段 86.7 KiB）；欺诈证明约 1 MiB；新增"欺诈证明须在待定期内送达"的网络假设；只在对手手里的不一致记录无法被诚实节点重新提供（可修复性较弱）。
- **需要你决定**：
  - D1：两期都采用哈希承诺；
  - D2：用两个组合；
  - D3：链上欺诈证明先用整条记录（约 1 MiB），列欺诈证明以后再加；
  - D4：`y` 只把摘要放上链，向量本身放在 DSN 的段清单里；
  - D5：数据 piece 的 KZG 字段暂时置零，不改 piece 格式。
- **连带修改**：
  - AIP-3 数据槽的 PoS 种子改为绑定记录根；
  - AIP-10 不再需要把数据槽排除在外；
  - AIP-8 关于数据段的开放问题得到回答；
  - AIP-4 需要单独修订（一期目前依赖它的 KZG 见证加密挑战）；
  - PoC-1、2、4 的相关测量要重做。
- **之后仍待办**：外部审阅安全论证；测量链上欺诈证明的 Wasm 成本；列欺诈证明；在测试网上测欺诈证明的传播。
