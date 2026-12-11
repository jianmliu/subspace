# AIP-8: Hash Commitments to Archived History, Ahead of Quantum Attacks

| | |
|---|---|
| **AIP** | 8 (draft number) |
| **Title** | Hash commitments to archived history, ahead of quantum attacks |
| **Author** | Jianming Liu |
| **Status** | Draft. Sections 1–3 built and tested on a development chain; Section 2's two rules, Section 4 (tripwire) and record-root lists not built; implementation paused 2026-12-08 ([status](./pq-analysis/README.md#0-where-things-stand)) |
| **Category** | Consensus, archiving |
| **Requires** | — |
| **Created** | 2026-12-07 |
| **Research and data** | [`pq-analysis/`](./pq-analysis/) (threat analysis, measurements), `crates/subspace-archiving/src/hash_commitments.rs` |

## Abstract

Archived history is committed with KZG on BLS12-381, and the proof of archival storage (PoAS) checks farmers' chunks against those commitments. A quantum computer can compute the KZG setup's secret from its public parameters and then open any commitment to any value, so PoAS would stop proving that farmers store history. Commitments to history are made once and relied on for as long as the data is kept, and a commitment added after KZG is broken can no longer be checked against the data that was committed.

AIP-8 adds a BLAKE3 Merkle commitment next to every KZG commitment of block history, now, while KZG is sound:

- every segment archived from an activation point carries a **segment root** in its header, derived by every node's archiver like the KZG segment commitment;
- the roots of all segments archived before that point are **recomputed independently by several archival operators from KZG-checked pieces** and recorded on chain by one runtime upgrade.

Nothing changes for farmers or for PoAS today: solutions keep their KZG openings. A later AIP can switch PoAS to Merkle proofs (832 bytes, verified in 3.3 µs) without re-archiving or re-plotting history.

## Motivation

- **Shor's algorithm breaks every elliptic-curve scheme**, BN254 and BLS12-381 included ([`pq-analysis`](./pq-analysis/README.md), section 1). Signatures can be replaced when the threat is near: keys rotate, and finalized history is protected by hash links and, against rewriting, by sequential proof of time today and by Bitcoin timestamps once AIP-2 replaces proof of time (a history built after the fact cannot be timely, AIP-2 Section 6), not by signatures.
- **Commitments to history cannot be replaced late.** Once the KZG secret is computable, a new commitment to old history can only be checked against pieces that are themselves checked against KZG, which no longer means anything. The hash commitments must exist before that, and the earlier they exist, the less history needs the one-time recomputation.
- **It is cheap now.** Mainnet history is about 1,500 segments (`history_size` up to 1,477 in solutions at block 10.7 million, [`aip-6-analysis/solution_history`](./aip-6-analysis/solution_history/)). Recomputing its roots takes about 35 core-hours (Costs). Every segment of history added before activation adds to that.

## Specification

### 1. Hash commitments

As built in `subspace_archiving::hash_commitments`:

- **Record root.** The root of a binary BLAKE3 Merkle tree whose `2^16` leaves are the record's erasure-coded chunks in s-bucket order, source and parity interleaved (the chunks a farmer is audited on). Leaf `H("pq-dual/chunk" ‖ chunk)`.
- **Segment root.** The root of a binary BLAKE3 Merkle tree whose 256 leaves are the segment's record roots in piece order. Leaf `H("pq-dual/record" ‖ record_root)`.
- **Inner nodes** `H("pq-dual/node" ‖ left ‖ right)`. Domain separation keeps a leaf from being taken for an inner node.

### 2. Segment headers from activation

