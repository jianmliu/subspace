# Post-quantum analysis, and dual commitments to history as the first step

**Status:** analysis and status of the post-quantum work, 2026-12-08. **Implementation is paused** after the steps listed in section 0; the rest is specified in [AIP-8](../aip-8-pq-history-commitments-draft.md), [AIP-9](../aip-9-pq-backup-keys-draft.md) and [AIP-10](../aip-10-merkle-poas-draft.md).

## 0. Where things stand

| Item | State | Where |
|---|---|---|
| Hash commitments to history: record and segment roots, Merkle proofs | **built**, measured | `crates/subspace-archiving/src/hash_commitments.rs`; [`dual_commitment_measurements.md`](./dual_commitment_measurements.md) |
| `SegmentHeader::V1`; activation from runtime state; the pallet's roots, cutover and legacy-root calls | **built**, tested on a development chain (mid-chain activation, legacy roots recorded, re-archiving reproduced every header) | `subspace-core-primitives`, `subspace-archiving`, `sc-consensus-subspace`, `pallet-subspace`; [`devchain_v1/`](./devchain_v1/) |
| Recomputation tool `history-roots` (recompute, check, activate, record-legacy, chain-roots, rearchive) | **built**, run on two development chains | `crates/subspace-history-roots`; [`devchain_recompute/`](./devchain_recompute/), [`devchain_v1/`](./devchain_v1/) |
| AIP-8 rules: reading the activation; comparing headers obtained before archiving | specified, **not built** | AIP-8, Section 2 |
| KZG tripwire and the expected end of KZG-based PoAS | specified, **not built** | AIP-8, Section 4 |
| Record-root lists kept and served by nodes | specified, **not built** | AIP-8, Section 2 |
| Post-quantum backup keys, sr25519 tripwire, emergency mode | specified, **not built** | AIP-9 |
| Merkle-based PoAS, switched ahead of a threat | specified, **not built** (the proof itself is built) | [AIP-10](../aip-10-merkle-poas-draft.md) |
| Post-quantum signatures in consensus beyond AIP-9 | not specified (later AIPs) | section 3 |
| Hash-based data availability for AIP-3/6/7 | **specified** (AIP-6, AIP-7, AIP-3 §6, AIP-10 §2 revised 2026-12-08): BLAKE3 segment roots from the writer, consistency checked by record holders with two random combinations, fraud proofs. Benchmarked, **not built** in the node | [`hash_da/`](./hash_da/), [`aip-6-7-revision-proposal.md`](./hash_da/aip-6-7-revision-proposal.md) |

**Decisions still open:**
- who recomputes the legacy roots, and how many parties;
- when to activate;
- the tripwire bounties and `T_trip`;
- accounts without a backup in emergency mode;
- BLAKE3, SHA-256 or both for the roots.

**All CI checks pass** on main at `85d7c7c53` (the `SegmentHeader::V1` code included).

## Summary

- A quantum computer running Shor's algorithm solves the discrete logarithm in any finite abelian group. Every elliptic-curve scheme Autonomys and the AIP series use is therefore breakable: the Schnorrkel (sr25519) keys of farmers and accounts, the KZG commitments on BLS12-381 that the proof of archival storage (PoAS) checks, and the pairing-based schemes of AIP-2 (drand), AIP-4, AIP-5 and AIP-7. BN254 is no exception and is already weaker classically (about 100 bits after the tower number field sieve, against about 117–120 for BLS12-381).
- Hash functions and AES survive, with Grover halving their security bits at most. Proof of time (sequential AES), the BLAKE3 hash chains of blocks and segment headers, and the Chia-style proof-of-space tables stay.
- The most valuable fix is the cheapest one now and impossible later: **commit to history with a hash as well as with KZG.** Once the KZG setup's secret can be computed, anyone can open any past segment commitment to anything, and the PoAS stops proving that a farmer stores history. A BLAKE3 Merkle root added today keeps every record verifiable after that, so the PoAS can switch to Merkle proofs without re-archiving or re-plotting.
- Measured (4 threads): computing the hash roots adds **2.6 s per segment (16% of archiving; 21% on one thread)**, and a segment header **32 bytes**. Pieces are unchanged: archiving nodes keep each segment's 256 record roots (8 KiB), and a farmer derives its proof path from them (AIP-8). A storage proof in a solution grows from 176 to **832 bytes**, but verifies in **3.3 µs instead of 1.7 ms**, and a farmer proves a winning chunk in about 0.5 s instead of about 0.8 s.

