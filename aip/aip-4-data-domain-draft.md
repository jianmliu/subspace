# AIP-4: Data Domain, Stake-Secured Off-Chain Storage with CRUD

| | |
|---|---|
| **AIP** | 4 (draft number) |
| **Title** | Data Domain: stake-secured off-chain storage with CRUD |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Domains, storage |
| **Requires** | none to operate; integrates with AIP-3 (retention predicates) and AIP-6 (blob ingestion and availability); BTC bonds are specified separately in AIP-5 |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Sections 6, 7.2, 9.4; `analysis/data_domain/`; retrieval challenge specification |

## Abstract

A **Data Domain** is an Autonomys domain whose state is a control plane for data held off chain by bonded **storage operators**. Data never enters domain blocks. Only commitments, leases, replica assignments, challenges, and settlement do.

It offers a CRUD interface over namespaced keys:
- **Mutable** objects, which their owner may update or delete;
- **Sealed** objects, which change only by a release fixed at creation.

Availability rests on three things:
- replicas on independent, bonded operators;
- retrieval challenges based on KZG witness encryption;
- repair from surviving replicas.

**The value an object may depend on is capped by the slashable bond behind it.** Objects above their cap belong in PoAS. Bonds are in AI3 here. Native BTC bonds, slashed through witness encryption, are a separate proposal, AIP-5, which AIP-4 does not need in order to run. The Data Domain also serves as the interim availability attestation for blobs entering AIP-3 data segments, and as the entry point of data that later migrates into PoAS.

## Motivation

- **Large, write-once, rarely read data does not need PoAS replication from the start.** Examples:
  - generated inventories;
  - archives awaiting use;
  - application data with leases.
  
  PoAS replicates every piece at least 25 times and needs paid replotting to bring new data in. A few independent operators are cheaper and faster to fill: ingestion is bounded by their bandwidth, not by block space or plotting.
- **PoAS data segments need an availability check before they go live** (research proposal Section 7.2). Sampling is the target. A bonded attestation is a workable first stage.
- **Bounded by its stake.** Measured on mainnet on 2026-12-05, all domain operator stake was 45.35 million AI3, about $104,000. A stake-secured store can therefore protect value only up to its slashable stake. AIP-4 makes that bound explicit and enforces it, rather than hiding it.

## Specification

### 1. Domain and roles

- **The domain.** The Data Domain is registered through the existing domains framework. Its runtime holds the object registry, leases, replica assignments, challenges, and settlement. Its block-producing operators are ordinary domain operators.
- **Storage operators** are a separate role registered in the domain. Each has:
  - a **bond** in AI3, slashable for storage duties;
  - a declared **independence profile**: hosting provider, jurisdiction, and beneficial owner;
  - an endpoint for serving data.
  
  One beneficial owner may run several storage operators, but they count as one for independence. Registration is permissionless above a minimum bond.

### 2. Objects and CRUD

- **Keys.** An object is identified by `(namespace, key)`. The namespace is the writing account or an allow-listed source pallet, as in EthStorage's `keccak256(caller, key)`. The registry maps the key to a stable handle and to the object's current version.
- **Two kinds:**
  - **Mutable**: the owner may update (write a new version and repoint the handle; the old version is released) or delete.
  - **Sealed**: immutable. It ends only by a release fixed at creation: `OnRelease` from an allow-listed source or the owner's key, or `AtHeight`, with the semantics of AIP-3 Section 2.
  
  An object declares its kind at creation. Data others rely on must be Sealed.
- **Operations:**

  | Operation | Effect |
  |---|---|
  | Create | lease, record commitments (KZG, in the Subspace record format), declared value at risk, kind, release condition, refund account; replicas assigned (Section 3) |
  | Read | served by operators off chain, each record with its opening; readers check it against the registry's commitments as in Section 4 |
  | Update (Mutable) | new version created and replicated; handle repointed; old version released |
  | Delete / release | lease ends; replicas freed; the object stops being challengeable (`Void` in the challenge specification) |