- A runtime upgrade sets an activation: a segment index stored in runtime state. Before archiving each block, the archiver reads it from that block's state. A segment gets a V1 header if its index is at least the activation **and** the activation is in the state of the block that completes it, so every node derives the same headers. The first V1 segment is the **cutover segment** `S_c`. The runtime records it from the first V1 header it stores. `S_c` can be later than the activation value, for a segment whose data was already in earlier blocks; the legacy range is `0 … S_c − 1` with `S_c` read from the chain.
- From `S_c` on, the archiver emits `SegmentHeader::V1 { segment_index, segment_commitment, segment_root, prev_segment_header_hash, last_archived_block }`. `prev_segment_header_hash` links V1 headers to V0 headers as today.
- `store_segment_headers` stores `segment_root` in a new map `SegmentRoot: SegmentIndex → Blake3Hash`, next to `SegmentCommitment`. Nodes check it as they check the segment commitment: the block's inherent must match the header their own archiver derived.
- **Reading the activation.** A node reads the activation through a runtime API. A runtime that does not have the method (before the upgrade) means no activation, and the segment is V0. Any other failure to read it MUST NOT be taken as "no activation": the node stops archiving that block and retries. Otherwise it would derive a V0 header where other nodes derive V1, and then reject every block that carries the V1 header.
- **Headers obtained before archiving.** A node that syncs from the DSN stores the segment headers it downloads before its own archiver reaches those segments. When its archiver later produces a header for a segment whose header is already stored, the node MUST compare the two. If they differ, it stops and reports the difference rather than keeping either. This applies to V0 headers as well. It makes every node that syncs from the DSN an independent check of the segment roots, as nodes that sync block by block already are.
- **Record roots.** Every node that archives a segment keeps its 256 record roots (8 KiB) and serves them on request, keyed by segment index (a new DSN request protocol). A receiver checks them against `SegmentRoot`. Farmers fetch the lists of the segments in their sectors when they need them; nothing is added to pieces or to sectors.

### 3. Existing history: independent recomputation and one runtime upgrade

After `S_c` is archived and final:

1. **Recompute.** At least `N_r` = 3 independent parties (archival operators of different organizations) each fetch every piece of segments `0 … S_c − 1`, check each with `is_piece_valid` against the segment commitment stored on chain, compute every record root and segment root, and publish:
   - the list of segment roots (32 bytes each),
   - the digest `D = BLAKE3("pq-dual/legacy" ‖ S_c ‖ roots)`,
   - the record-root lists (8 KiB per segment),
   - a statement signed with a key that identifies the party.

   A piece that fails `is_piece_valid` stops the recomputation and is reported; it means the piece source is wrong, not history, and the piece is fetched elsewhere.
2. **Compare.** The upgrade is proposed only if every published `D` is equal.
3. **Record.** A runtime upgrade writes the `S_c` roots into `SegmentRoot` for segments `0 … S_c − 1` (one storage migration, 32 bytes per segment, 48 KB at 1,500 segments) and stores `D` and `S_c`.
4. **Re-verify.** Anyone holding history can repeat step 1 at any time. While KZG is sound, a wrong root is shown by one piece: its valid KZG check and a record root that differs from the record-root list.

Steps 1–3 must be completed while KZG is considered sound. The upgrade records the date of the recomputation.

### 4. KZG tripwire and the expected end of KZG-based PoAS