## 1. What breaks

| Component | Today | Under a quantum attacker | Must it stay secure for good? |
|---|---|---|---|
| Proof of time | AES-128 iterated sequentially | **Stays** until AIP-2 replaces it. No quantum speed-up of a sequential chain is known | – |
| Block and segment-header chains | BLAKE3 hash links | **Stay** (Grover: about 128-bit preimage resistance) | yes, and they do |
| Proof of space | Chia-style tables (k = 20) per sector | **Probably stays**; whether quantum search makes recomputing a table cheaper than storing it has not been analysed | – |
| PoAS: chunk in record, record in segment | KZG openings on BLS12-381 | **Breaks.** The SRS publishes `g^τ^i`; Shor gives `τ`, and with it an opening of any commitment to any value. Farmers could then prove chunks they do not hold, and PoAS reduces to proof of space | **yes**: history is committed once and audited forever |
| Erasure-coded commitments (`extend_commitments`) | KZG homomorphism | Breaks with KZG. AIP-6 data segments no longer use them (revision of 2026-12-08) | yes, for history |
| Farmer and account keys | sr25519 | **Breaks.** Public keys are on chain (SS58 addresses are the public key), so funds are exposed as soon as an attack exists. A forger can also sign two blocks with an honest farmer's solution and have the farmer punished for equivocation | no, keys can rotate |
| Network identities, AIP-7 reconstructor announcements | ed25519 (libp2p), farmer keys | Break | no |
| AIP-2 beacon | drand BLS threshold signatures | Break: the group's secret follows from its public key, so future beacon values can be computed. AIP-2's Bitcoin anchoring bounds the look-ahead to about four hours, as for colluding signers | no |
| AIP-4 retrieval challenges, AIP-5 slashing | KZG witness encryption, Groth16 / Praxis on BN254 | Break; ciphertexts stored in public can be decrypted later ("harvest now, decrypt later") | **yes** for anything stored |
| AIP-7 samples | BLAKE3 Merkle paths since the revision of 2026-12-08 (KZG multi-proofs before) | Stay | – |

Two things follow. First, consensus does not rest on signatures for its past: finalized history is protected by hash links, and rewriting a long stretch of it needs proof of time recomputed sequentially today, and once AIP-2 replaces proof of time, eras timestamped on Bitcoin in time, which no computation after the fact can produce (AIP-2 Section 6). Second, the long-lived weak point is the KZG commitments to history, because those must bind for as long as the data is kept, and they cannot be replaced after the fact without trusting whoever recomputes them.

## 2. Dual commitments to history (built)

### Format

- **Record root.** The root of a binary BLAKE3 Merkle tree over the record's `2^16` erasure-coded chunks in s-bucket order (source and parity interleaved, exactly the chunks a farmer is audited on). Depth 16.
- **Segment root.** The root of a binary BLAKE3 Merkle tree over the segment's 256 record roots in piece order. Depth 8.
- **Domain separation.** Leaves are `H("pq-dual/chunk" ‖ chunk)` and `H("pq-dual/record" ‖ record_root)`, inner nodes `H("pq-dual/node" ‖ left ‖ right)`.
- **Where they go.**
  - Segment header: `segment_root` (32 bytes), next to `segment_commitment`. Every node's archiver derives segment headers, so the root is checked by consensus exactly as the KZG commitment is.
  - Record roots: kept by archiving nodes, 8 KiB per segment (AIP-8 decision). A farmer recomputes its record's root from the record it holds and its 8-level path (256 bytes) from the segment's list; pieces and sectors are unchanged. Carrying the root and path in every piece (288 bytes) was the alternative measured below.
- **Post-quantum storage proof.** The audited chunk, its 16-level path to the record root, the record root, and its 8-level path to the segment root: 832 bytes. Verification is 26 BLAKE3 calls.