### 3. Replica assignment and caps

- **Replica count.** At least `r` replicas, with proposed `r = 3`. Each sits on a storage operator with a distinct independence profile.
- **Assignment** is by bond weight, using a random beacon, among operators whose free bond suffices. Assignment by count would reward registering many small operators.
- **Caps follow current per-replica bonds:**

  ```text
  cap(object)  = r · min over its replicas i of bond_reserved(object, i)  /  margin    (margin ≥ 1, proposed 2)
  value_at_risk(object) ≤ cap(object)
  bond_reserved(object, i) ≥ value_at_risk(object) · margin / r    for every replica i ∈ {1 … r}
  Σ over all objects of reserved bond ≤ Σ of all storage-operator bonds
  ```

  A unit of bond backs one object only. Bounding `cap(object)` by `r · min_i` rather than the sum across replicas prevents balanced-lopsided splits where `r − 1` near-minimum-bond operators hold replicas alongside one large-bond operator and destroy the object at trivial slash cost when the large operator fails.
- **Value at risk in another asset.** Value declared in, for example, BTC is converted to AI3 by a governance-set parameter updated periodically. Consensus uses no price oracle.
- **Recomputation.** When an operator's bond changes, only its assigned objects are checked immediately; updates to the global conversion parameter are swept lazily across objects over a bounded cursor window of `K_recomp` blocks so no single domain block exceeds weight limits. An object above its cap must be re-replicated with more bond, or, if it is value-bearing, migrate to PoAS (Section 8).
- **BTC bonds (AIP-5).** A native BTC stake registered under AIP-5 counts as reserved bond once AIP-5's conditions hold. An object whose value at risk is declared in BTC and backed by BTC stake needs no conversion.
- **Example, not a limit.** At 2026-12-05 values, all domain operator stake on mainnet would back about $104,000 in total, and 1 BTC would need 43% of it. Caps grow with bonds and the AI3 price.

### 4. Ingestion

- **Data path.** Data goes from the writer directly to the assigned operators, off chain. The domain records only commitments.
- **Receipts.** Each operator checks the data against the record commitments and submits a signed receipt. The check does not recompute commitments. With each record the writer sends an opening of the record's polynomial at the Fiat–Shamir point of publish answers (Section 5a), `z = HashToFr(tag ‖ com ‖ H(record))`, where `com` is the record's commitment in the registry, never one supplied by the writer. The operator recomputes `z`, evaluates the record at `z` by the barycentric formula, and checks the opening against `com` with two pairings: about 11 ms per 1 MiB record, instead of 0.31 core-seconds to recompute the commitment ([`aip-4-analysis/poc5_fs_ingest`](./aip-4-analysis/poc5_fs_ingest/)). Data that do not match `com` would pass only if `z` were one of at most 2^15 roots of a nonzero polynomial. The operator keeps the 80-byte opening with the record and serves it with every read. The writer pays one more 2^15-point MSM per record (about 0.62 core-seconds per record in total, against 0.31); operators then need about 1.4 cores per Gbit/s of ingestion instead of about 38.
- **Going live.** The object becomes `Live` when all `r` receipts are in and one retrieval challenge per replica has passed (Section 5).
- **Deadline.** Missing receipts after a deadline trigger reassignment. Persistent failure cancels the object and refunds the writer, minus costs.

### 5. Retrieval challenges

- **Protocol:** retrieval challenges follow `aigg:storage:kzg-we-challenge:v1`.
  - A challenger encrypts a short key to fresh evaluation points of one record commitment.
  - The replica answers by revealing the key, which is checked with one hash.
  - Pairings are evaluated on chain only in disputes, via precompile / host functions registered in both the domain executor and the consensus fraud-proof verifier (`sp-domains-fraud-proof`) so disputed domain state transitions remain verifiable on the consensus chain.