AIP-8 also states now how KZG-based PoAS ends, so that farmers, nodes and wallets can prepare for it. The design follows the Tripwire of the Bitcoin cryptography-upgrade design ([Delving Bitcoin, 2026-12-07](https://delvingbitcoin.org/t/design-for-a-bitcoin-cryptography-upgrade/3338)), applied to KZG.

- **Tripwire commitment.** `C_trip = hash_to_G1("aip8/kzg-tripwire/v1")` on BLS12-381, with the hash-to-curve of RFC 9380. Nobody knows a polynomial committed to by `C_trip`. Producing a valid opening of it requires the setup's secret `τ` (or an equivalent break of the KZG assumptions), and computing `τ` from the published SRS is exactly what a quantum computer, or a classical break of the discrete logarithm in BLS12-381, would allow.
- **Claim.** `claim_kzg_tripwire(index, witness)`, a signed call. It succeeds if `kzg.verify(C_trip, 2^16, index, y, witness)` holds for `y = hash_to_scalar("aip8/kzg-tripwire/claim" ‖ claimant account)`. Binding `y` to the claimant keeps an observer from copying a claim seen in the transaction pool. The first valid claim is paid a bounty held by the runtime (amount set by governance), and the runtime records `KzgTripped = block number`.
- **What follows a trip, fixed now:**
  - `set_legacy_segment_roots` is refused from then on: legacy roots recorded after KZG is broken could not be checked against the data.
  - KZG-based PoAS is expected to end: [AIP-10](./aip-10-merkle-poas-draft.md) replaces the chunk and record witnesses in solutions with the 832-byte Merkle proof against `SegmentRoot` (Section 1). AIP-10 proposes to do so ahead of any trip; if it has not, a trip triggers it. It activates by governance, or `T_trip` blocks after a trip (proposed: one era). Until then a trip is a signal, not a rule change.
  - New writes that rest on KZG (AIP-6 data segments, AIP-7 samples, AIP-4 and AIP-5 witness encryption) are expected to be paused by their own AIPs.
- **Preparation now.** Because KZG-based PoAS is expected to end, archiving nodes keep the record-root lists (Section 2), and farmers SHOULD be able to fetch the lists of the segments in their sectors. Any segment without a recorded `SegmentRoot` (before the legacy upgrade) cannot be proven by Merkle proofs.
- **The tripwire is not a defense.** An attacker who can open `C_trip` can also keep quiet. The tripwire only gives a breaker who is willing to report it an unambiguous, verifiable way to do so, and it fixes in advance what happens then. It also answers the demand for proof before an emergency change: a trip is such a proof.

### 5. What is not changed

- Pieces, sectors, plotting, auditing, and solutions. PoAS still verifies KZG openings.
- Data segments (AIP-3, AIP-6): their commitments come from writers, not archivers. Their hash roots belong with the writer's commitment manifest, checked by custodians and farmers who hold the rows; not specified here.
- Signatures and keys: [AIP-9](./aip-9-pq-backup-keys-draft.md) (backup keys registered now, a tripwire on sr25519). The other elliptic-curve schemes of the AIP series: [`pq-analysis`](./pq-analysis/README.md), section 3.

## Rationale

- **Both commitments, not a replacement.** Removing KZG now would lose the homomorphic erasure-coded commitments that archiving, AIP-6 and AIP-7 rely on, and would enlarge every solution for a threat that is not yet here. Keeping both costs 32 bytes per segment header and a few seconds per segment.
- **Leaves are the s-bucket chunks.** Those are what a farmer is audited on and can prove from its plot. A tree over the source chunks only would need the erasure coding in the proof.
- **Record roots outside pieces.** The pieces and sector layouts stay unchanged. A farmer can recompute its own record's root from the record it holds and its path from the segment's 8 KiB list. Putting the 288 bytes (record root and path) in every piece would change the DSN and plotting formats for no gain today.
- **A tripwire rather than a date.** No estimate of when KZG can be broken is reliable enough to schedule the end of KZG-based PoAS. A verifiable trip, or a governance decision, is a trigger that does not depend on such an estimate. Binding the claimed value to the claimant's account follows from the bounty being paid on chain.
- **Recomputation by several parties, recorded by an upgrade.** History up to `S_c` is fixed and public, so its roots are a deterministic function of it that anyone can recompute. An upgrade carrying a digest that several independent parties derived is simpler than an on-chain fraud-proof game, whose runtime cost for checking a 1 MiB piece by KZG was not measured. A wrong root can be shown and corrected while KZG is sound.

## Backward compatibility

- **Runtime upgrade 1:** `SegmentHeader::V1`, the `SegmentRoot` map, the activation block, and the KZG tripwire (`claim_kzg_tripwire`, `KzgTripped`, the bounty). Nodes must upgrade before the activation block: an old node derives V0 headers and rejects blocks carrying V1 headers.
- **Client:** the archiver computes roots; the record-root request protocol.
- **Runtime upgrade 2:** the migration that records the legacy roots.
- Farmers, plots and solutions are unchanged.

## Security considerations

- **Before quantum attacks**, AIP-8 changes no security property: PoAS still rests on KZG. The segment root is derived deterministically, so a block with a wrong one is rejected like a block with a wrong segment commitment.
- **Wrong legacy roots.** If all recomputing parties published the same wrong roots, the upgrade would record them. While KZG is sound, anyone with history can show it with one piece, and a further upgrade corrects it. After KZG is broken, the recorded roots can no longer be challenged, so the recomputation must be repeated by independent parties well before then.
- **Hash security.** BLAKE3 gives about 128-bit security against quantum preimage search (Grover) and 128-bit collision resistance.
- **Nodes that do not derive what they store.** Without the comparison in Section 2 (*Headers obtained before archiving*), a node that synced from the DSN would hold whatever segment headers its peers served, and its own archiver's headers would be dropped. A wrong root served that way would not be caught by that node. It would still be caught by every node that archives the same blocks itself, since block import checks a block's headers against the node's own archiver. The comparison closes the gap at the cost of nothing but the check.
- **Tripwire claims.** Verifying a claim costs one KZG verification, so spam costs the claimant a transaction fee each. A claim cannot be stolen from the transaction pool, because the opened value is bound to the claimant's account. A patient attacker will not claim; the tripwire bounds nothing about such an attacker.
- **Missing record-root lists.** Lists are derivable from pieces and checked against `SegmentRoot`, so a node serving a wrong list is detected, and a lost list can be recomputed from the segment's pieces.

## Costs

Measured on a 4-core cloud VM ([`pq-analysis/dual_commitment_measurements.md`](./pq-analysis/dual_commitment_measurements.md)):

| Item | Cost |
|---|---|
| Archiving a segment | + 2.6 s on 4 threads (+16%), + 9.9 s on one thread (+21%) |
| Segment header | + 32 bytes |
| Runtime state | + 32 bytes per segment (`SegmentRoot`), 48 KB for today's 1,500 segments |
| Record-root lists | 8 KiB per segment, kept by archiving nodes: 12 MiB for 1,500 segments |
| Legacy recomputation, per party | per segment: 256 piece checks at 0.29 s and 256 record trees at 0.04 s, about 84 core-s; about 35 core-hours for 1,500 segments, and reading about 375 GiB of pieces |
| KZG tripwire | one KZG verification per claim; one stored value; the bounty |
| Later Merkle PoAS (not in this AIP) | 832-byte storage proof instead of 176 bytes; verification 3.3 µs instead of 1.7 ms; farmer proving about 0.5 s instead of 0.8 s |

## Reference implementation (plan)

1. **Built:** `subspace_archiving::hash_commitments` (trees, roots, paths, the 832-byte proof and its check, unit tests) and the measurement example `pq_dual_commitment`.
2. **Built:** `SegmentHeader::V1`; `Archiver::set_segment_roots_from`; the node reads `SubspaceApi::segment_roots_from` at each archived block. Not built: keeping and serving record-root lists.
3. **Built (with root calls in place of the two upgrades):** `SegmentRootsFrom`, `SegmentRootsCutover`, `SegmentRoot`, `LegacySegmentRootsDigest`, V1 handling in `store_segment_headers`, `set_segment_roots_from`, `set_legacy_segment_roots` (exactly `S_c` roots that hash to the agreed digest, once).
4. `subspace-networking`: request protocol for record-root lists.
4a. Not built: the two rules of Section 2 found on the development chain. Archiving stops and retries when reading the activation fails for a reason other than a missing method, and a derived header is compared with an already-stored one.
5. **Built:** the recomputation tool `history-roots` (`crates/subspace-history-roots`): fetches pieces from the DSN (piece caches, farmers' plots, or both), checks each with `is_piece_valid` against the segment commitments the node reports, writes the roots, lists and digest, and re-checks an output offline. On a development chain two runs agreed on the digest of segments 0–3, and segment 0 read from a farmer's plot gave the same root ([`pq-analysis/devchain_recompute`](./pq-analysis/devchain_recompute/)); about 40 s per segment on 4 cores.
6. **Done** on a development chain ([`pq-analysis/devchain_v1`](./pq-analysis/devchain_v1/)):
   - activation at block 105 gave V0 segments 0–2 and V1 segments 3–5, with cutover 3;
   - the V1 roots equal roots recomputed from KZG-checked DSN pieces;
   - two legacy recomputations agreed, and the runtime refused a short list and recorded the full one;
   - a second node synced past it all;
   - re-archiving every block from genesis reproduced all six headers byte for byte.
7. Not built: the KZG tripwire (Section 4).

## Open questions

1. `N_r` and who the recomputing parties are.
2. The activation date relative to the other planned upgrades.
3. Hash roots for data segments (AIP-3, AIP-6), from the writer's manifest. **Answered:** data segments are born with AIP-8 segment roots, carried in `add_segments` (AIP-6 revision of 2026-12-08); they need no recomputation and no legacy record.
4. The proof-of-space tables under quantum search, which a Merkle PoAS would still rely on ([`pq-analysis`](./pq-analysis/README.md), open question 1).
5. **One hash or two.** Every hash commitment here uses BLAKE3, and proof-of-time uses AES. A break of BLAKE3 would then affect both the hash roots and everything else hashed with it. A Merkle PoAS could use SHA-256 roots instead, or both. Replies to the Bitcoin design raised the same question about resting everything on SHA-256.
6. The tripwire bounty: its size, its funding, and `T_trip`.

## 中文摘要

- **问题**：归档历史用 BLS12-381 上的 KZG 承诺，PoAS 也按它校验农民的 chunk。量子计算机能从公开参数算出 KZG 的秘密，从而把任何承诺打开成任意内容，PoAS 就不再证明农民存了历史。历史承诺只做一次、要一直有效，KZG 被破解后再补的承诺无法对照当初被承诺的数据检查，所以必须现在补。
- **做法**：在每个 KZG 承诺旁加一个 BLAKE3 Merkle 承诺。记录根是对记录 `2^16` 个纠删码 chunk（按 s-bucket 顺序）建的树根，段根是对 256 个记录根建的树根，叶子和内部节点分域。
  - 激活之后归档的段：段头升级为 V1，带 32 字节段根，由每个节点的归档器推导，与 KZG 段承诺一样由共识检查；每个段的 256 个记录根（8 KiB）由归档节点保存并按需提供。
  - 激活之前的历史：至少 3 个独立的归档运营者各自取回全部 piece，用 `is_piece_valid` 对照链上段承诺逐个校验，重算记录根和段根并公布摘要；摘要全部一致才提出运行时升级，把这些段根写入链上状态。之后任何持有历史的人都能复核，KZG 仍安全时一个 piece 就能证明某个根算错了。
- **不变的**：piece、扇区、绘图、审计和解都不变，PoAS 仍用 KZG。以后另一个 AIP 可以把 PoAS 换成 832 字节的 Merkle 证明，不必重新归档或重新绘图。
- **重算工具**：已实现 `history-roots`，并在开发链上跑通：两次独立运行对段 0–3 得到相同的摘要，从农民绘图读出的段 0 段根也一致；每段约 40 秒（4 核）。
- **段头 V1 与中途激活**：已实现并在开发链上测试。在第 105 块激活后，段 0–2 为 V0、段 3–5 为 V1、切换点为 3；V1 的根与独立重算一致；旧段的根经两次重算一致后写入链上；从创世块重新归档全部区块，6 个段头逐字节相同。激活值只是下限，切换点以链上第一个 V1 段头为准。
- **成本**：每段归档多 2.6 秒（4 线程，+16%）；段头多 32 字节；链上状态每段 32 字节（现在约 1,500 段，48 KB）；重算现有历史每方约 35 核时，读约 375 GiB 的 piece。
- **KZG 绊线**（参考比特币的密码升级设计）：用 RFC 9380 的哈希到曲线生成一个没人知道多项式的承诺 `C_trip`，谁能给出它的有效 opening（打开值与领取者账户绑定，防止抢跑），谁就领走运行时里的赏金，链上记下 `KzgTripped`。触发后：不再接受旧段根的写入；KZG 版 PoAS 预定结束，由后续 AIP 改用对 `SegmentRoot` 的 832 字节 Merkle 证明，经治理或触发后 `T_trip` 块（建议一个 era）生效；依赖 KZG 的新写入由各自的 AIP 暂停。绊线不是防御，耐心的攻击者可以不碰它；它的作用是给愿意公开的破解者一个可验证的报告方式，并事先写明后果。
- **两条补充规则**（来自开发链测试）：读取激活值时，只有"运行时没有这个方法"才算未激活，其他读取失败须停止归档该区块并重试，不能当作 V0；从 DSN 同步的节点在归档器推出已存过的段头时，须与已存的比对，不一致就停止并报告（V0 段头同样适用），这样每个同步节点都独立检查段根。
- **待定**：重算方的数量和人选；激活时间；数据段的哈希根；PoS 表在量子搜索下是否安全；只用 BLAKE3 还是换成或加上 SHA-256；绊线赏金的金额、来源和 `T_trip`。