A Merkle root does not prove that the chunks form a valid erasure code; it does not need to here, because the archiver that computes it is deterministic and every node runs it. (For writer-computed data segments it does matter; see section 5.)

### Measurements

`cargo run --release -p subspace-archiving --features parallel --example pq_dual_commitment` (4-core cloud VM, load average below 2; one segment from 140 MiB of random data; three runs with 4 threads, one with `RAYON_NUM_THREADS=1`):

| Item | KZG (today) | Hash (dual) |
|---|---|---|
| Archiving one segment | 15.4–15.8 s (47.6 s on one thread) | + 2.55–2.56 s (+16%) for record roots, segment root and paths (+9.9 s, +21%, on one thread) |
| One record tree, one thread | – | 38–42 ms (row extension to `2^16` chunks and `2^17` BLAKE3 calls) |
| Per-piece data | 96 B (record commitment and witness) | + 288 B (+0.027% of a piece) if carried in pieces; AIP-8 keeps them out of pieces |
| Segment header | 48 B | + 32 B |
| Farmer proving a winning chunk (record recovered from half its chunks) | 763–828 ms (recover polynomial, create witness) | 504–544 ms (recover chunks, rebuild record tree, take path) |
| Storage proof in a solution | 176 B | 832 B |
| Verifying it | 1.70–1.76 ms (two openings) | 0.0032–0.0033 ms (two paths) |
| Checking one archived piece against its segment commitment (`is_piece_valid`) | 287–303 ms, single-threaded (record commitment recomputed) | – |

The extra archiving work is the row extension: the archiver erasure-codes across records, while the extension of each record to its `2^16` s-buckets is done today only by farmers when plotting. At one segment per 124 MiB of history (128 raw records), 2.6 s on 4 threads is small. A solution's 656 extra bytes, at one block and about 9 votes per slot, are about 6.6 KB per slot, about 95 MB a day.

### Before KZG: Subspace committed history with a Merkle tree