- **Schedule.**
  - **Protocol challenges by volume, not by object.** In each period `P_c` (proposed: one era), each replica receives `⌈held / G_c⌉` protocol challenges, where `held` is the bytes of `Live` objects it holds and `G_c` is 1 GiB. Each challenge picks an object weighted by size, using a random beacon, and then a record uniformly. An object of size `σ` is therefore challenged about `σ / G_c` times per period per replica: objects of 1 GiB or more at least about once per era, a 1 MiB object about once every 1,000 eras.
  - **Why.** Answering a challenge costs the replica an opening of a 1 MiB record at a fresh point, a full 2^15-point MSM: 0.29 core-seconds, measured ([`aip-4-analysis/challenge_costs`](./aip-4-analysis/challenge_costs/)). One core answers about 42,000 challenges per era. Challenging every object every era would tie an operator's cost to its number of objects, not its bytes: 100 TiB held as 1 GiB objects needs about 2.4 cores, as 1 MiB objects about 2,400. By volume, it needs about 2.4 cores per 100 TiB whatever the object sizes.
  - **Small objects that need frequent checks** are checked by their owner or by anyone holding them, through permissionless challenges below. Their fee `f_c` covers the replica's cost. Applications with many small objects can also pack them into larger ones.
  - **One constraint per challenge** (`ℓ` = 1) by default. Each extra constraint costs the replica another 0.29 core-seconds and adds no more than a second challenge would.
  - Anyone holding the data may also challenge, paying a refundable dispute deposit plus a small non-refundable challenge fee `f_c` credited to the challenged operator when it answers correctly (both returned with a slash share if the replica fails), preventing griefing floods against honest operators.
- **Failure.** A failed or unanswered challenge slashes the replica's reserved bond by a fraction `s`, pays the challenger, and starts repair. A replica that fails repeatedly is dropped, and its full reservation is slashed.

### 5a. Publish challenges (read guarantee)

A retrieval challenge proves that a replica holds a record, not that it delivers it. Publish challenges guarantee delivery:

- **Opening.** A reader that has been refused a piece of a `Live` object opens a publish challenge naming the replica and the piece, with a deposit `d_pub`.
- **Answering.** The replica must publish the piece in a Data Domain block within `T_pub`. The runtime checks it against the record commitment without recomputing the commitment, in one transaction: the evaluation point is derived by hashing the commitment and the submitted values (Fiat–Shamir), the replica includes the commitment's opening at that point, and the runtime evaluates the submitted values there by the barycentric formula. The values are fixed by the commitment, so wrong values would pass only if the hashed point were one of at most 2^15 roots of a nonzero polynomial. No state is kept between blocks. Measured: 10.3 ms of native verification (about 50 ms in the Wasm runtime without pairing host functions) and 1 MiB of block space ([`aip-4-analysis/challenge_costs`](./aip-4-analysis/challenge_costs/), [`poc5_step5`](./aip-4-analysis/poc5_step5/)). The opening the replica received at ingestion (Section 4) is a valid answer, so publishing costs it block space but no computation.
- **Block space.** A Data Domain block holds a bounded number of publish answers (three per block with 5 MiB blocks and 75% for normal extrinsics). A replica whose answer is not included retries in the next block. `T_pub` must leave room for the answers due in the same blocks, and the runtime limits the publish challenges open at once to `3 · T_pub / 2` per domain, rejecting further openings until some resolve, so that an answer that is due cannot be crowded out.
- **Outcomes.**
  - If the piece is published in time, the reader's deposit pays for the block space and the reader obtains the piece from the domain. A replica that refuses reads therefore gains nothing and pays for publication.
  - If it is not, the replica's reservation for the object is slashed by `s`, the reader's deposit is returned with a share of the slash, and repair starts, as for a failed retrieval challenge.
- **Normal reads stay off chain** and are paid by readers (research proposal Section 7.5). Publish challenges are a deterrent: a piece is about 1 MiB, so publishing is costly and is meant to be rare.

### 6. Repair and exit

- **Repair** starts at the first missing replica. A replacement is assigned as in Section 3, fetches from survivors (records with their openings, checked as in Section 4; using publish challenges under Section 5a against any survivor that refuses to serve), and submits a receipt and a passed challenge.
- **Repair-time bound.** It is set by the operator's bandwidth for its whole holding, not by one object: an operator holding 100 TiB at 1 Gbit/s needs about 10 days.
- **Exit.** An operator may exit only after replacements hold all its objects. Its bond stays locked until then, plus a challenge period.
- **Why independence matters.** With independent failures at 20% a year and one-day repair, three replicas lose an object with probability about 3.6 × 10^-6 over ten years. A 1% yearly chance of correlated loss raises that to 9.5%, whatever `r` (`analysis/data_domain/`). Independence profiles are therefore enforced at assignment, and misdeclared profiles are slashable when proven.

### 7. Leases and fees

- **Lease.** A lease is prepaid for a duration or until release. It streams per era to the object's operators, in proportion to replicas held and challenges passed. On release, the unearned remainder is refunded.
- **Price.** Operators post per-byte-per-era prices. Assignment considers price among eligible operators, and the writer pays the assigned operators' prices.
- **Challenge fees.** Protocol challenges are funded from a share of lease payments.

### 8. Integration with PoAS

- **Blob availability, interim stage.** For a blob destined for AIP-3 data segments, the Data Domain holds the blob as a Sealed object. While an application value cap does not apply, each attesting replica MUST reserve a protocol availability bond `b_avail` per attested segment until `Recoverable` (or `Dropped` / `Demoted`), so attesting to withheld blobs carries a concrete slashable stake. Once it is `Live` with `r` replicas, the domain sends a consensus-bound attestation naming the data segments. AIP-6's `Pending → Live` transition (stage 1) accepts this attestation until a sampling-based verifier replaces it, without changing the segment format.
- **Migration (Route C).** An object whose value at risk exceeds its cap, or that its source marks as entering use, migrates.
  - Its records are ingested as AIP-3 data segments; the record format is the same, so no re-encoding of commitments is needed.
  - Once the segments are `Recoverable` (per-segment evidence from solutions on their pieces, AIP-6 Section 5.4), the Data Domain replicas may be released. At large live sets this can take months, so replicas are kept that long.
  - The value-bearing stage starts only at `Recoverable`.

### 9. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `r` | 3 | distinct independence profiles |
| `margin` | 2 | per-replica reservation at least `(margin / r) × value_at_risk` |
| `P_c` (challenge period) | one era (2,016 blocks) | |
| `G_c` (protocol challenge volume) | 1 GiB | one protocol challenge per `G_c` held per replica per `P_c`, objects weighted by size |
| `ℓ` (constraints per challenge) | 1 | each costs the replica 0.29 core-seconds |
| `s` (slash fraction per failed challenge) | 10% of the reservation | full reservation on repeated failure; also for unanswered publish challenges |
| `f_c` (permissionless challenge fee) | governance-set, at least the replica's cost of an answer | paid to the challenged replica if it answers; refunded with slash share if it fails |
| `T_pub` (publish deadline) | 100 blocks | |
| `d_pub` (publish challenge deposit) | at least the fee of a publish answer | 1 MiB at the storage fee plus its verification weight (about 50 ms of Wasm without host functions) |
| `b_avail` (stage-1 availability bond per segment) | governance-set | reserved by each attesting replica until `Recoverable` |
| Minimum operator bond | governance-set | |
| Exit lock | until replacements hold all objects, plus `P_c` | |

## Rationale

- **Off chain, stake-secured, and bounded.** A Data Domain is the cheapest way to hold large data quickly. Its security is stake, so the AIP binds the value it may carry to that stake, instead of treating stake as unlimited.
- **Mutable and Sealed.** EthStorage lets an owner overwrite any key. Here, data others rely on must be Sealed, so an owner cannot destroy it. Deletion of Sealed data is fixed at creation, as in AIP-3.
- **Independence over replica count.** Correlated loss dominates replica loss, so independence is declared and enforced. Assignment by bond resists cheap operator registration.
- **Same record format as PoAS.** Migration into data segments and blob attestation then need no conversion.

## Backward compatibility