From September 2021 to September 2022 the archiver committed each segment with a Merkle tree:
- **Introduced** in commit `398aa2909` (2021-09-08), "Add merkle tree construction, witness generation, pieces creation and production of archived segments".
- **Removed** in commit `9d5231c52` (2022-09-21), "Replace Merkle Tree commitment scheme with KZG during archiving" (merged as PR #829 of `subspace/subspace`).

The last version before the switch (`9d5231c52^`) worked as follows:
- `merkle_light` with BLAKE2b-256 over the 256 records of a segment (128 source, 128 parity: `MERKLE_NUM_LEAVES = 256`).
- The root went into the `RootBlock` (the segment header of that time) as `records_root`, and was stored on chain by segment index (`RecordsRoot`).
- Each 4 KiB piece held its record followed by its 8-level path, the witness: `WITNESS_SIZE` = 8 × 32 = 256 bytes.
- A solution carried the whole encoded piece. The verifier decoded it and checked the record's path against `records_root` (`check_piece`).

AIP-8's segment tree is the same shape: 256 leaves, depth 8, 32-byte hashes. AIP-8 adds two things:
- a record tree, because a record is now 1 MiB and a farmer proves one 32-byte chunk of it rather than a whole piece;
- BLAKE3 in place of BLAKE2b.

The commit gives no reason for the switch. The later design suggests why KZG was chosen:
- constant 48-byte openings for a chunk of a 1 MiB record;
- commitments to the parity records derived from the source commitments (`extend_commitments`);
- proofs that do not grow with the record.

Neither scheme had quantum resistance as a goal at the time. Mainnet was archived with KZG from its genesis, so none of its segments has a Merkle root, and all of them fall in AIP-8's legacy range.

### Existing history

Segments archived before the change have no hash root. Their roots can be computed by anyone holding their pieces, but only while KZG is still sound can the pieces be checked against the committed history. Two ways to commit them, both to be done well before a quantum attack is practical (the first was chosen; specified in [AIP-8](../aip-8-pq-history-commitments-draft.md)). Mainnet history is about 1,500 segments (solutions carry `history_size` up to 1,477 at block 10.7 million), so recomputing it takes about 35 core-hours and reading about 375 GiB of pieces:

1. **Recomputation recorded by a runtime upgrade** (chosen). Archival operators recompute every old segment's root from pieces checked with `is_piece_valid`, compare a digest over all roots, and a runtime upgrade records every root in `SegmentRoot` together with the digest (AIP-8, Section 3). Cost per TiB of history (8,456 segments of 256 pieces), from the single-thread measurements: about 23 core-hours for the hash roots and about 175 core-hours for checking every piece with `is_piece_valid`, about 200 core-hours in all, plus reading 2.06 TiB of pieces. Anyone with the history can re-verify the checkpoint offline. Simple, but it is a trusted step until re-verified.
2. **Optimistic, with fraud proofs.** Old roots are submitted in batches and become final after a challenge window. A challenge is one piece with its valid KZG witness whose recomputed record root differs from the submitted one. This needs a runtime that verifies a KZG piece check and a record tree (cost in Wasm not measured), and it only works while KZG is sound.

### What dual commitments do not do

- They do not change PoAS today: solutions still carry KZG openings. The switch to the 832-byte Merkle proof is a later hard fork, to be made when a credible quantum threat appears; the dual commitments make it possible without re-archiving or re-plotting.
- They do not protect keys, signatures or witness-encryption ciphertexts (section 3).

## 3. Later steps (not built)

| Step | What | Cost (estimates, per slot of 1 block + about 9 votes) |
|---|---|---|
| PoAS switch | Solutions carry the Merkle proof instead of the KZG openings; plotting and auditing unchanged | +6.6 KB per slot (measured sizes) |
| Signatures | Specified in [AIP-9](../aip-9-pq-backup-keys-draft.md): accounts and farmers register a backup key's hash now; after a break they sign with it. Candidate schemes:<br>• SHRINCS, hash-based (SHA-256 only): up to 5,777-byte signatures stateless, 548 bytes stateful, 48-byte keys (sizes from the Bitcoin design, section 4);<br>• SLH-DSA-SHA2-128s: 7,856 bytes;<br>• XMSS: about 2.5 KB, stateful;<br>• ML-DSA-44 (lattice): 2,420 bytes | SHRINCS stateful about 5.5 KB per slot (about 79 MB a day), stateless up to about 58 KB (about 0.8 GB); SLH-DSA about 79 KB (about 1.1 GB); ML-DSA or XMSS about 24 KB (about 0.35 GB) |
| Tripwires | A bounty on a key or commitment nobody holds, whose claim proves a break: KZG in AIP-8 (Section 4), sr25519 in AIP-9 (Section 2). Not a defense; a verifiable trigger fixed in advance | one verification per claim |
| Equivocation | Until signatures move, punishment for equivocation should not rest on two sr25519 signatures alone once forgery is plausible | – |
| Data availability (AIP-6, AIP-7) | **Specified** (revision of 2026-12-08): hash commitments from the writer, consistency checked by record holders, fraud proofs ([`hash_da/`](./hash_da/)) | 64 bytes per segment on chain; samples 1,192 bytes, about 87 KiB per segment per node |
| AIP-2 beacon | A post-quantum beacon, or rely on Bitcoin anchoring and AIP-2's timestamps, which already bound a beacon whose signers are compromised | – |
| AIP-4, AIP-5 | No post-quantum witness encryption of comparable cost is known. Keep the existing rule: WE ciphertexts must not protect data that has to stay secret for long | – |

## 4. Reference: the Bitcoin cryptography-upgrade design

[Delving Bitcoin, "Design for a Bitcoin cryptography upgrade"](https://delvingbitcoin.org/t/design-for-a-bitcoin-cryptography-upgrade/3338), posted 2026-12-07 by AntoineP for a group that includes Pieter Wuille. It was read on 2026-12-08: the post and replies 2–18. The cryptanalysis claim it mentions was not verified here.

**The design.**
- A new segwit output type commits to a Merkle tree of scripts with two leaf versions:
  - a post-quantum leaf, signed with SHRINCS or a hybrid SHRINCS + P-521;
  - an elliptic-curve leaf, signed with P-521, deliberately not secp256k1.
- The expected use is zero or more elliptic-curve leaves and at least one SHRINCS leaf as an emergency backup.
- A **Tripwire**, a P-521 point nobody holds, sets the expectation that elliptic-curve leaves will be disabled by a later soft fork. Wallets must therefore always include a SHRINCS path.
- The post takes no stance on freezing coins with exposed keys.
- Reasons given:
  - SHRINCS rests only on SHA-256;
  - parameters picked "on a compressed timeline" might later be found insecure, so ML-DSA is not chosen now;
  - leaf-level disabling is easier to reason about than opcode-level disabling.

**The main objections in the replies.**
- Leaving out secp256k1 removes an assumption the network already relies on; security should be strictly additive.
- The Tripwire and the hybrid are over-engineered.
- A consensus change should require a proof of the break.
- SHRINCS has had little independent cryptanalysis, and its parameters are outside FIPS 205.
- Resting everything on SHA-256 widens the blast radius of a SHA-256 break.

**What we take from it.**
1. **Tripwires** for KZG (AIP-8, Section 4) and sr25519 (AIP-9, Section 2). Binding the claim to the claimant's account keeps it from being copied out of the transaction pool. A trip is itself the proof of a break that one reply asked for.
2. **Deploy the safe path now, and state now how the unsafe one ends.** AIP-8 states that KZG-based PoAS ends after a trip or by governance. AIP-9 states that sr25519 ends for accounts with a backup.
3. **The scheme is named, not fixed:** AIP-9's `scheme_id`, with SHRINCS first and SLH-DSA as the standardized fallback.
4. **Hash diversity** is an open question (AIP-8, open question 5).

**Where Autonomys differs.**
- Every Autonomys public key is already exposed: addresses are public keys, and farmers' keys are in every solution. So backups must be registered ahead of need and protected by a change delay (AIP-9). Bitcoin's new output type protects only coins moved into it.
- Autonomys can rescue farmers without replotting, because plots depend on the public key's hash, not on the secret key.
- Hybrid signatures are not required. Before a break the backup key is not used at all, so a faulty post-quantum signer never protects funds alone.
- History needs its own fix (AIP-8). Bitcoin's history is protected by proof of work and hashes alone.

## 5. Data segments (AIP-3, AIP-6)

Data segments no longer need a dual root: since the revision of 2026-12-08 they are committed only by AIP-8 segment roots, computed by the writer and carried in `add_segments` with a digest of two random combinations (AIP-6, Section 2). Record holders (AIP-7 custodians, stage-1 replicas, reconstructors) check membership, row encoding and the two combinations; a failing record is a fraud proof of about 1 MiB (AIP-6, Section 5.1a). Data slots use AIP-10's Merkle proof against the data segment's root, and their seed binds the record root (AIP-3, Section 6). The security argument is in [`hash_da/hybrid_security.md`](./hash_da/hybrid_security.md). Specified and benchmarked, not built in the node.

## 6. Open questions

1. The proof-of-space tables under quantum search: is recomputing a k = 20 table on demand cheaper than storing it?
2. ~~Where pieces carry the 288 bytes.~~ Decided in AIP-8: not in pieces; archiving nodes keep and serve each segment's 256 record roots (8 KiB), and farmers derive their paths from them.
3. The checkpoint for existing history: AIP-8 proposes at least 3 independent parties; who they are is open.
4. When to switch PoAS and signatures: this analysis does not estimate when a quantum computer able to break 256-bit elliptic curves will exist. The tripwires of AIP-8 and AIP-9 and governance are the triggers instead.
5. SHRINCS: independent cryptanalysis, its relation to FIPS 205, and its cost in the runtime (not measured).

## 中文摘要

- **现状（2026-12-08，实现暂停）**：
  - **已实现并测试**：历史哈希承诺（记录根、段根、Merkle 证明）、段头 V1 和由运行时状态激活、pallet 的段根与旧段根写入，以及重算工具 `history-roots`。在开发链上测过中途激活、旧段根写入，从创世块重新归档也复现了每个段头。main 上 CI 全部通过。
  - **已写成规则、未实现**：AIP-8 的两条补充规则、KZG 绊线、节点提供记录根列表、AIP-9 全部内容、AIP-10（提前把 PoAS 换成 Merkle 证明）。
  - **已写成规则**：基于哈希的数据可用性（AIP-6/7 于 2026-12-08 修订：写入者给 BLAKE3 段根，持有记录者用两个随机组合检查一致性，不一致就发欺诈证明；已做基准测试，节点中未实现）。
  - **尚未写成规则**：共识中超出 AIP-9 的抗量子签名，留待以后的 AIP。
  - **待决定**：重算方、激活时机、绊线赏金和 `T_trip`、未登记备份账户的处理、段根用 BLAKE3 还是 SHA-256。
- **历史**：2021 年 9 月到 2022 年 9 月，Subspace 的归档器用 Merkle 树承诺历史（`398aa2909` 引入，`9d5231c52` 换成 KZG，PR #829）：用 BLAKE2b-256 对每段 256 条记录建树，根作为 `records_root` 写进当时的段头（`RootBlock`）并存上链；每个 4 KiB 的 piece 带 8 层、256 字节的路径。AIP-8 的段树与它形状相同，只多了记录内的 chunk 树（记录现在是 1 MiB），哈希换成 BLAKE3。主网从创世起就用 KZG，所以全部主网段都要按 AIP-8 补根。

- 量子计算机的 Shor 算法能解任何有限交换群上的离散对数，所以 Autonomys 和这套 AIP 用到的椭圆曲线密码都会被破解：农民和账户的 sr25519 密钥、PoAS 校验的 BLS12-381 KZG 承诺、AIP-2 的 drand、AIP-4/5 的见证加密、AIP-7 的样本证明。BN254 也一样，而且经典安全本来就只有约 100 位。哈希和 AES 不受影响（Grover 至多减半安全位数），所以时间证明、区块和段头的哈希链、PoS 表都能继续用。
- 最该现在就做、以后做不了的一件事：**给历史同时加一层哈希承诺**。KZG 的陷门一旦能算出来，任何人都能把过去的段承诺打开成任意内容，PoAS 就不再证明农民存了历史；现在加上 BLAKE3 Merkle 根，以后 PoAS 可以直接改用 Merkle 证明，不用重新归档或重新绘图。
- 格式：每条记录对其 `2^16` 个纠删码 chunk（按 s-bucket 顺序）建 16 层 Merkle 树得到记录根；每段对 256 个记录根建 8 层树得到段根，写进段头（32 字节）；记录根列表（每段 8 KiB）由归档节点保存，不放进 piece（AIP-8）。抗量子的存储证明为 832 字节：chunk、16 层路径、记录根、8 层路径。
- 实测（4 线程）：每段归档多 2.6 秒（+16%，单线程 +21%）；piece 增大 0.027%；解里的存储证明从 176 字节变成 832 字节，但校验从 1.7 ms 降到 3.3 µs；农民出块时生成证明从约 0.8 秒降到约 0.5 秒。
- 已有历史须趁 KZG 仍安全时补上哈希根：已选定由归档节点独立重算、写进运行时升级（AIP-8）。每 TiB 历史约 200 核时；主网约 1,500 段，约 35 核时。
- 参考比特币的密码升级设计（Delving Bitcoin，2026-12-07）：借鉴了绊线（KZG 见 AIP-8，sr25519 见 AIP-9）、"现在部署安全路径并事先写明旧路径如何结束"、签名方案不定死（首选只依赖 SHA-256 的 SHRINCS）。不同之处：我们的公钥都已暴露，所以要事先登记备份密钥并延迟生效；农民换签名密钥不需要重绘；混合签名不是必需的。
- 之后的步骤（未实现）：PoAS 改用 Merkle 证明（每个 slot 多约 6.6 KB）；签名按 AIP-9 改用备份密钥（SHRINCS 有状态约每天 79 MB，无状态约 0.8 GB；SLH-DSA 约 1.1 GB）；AIP-6/7 的数据可用性已改为基于哈希（规则已写，未实现）；见证加密没有抗量子的替代，继续只用于不需要长期保密的数据。