- **No consensus hard fork is needed to operate the domain,** beyond registering the pairing host functions in `sp-domains-fraud-proof` (a consensus client and runtime upgrade) if on-chain pairing disputes are enabled rather than pure hash-based challenges. The domain itself is registered through the existing domains framework.
- **Hard-fork dependencies:** the consensus-bound attestation used by AIP-6's `Pending → Live` (stage 1), and release messages from consensus-chain sources, belong to AIP-3 and AIP-6.

## Security considerations

- **Value beyond stake.** Prevented by per-replica caps (Section 3). The remaining risk is the conversion parameter lagging a fall in the AI3 price, so the margin should cover the price volatility expected between updates.
- **Correlated loss.** Mitigated by independence profiles. Profiles are self-declared, and only provable misdeclaration is slashable, so a single owner hiding behind several profiles remains a risk.
- **Withholding while answering challenges.** An operator may answer retrieval challenges but refuse reads. Publish challenges (Section 5a) make that refusal costly: the operator must publish the piece on chain or be slashed. What remains open is latency: how fast an object of many GiB can be read under these mechanisms.
- **Ingestion and reads without recomputation.** An operator or reader that accepts a record by its opening (Section 4) is fooled with probability at most `q · 2^15 / r` after `q` hash evaluations, about `q · 2^-240`. The point binds the registry's commitment, so a writer cannot choose a commitment after seeing the point; and it binds the whole record, so a sender cannot change values whose effects at `z` cancel. The opening is a deterministic function of the commitment and the data, so it is the same object as a publish answer. An all-zero record commits to the identity point and opens to it at every point. The publish check, the retrieval challenge's publication check and its disputes must accept the identity there (PoC-5 found and fixed its rejection in all three); only ciphertexts must not be the identity. A retrieval challenge on such a record has a public key, as on any constant record: that is sound, because the record is determined by its commitment and anyone can produce it.
- **Constant records weaken audits in proportion.** A retrieval challenge that lands on a constant record (all zeros included) passes without the data, so one challenge detects a deleted object with probability equal to its share of non-constant records, not 1. Records are cut from the object in order and only the last one is padded, so constant records come only from data that is itself constant, such as zero-filled regions of a disk image. Nothing is lost, since such a record is rebuilt from its commitment alone, but an object made mostly of constant records is audited proportionally less.
- **Bribery to delete.** Deleting costs the replicas' reservations if detected. The recovery bounty of the Durable gate analysis (Section 8.6) can make deletion bribes worthless: a paid deleter does better to keep a copy and wait for the bounty.
- **Concentration.** At 2026-12-05 the largest of the 4 mainnet domain operators held 53% of the stake. A Data Domain needs a broader set of storage operators before it can carry meaningful value.

## Costs

| Item | Cost |
|---|---|
| Domain state | about 310 bytes per object with three replicas (lease, assignments); the record commitments (48 bytes per record, 51 KB for 1 GiB) are in the `create` call, not in state; per challenge: a commitment and a key hash (measured in PoC-5 step 5) |
| On-chain verification | one hash per answered challenge; in disputes 0.85 ms (D1) or 1.3 ms per constraint (D2) natively, about 9 ms and 11 ms per constraint in the Wasm runtime without host functions; a publish answer 10.3 ms natively, about 50 ms in Wasm, plus 1 MiB of block space ([`aip-4-analysis/challenge_costs`](./aip-4-analysis/challenge_costs/), [`poc5_step5`](./aip-4-analysis/poc5_step5/)); benchmarked weights on an Apple M4: D1 7.0 ms, D2 8.2 ms per constraint, a publish answer 31.8 ms ([`poc5_weights`](./aip-4-analysis/poc5_weights/)). Weights MUST be set from Wasm benchmarks unless the pairing host functions are registered |
| Operators | storage and bandwidth for `r` replicas; repair traffic; about 11 ms per ingested record (1 MiB) to check its opening, 12 core-seconds per GiB; 0.29 core-seconds per answered challenge (an opening of a 1 MiB record at a fresh point), so one core answers about 42,000 challenges per era |
| Writers | lease at the assigned operators' prices; challenge share; a commitment and an opening per record (about 0.62 core-seconds per record, 650 per GiB) |
| Readers | about 11 ms per record to check its opening (a verified read of 256 MiB: 3.5 s, against 80 s recomputing commitments, measured in PoC-5) |

## Reference implementation (plan)

A code-level design of a minimal Data Domain for the proof of concept, as a standalone pallet on a development chain, is in [`aip-4-analysis/poc-5-design.md`](./aip-4-analysis/poc-5-design.md).

1. **Data Domain runtime pallets and host functions:**
   - object registry and CRUD;
   - leases;
   - storage-operator registry with bonds and independence profiles;
   - assignment and per-replica caps with cursor-amortized recomputation;
   - challenges (per the challenge specification) and pairing host functions in the domain executor and `sp-domains-fraud-proof`;
   - repair and exit;
   - settlement.
2. **Storage operator software:** ingestion with checks by opening, receipts, serving reads with openings, answering challenges, repair. Built in PoC-5 (`crates/data-domain-operator`, `crates/data-domain-client`), with seven end-to-end scenarios on the pallet in a mock runtime.
3. **Consensus-bound attestation and migration:** together with AIP-3 and AIP-6.
4. **Rollout:** testnet with synthetic objects, failures, correlated failures, and repair, then an audit, then mainnet registration.

## Open questions

1. **Read latency guarantees** for readers (RQ-A4). Who pays for reads is settled (readers, research proposal Section 7.5), and publish challenges guarantee delivery. The time bound for large objects is open.
2. **Proof of independence** beyond self-declaration.
3. **Whether nominators' stake is slashable** for storage duties. (BTC bonds, including delegated BTC, are in AIP-5.)
4. **The conversion parameter's update cadence and margin.**
5. **Who funds and schedules protocol challenges at scale** (RQ-A3).
6. **Recovery bounty parameters** for Data Domain objects.

## References

- Research proposal Sections 6 (Data Domain), 6.5 (RQ-A1, RQ-A2 on mainnet), 7.2 (blob availability), 9.4 (CRUD after EthStorage).
- `aigg:storage:kzg-we-challenge:v1`, draft.
- S. Fleischhacker, M. Hall-Andersen, M. Simkin, extractable witness encryption for KZG commitments [FHS24].
- EthStorage, [storage-contracts-v1](https://github.com/ethstorage/storage-contracts-v1).

---

## 中文摘要

**AIP-4：Data Domain——以质押保障的链下存储，带 CRUD（草案）**

- **是什么**：一个 Autonomys domain，其状态是控制面；数据本身由质押的存储运营者在链下持有，domain 区块里只记录承诺、租约、副本分配、挑战和结算。
- **接口**：按 `(命名空间, key)` 定位对象。对象分两类：Mutable，所有者可以更新或删除；Sealed，不可修改，只能按创建时约定的条件释放（语义与 AIP-3 相同），他人依赖的数据必须用 Sealed。
- **可用性**：
  - 至少 3 个副本，放在彼此独立的运营者上（托管商、法域、实际控制人都不同），按质押加权分配；
  - KZG-WE 取回挑战按数据量而不是按对象调度：每个副本每个 era 按所持数据每 1 GiB 接受一次协议挑战，按大小加权选对象。原因是实测副本应答一次要在新的点打开 1 MiB 记录，约 0.29 核秒，一个核每个 era 约能应答 4.2 万次；若每个对象每个 era 都挑战，成本就取决于对象个数而不是字节数（100 TiB 存成 1 GiB 对象约需 2.4 个核，存成 1 MiB 对象约需 2,400 个核）。需要更频繁检查的小对象由所有者或任何持有者发起无需许可的挑战，挑战费至少覆盖副本的应答成本；默认每次挑战只用一个约束点。外部挑战的挑战费也用于防刷量骚扰，争议时的配对运算通过注册在 domain 执行器与 `sp-domains-fraud-proof` 中的宿主函数完成；失败即罚没并开始修复；
  - 运营者退出前，必须等接替者拿到数据（修复期间若幸存副本拒绝提供数据，可对其发起“公布或罚没”挑战）。
- **单副本均衡上限跟随质押**：对象能承担的价值 ≤ `r × min_i bond_reserved(object, i) ÷ margin`（建议 `margin = 2`，即每个副本至少保留 `value_at_risk × margin / r` 的可罚没质押），防止大质押节点与极小质押节点混配造成低成本串谋毁灭；同一份质押只担保一个对象；其他资产（如 BTC）通过治理定期设定的系数换算成 AI3，全局系数更新按游标分批重算，共识里不使用价格预言机。超出上限的对象，要么增加质押，要么迁入 PoAS。以 2026-12-05 的数值为例，全部质押约可担保 10.4 万美元；上限会随质押和价格增长。
- **与 PoAS 的衔接**：
  - 作为 blob 可用性的一期确认（参与背书的每个副本须按段冻结固定可用性质押 `b_avail` 直至 `Recoverable`），AIP-3 数据段据此按 AIP-6 一期从 Pending 进入 Live；
  - 作为 Route C 的入口，对象需要时迁入数据段，记录格式相同，不必重新计算承诺；达到 Recoverable 后才进入承担价值的阶段。
- **BTC 质押**：用 WE 罚没的原生 BTC 质押单独写成 AIP-5；按 AIP-5 计入的 BTC 质押视同保留质押，以 BTC 计价的对象由 BTC 质押担保时不需要换算。
- **兼容性**：运营这个 domain 本身通过既有 domains 框架注册（启用链上配对争议需在共识端 `sp-domains-fraud-proof` 注册配对宿主函数）；与共识相关的确认消息和释放消息属于 AIP-3 和 AIP-6。
- **摄入和读取不重算承诺**：写入者随每条记录发送它在公布挑战 Fiat–Shamir 点 `z = H(tag ‖ com ‖ H(record))` 上的打开证明（80 字节，`com` 取自注册表）；运营者和读者重算 `z`、用重心公式求值并用两次配对校验，每条 1 MiB 记录约 11 ms，原来重算承诺要 0.31 核秒。出错概率约 `q · 2^-240`。运营者保存打开证明，随读取返回，公布挑战也可直接用它应答。写入者每条记录多一次 MSM（共约 0.62 核秒）；运营者每 Gbit/s 摄入只需约 1.4 核（原约 38 核）；三副本总摄入 CPU 减半。
- **读取保证**：新增“公布或罚没”挑战。读者被拒绝读取时可以发起挑战，运营者必须在期限内把 piece 公布到 domain 区块里，否则按失败挑战罚没；公布的区块空间由读者押金支付，所以拒绝读取的运营者得不到任何好处。评估点由承诺和提交的数据哈希得出（Fiat–Shamir），一笔交易完成校验，不需要跨区块暂存数据；实测原生校验 10.3 ms（Wasm 运行时不用配对 host function 时约 50 ms），占 1 MiB 区块空间。每个 domain 区块能容纳的公布应答有上限（5 MiB 区块、75% 给普通交易时每块 3 个），未被打包的下一块重试；`T_pub` 须为同批到期的应答留出空间，运行时把同时开着的公布挑战限制在每个 domain `3 · T_pub / 2` 个，超出的新挑战先拒绝。押金 `d_pub` 至少覆盖一次公布应答的费用（1 MiB 存储费加验证权重）。争议验证在 Wasm 中约 9–11 ms 每个约束，权重须按 Wasm 数字设定，除非注册配对 host function；每个对象的链上状态约 310 字节（三副本），记录承诺放在 `create` 调用里、不进状态。日常读取仍在链下进行，由读者付费。
- **待定**：大对象的读取延迟上限；如何证明运营者真的彼此独立；提名人的质押是否可罚没；换算系数的更新周期和余量；协议挑战的资金和调度；恢复赏金的参数。
