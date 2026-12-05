# AIP-5: Native BTC Stake for Data Domain Operators, Slashed by Witness Encryption

| | |
|---|---|
| **AIP** | 5 (draft number) |
| **Title** | Native BTC stake for Data Domain operators, slashed by witness encryption |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Domains, staking, Bitcoin |
| **Requires** | AIP-3 (retention predicates), AIP-4 (Data Domain), and practical, verifiable witness encryption. AIP-2 only for the Autonomys slashing path; the Bitcoin path needs no other chain. Optionally, an independent witness-encryption Bitcoin bridge, for confiscation into insurance (Section 6) |
| **Position in the series** | The only AIP that depends on general-purpose witness encryption. The rest of the series does not depend on it (see the [series overview](./aip-series-overview.md)) |
| **Created** | 2026-12-05 |
| **Specification** | `aigg:staking:we-slash-btc:v1`, the general scheme this AIP deploys |
| **Research and data** | WE storage chain research proposal, Sections 5.4.4, 6, 7.2, 7.4; `analysis/data_domain/` |

## Abstract

AIP-4 secures Data Domain objects with slashable bonds, and caps the value an object may carry at the bond behind it. AI3 bonds limit that cap to the AI3 staked. AIP-5 lets a storage operator bond **native BTC** instead. The BTC stays in the operator's own Taproot output on Bitcoin while it is staked. No bridge, wrapped token, or custodian holds it.

The output has two spending paths:
- a **timelock path** that returns the BTC to the operator when the stake term ends;
- a **slashing path** that can only spend to one pre-signed **slashing transaction**, which **burns** the stake by default. Where an independent witness-encryption bridge exists, a deployment MAY instead **confiscate** the stake into it, and the bridge credits it to the Data Domain's **insurance account** on Autonomys (Section 6).

The slashing transaction needs a signature for a key `P_slash` that nobody holds after registration. The signature exists only as **witness-encryption ciphertexts**. They can be decrypted by anyone who proves the statement “the Data Domain slashed this operator in the canonical Autonomys history”. The ciphertexts are stored in AIP-3 data segments, and the stake counts toward caps only once those segments are `Plotted`.

AIP-5 is separate from AIP-4 because it depends on things AIP-4 does not:
- practical, verifiable witness encryption, which makes AIP-5 the series' one bet on general-purpose WE (BitVM-style verification is the fallback);
- AIP-3, which stores the ciphertexts without growing permanent history;
- AIP-2, which makes Autonomys history succinctly verifiable, for the Autonomys slashing path only.

With the optional confiscation, the insurance account pays compensation only when an object is actually lost, and keeps the remainder as insurance. It never pays the slashed operator, nor whoever triggers or submits the slash.

AIP-4 runs without AIP-5.

## Motivation

- **Caps scale with BTC, not with AI3.** A Data Domain object can carry value at risk up to `reserved bond / margin`. Value that is itself in BTC, such as WE ciphertexts guarding a bridge, needs a bond of comparable size. At 2026-12-05 values, all domain stake on mainnet would back about 2.3 BTC. A BTC bond also removes the price-conversion parameter for BTC-denominated value.
- **Native stake keeps the security model of AIP-2.** It needs no committee, oracle, or wrapped asset. Trust stays in Bitcoin, drand, and storage. The one addition is the registration ceremony of Section 4, and verifiable WE makes it an at-least-one-honest assumption.
- **Slashing by WE, not by signature extraction.** Babylon's BTC staking slashes a finality provider whose double signature exposes its key. A storage operator's failure is not a signature. It is a failed retrieval challenge, recorded on Autonomys. Witness encryption turns that on-chain fact into a Bitcoin signature.

## Specification

AIP-5 is a deployment of the general scheme `aigg:staking:we-slash-btc:v1`. The scheme defines the stake output, the slashing transaction, the statement, the ceremony, activation, and the slashing procedure for any source chain. This AIP fixes its profiles for the Data Domain:

| Scheme profile | Data Domain choice |
|---|---|
| Source chain (scheme Section 5.1) | Autonomys consensus under AIP-2: `Valid` checks PoAS solutions, drand signatures, and Bitcoin anchors; `Timely` uses AIP-2 timestamps with `S` = 6 h; `Weight` is the space implied per era |
| Adjudicator and event | the Data Domain runtime; `OperatorDropped(op, stake_id)`, final after the domain challenge period |
| Ciphertext storage (5.2) | AIP-3 data segments with `OnRelease { source: DataDomainStakes, object: stake_id }`; recoverable once `Plotted` |
| Disposition (5.3) | `Burn` by default. `Bridge` optional, where an independent WE bridge exists: a deposit credited to the Data Domain insurance account (Section 6 below) |
| Slashed fraction `f` | 1 |
| Subject | the storage operator; staker = subject in this version |

Sections 1–5 below restate the scheme for this deployment. Where they differ, the scheme governs.

**Two slashing paths.** A stake MAY also be registered under the scheme's Bitcoin profile (scheme Annex A), with its own ciphertexts for the same `tx_slash`:

| | Autonomys path (above) | Bitcoin path (scheme Annex A) |
|---|---|---|
| Obligation | Data Domain assignment | a receipt signed by the operator |
| Event | `OperatorDropped` after repeated failed Data Domain challenges | `m` = 3 challenges on Bitcoin unanswered for `Δ` ≥ 144 blocks within 30 days, or two receipts reserving the same stake slots |
| Depends on | AIP-2 | Bitcoin alone with `Burn`; with `Bridge`, compensation also depends on the bridge |
| False slash costs | `θ` of Autonomys space | mining `Δ + d` blocks at half the checkpoint difficulty, about 234 BTC of revenue per window |
| Covers | every object | objects released by the owner's key or by Bitcoin height |
| Use | routine | escalation by owners who hold receipts |

Routine retrieval challenges stay in the Data Domain. An owner who believes an operator withholds data escalates to Bitcoin with its receipt. If AIP-5 ships before AIP-2, stakes MAY register under the Bitcoin path alone. Both paths together double the ciphertexts per stake.

### 1. Stake output

A stake is a Taproot output of `V` BTC with an unspendable internal key and two script leaves:

```text
timelock leaf:   <T_end> OP_CHECKLOCKTIMEVERIFY OP_DROP <P_op> OP_CHECKSIG
slashing leaf:   <P_op> OP_CHECKSIGVERIFY <P_slash> OP_CHECKSIG
```

- `P_op` is the operator's key. `P_slash` is produced by the ceremony of Section 4.
- `T_end` is an absolute Bitcoin height that ends the stake term. The proposed term is about 6 months.
- **Slashing transaction `tx_slash`.** It spends the stake output by the slashing leaf. Its outputs are fixed at registration:
  - a **disposition output** of `V − a`: by default an `OP_RETURN` output that burns it; with the optional `Bridge` disposition, the deposit address of an independent witness-encryption bridge, credited to the Data Domain insurance account (Section 6);
  - an anchor output of `a` (a pay-to-anchor output; 240 sats proposed) so that anyone can attach a fee by CPFP.
  
  The operator signs `tx_slash` with `SIGHASH_DEFAULT` at registration, and the signature is published in the Data Domain. `tx_slash` is therefore fully determined. The slashing leaf can spend only to `tx_slash`, unless someone holds `P_slash`'s secret.
- **Burned or confiscated, never rewarded.** A reward to whoever submits `tx_slash` would let the operator fail on purpose and submit first, recovering its stake. It would also make false slashing profitable. The outputs therefore only burn the stake or, with the `Bridge` option, pay the bridge deposit, which credits only the insurance account (Section 6).
- **Partial slashing is out of scope.** A single failed challenge is penalised in AIP-4 by forfeited lease income. AIP-5 slashes only when the Data Domain **drops** an operator for repeated failure or for a proven misdeclaration.

### 2. Slashing statement

The ciphertexts are encrypted to the statement `S(op, stake_id, cp)`. A witness for it consists of:

1. **A chain from the checkpoint.** A chain of Autonomys consensus headers from checkpoint `cp` that is valid under AIP-2: PoAS solutions, drand beacon signatures, and Bitcoin anchors. `cp` is the consensus block at the stake's registration, fixed in the statement.
2. **Timeliness.** Bitcoin timestamps show that every era of the chain is timely (AIP-2, Section 4, slack `S`).
3. **The event.** The chain contains a Data Domain event `OperatorDropped(op, stake_id)`:
   - it is in a domain execution receipt confirmed on the consensus chain, beyond the domain challenge period;
   - it is in the domain block's event root, with a Merkle proof.
4. **Space weight.** For every era from `cp` to the event plus `W` blocks, the space implied by the era's solution range and block count is at least `θ` times the space implied at `cp`.

**Why space weight.** A WE statement is existential. It sees only the chain the decryptor submits and cannot run fork choice. Bitcoin timestamps stop a forger from building a fork after the fact, but not from building a minority fork in real time and timestamping it too.

- Such a fork would grow at the rate of the forger's storage.
- Its eras would retarget the solution range upward, so block counts alone would not reveal it.
- The implied space would not recover, so condition 4 rejects it unless the forger holds at least `θ` of the space at `cp`.

With `θ = 0.5`, a false slash needs as much storage as a 51% attack on PoAS.

**Liveness.** If honest space falls below `θ` of the space at `cp`, honest slashing becomes impossible. The Data Domain therefore stops counting a stake toward caps once the measured space falls below `θ_count` (proposed 0.7) of its `cp` value. The operator must then renew with a fresh checkpoint (Section 5).

**Where the judgement lives.** The statement trusts the domain's confirmed execution receipt. On the canonical chain, receipts are protected by fraud proofs. On a forked chain, condition 4 is what protects them. Moving the drop decision into a consensus-chain pallet would shorten the statement, but would add Data Domain logic to consensus (Open question 3).

### 3. What is encrypted

- **Partial signatures, not keys.** `P_slash` is a MuSig2 aggregate of the `n` ceremony parties' keys `P_1 … P_n`.
- During the ceremony, the parties sign `tx_slash`. Each party `i` produces a partial signature `s_i` with the public aggregate nonce `R`.
- Each `s_i` is encrypted to `S(op, stake_id, cp)` as ciphertext `C_i`.
- After decrypting all `C_i`, anyone computes the Schnorr signature `(R, Σ s_i)` for `P_slash` on `tx_slash`, completes the witness with the operator's published signature, and broadcasts.
- **What a leak enables.** A leaked plaintext enables only `tx_slash`, which burns the stake or moves it into the insurance account. It cannot pay anyone else.

### 4. Registration ceremony

1. **Choose parties.** The operator chooses the stake `V`, the term `T_end`, and `n` ceremony parties (proposed `n ≥ 3`; any party, including writers who rely on the operator). The Data Domain records the parties.
2. **Build the slashing path.** The parties run MuSig2 key aggregation for `P_slash`. The operator builds the stake output and `tx_slash`, and signs `tx_slash`.
3. **Sign and encrypt.**
   - The parties run MuSig2 signing on `tx_slash`. Each party publishes `R_i` but not `s_i`.
   - Each party encrypts `s_i` to the statement, giving `C_i`.
   - Each party attaches a **verifiable-encryption proof** that `C_i` decrypts to an `s_i` with `s_i · G = R_i' + c · a_i · P_i`, the MuSig2 partial-verification equation. This is a discrete-log relation in the group of the signature.
4. **Erase.** Each party erases its secret key and nonce.
5. **Store.** The ciphertexts `C_1 … C_n` are written to AIP-3 data segments with retention predicate `OnRelease { source: DataDomainStakes, object: stake_id }`. They are released when the stake ends or after `tx_slash` confirms.
6. **Fund.** The operator broadcasts the stake transaction.

**When the stake counts toward caps.** The Data Domain counts the stake only once all of the following hold:
- the stake output is confirmed on Bitcoin at depth `k` (proposed 6). It is checked against the Bitcoin header chain that consensus already tracks for AIP-2 anchors;
- the operator's signature on `tx_slash` and every verifiable-encryption proof have verified;
- the ciphertexts' data segments are `Plotted`, which proves they can be recovered (AIP-3, research proposal Section 7.2);
- with the `Bridge` option, the bridge deposit for `tx_slash` is prepared, and its ciphertext segments are `Plotted` too (Section 6).

**The trust it adds.** At least one ceremony party erased its share. If all `n` parties kept their shares and colluded with the operator, they could spend the slashing leaf to themselves before `T_end`, which is an escape, not a theft from others. The operator can include parties that writers trust. The verifiable-encryption proofs remove the second assumption, that the ciphertexts are correct.

### 5. Term, counting margin, and renewal

- **The stake counts toward caps until `T_end − M`.** The margin `M` must exceed the time from a drop to a confirmed `tx_slash`:

  ```text
  M ≥ domain challenge period + W + proving and decryption time + Bitcoin inclusion with fee bumping
  ```

  The proposed value is 14 days, pending measurements of decryption time.
- **At `T_end − M`, the Data Domain treats the stake as exiting** (AIP-4, Section 6). Objects it backs are re-replicated or backed by other stake.
- **Renewal** is a new stake with a new checkpoint and ceremony. The operator funds it before the old one stops counting. The old ciphertexts are released by `OnRelease` once the old stake ends.
- **A dropped operator's ciphertexts become decryptable.** The Data Domain pays a fixed decryption bounty in AI3 to the account that submits proof of `tx_slash` confirmed on Bitcoin. This gives someone a reason to spend the decryption effort, without rewarding the slash itself from the confiscated BTC. The bounty is fixed and small next to `V`, so an operator that decrypts its own slash recovers only the bounty.

### 6. Optional: confiscation, compensation, and insurance

**Default and option.** The default disposition is `Burn`, which depends on nothing beyond Bitcoin. A witness-encryption Bitcoin bridge is an **independent application**, not part of this AIP series. Where one exists, governance MAY enable the `Bridge` disposition for stakes registered afterwards. The rest of this section applies only with that option. Its trust is then the bridge's, in addition to AIP-5's own.

**Why a bridge.** The confiscated BTC must be held without a custodian, and spent later on amounts and to recipients unknown at registration. Neither works directly on Bitcoin:
- Pre-signed transactions fix recipients and amounts. A Bitcoin-side vault would need fixed denominations, with one ciphertext per denomination and per reimbursing party (for example, 10 denominations × 3 parties = 30 ciphertexts). It also could not be re-keyed to an address unknown at signing.
- Encrypting a vault **key** under WE fails: the statement's witness is public chain data, so anyone could decrypt and take the vault.
- A treasury multisig would be a custodian, contrary to the trust model of AIP-2.

A witness-encryption bridge already solves custody, peg-out, and operator rotation, with the same dependencies as AIP-5: C+T, AIP-3, and verifiable WE.

**Deposit prepared at registration.** `tx_slash` is fixed at registration, so the bridge deposit it pays is also prepared then:
- the bridge's transaction graph for that deposit is set up;
- its ciphertexts are written to AIP-3 data segments with `OnRelease { source: DataDomainStakes, object: stake_id }`;
- the stake counts toward caps only once these segments are `Plotted` too (Section 4).

If `tx_slash` confirms, the bridge credits `V − a` as bridged BTC (pBTC) to the Data Domain insurance account. If the stake ends unslashed, the deposit is never made and the ciphertexts are released.

**Compensation, only for actual loss.**
- An object is **lost** when no replica remains and the repair window has expired (AIP-4, Section 6).
- For each lost object, the Data Domain runtime pays pBTC from the insurance account to the object's refund account. The amount is at most its declared value at risk, converted under AIP-4's rule if declared in another asset.
- A recipient that wants native BTC pegs out through the bridge.
- Payments are made in order of loss. If the account cannot cover a loss in full, the unpaid part is recorded and paid as funds arrive.

**Why only actual loss.**
- If a single operator's failure were compensated, an operator could write objects from a sybil account, fail its own challenges, and collect its stake back as compensation.
- Replicas are assigned at random by bond weight to `r` operators with distinct independence profiles (AIP-4, Section 3). A writer cannot choose its operators, and one operator alone cannot make an object lost.
- When only the slashed operator failed, nothing is paid, and its whole confiscated stake stays as insurance.

**The remainder stays as insurance.**
- The insurance account keeps whatever compensation has not used. It covers later losses of any object, including losses beyond the stake reserved for it, or correlated failures of several operators.
- **Spending is by rule only.** The runtime pays the account out only as compensation under this section. Governance cannot transfer it. Otherwise it would be a custodian again.
- Whether accumulated insurance may also raise caps or lower `margin` in AIP-4 needs its own model (Open question 9).

### 7. Integration with AIP-4

- **Caps.** AIP-4 Section 3 computes `cap(object)` from reserved bond. A BTC stake contributes its counting value in BTC. An object whose value at risk is declared in BTC needs no conversion when backed by BTC stake. Mixed backing uses the governance conversion parameter of AIP-4.
- **Drops.** An operator that AIP-4 drops for repeated failure has its AI3 reservation slashed as in AIP-4, and emits `OperatorDropped` for each counting BTC stake.
- **Delegation.** AIP-5 covers operator-owned stake. Delegated BTC (stakers other than the operator) reuses the same output with the staker's key in place of `P_op` and the operator's agreement to the term. It is left to a later revision.

### 8. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| Stake term `T_end` | about 6 months | ciphertexts are renewed each term |
| Counting margin `M` | 14 days | pending decryption measurements |
| Space threshold `θ` | 0.5 | false slashing needs this share of the space at `cp` |
| Counting threshold `θ_count` | 0.7 | stop counting before honest slashing becomes impossible |
| Space window `W` | one era after the event (2,016 blocks) | |
| Ceremony parties `n` | ≥ 3 | at least one honest |
| Stake confirmation depth `k` | 6 | |
| Anchor output `a` | 240 sats | |
| Decryption bounty | fixed, in AI3, small next to `V` | paid on proof of `tx_slash` confirmed |

## Rationale

- **Why not slash AI3 for BTC-denominated objects?** Caps would remain bounded by AI3's market value, and a price fall between conversion updates would leave BTC value under-secured. BTC stake moves with the value it secures.
- **Why not stake through a bridge or as wrapped BTC?** While staked, BTC stays in the operator's own output and depends on no bridge. Only confiscated BTC enters a bridge, and only under the optional disposition.
- **Why not BitVM?** BitVM-style fraud proofs can enforce general conditions on Bitcoin, but need an operator set, interactive challenges, and large on-chain disputes. WE does the work off chain: anyone who proves the statement can slash, without an interactive game on Bitcoin. Which path is more mature should be re-assessed when AIP-5 moves forward (Open question 6).
- **Why encrypt partial signatures rather than `P_slash`'s key?** A decrypted key could sign any transaction. A decrypted signature authorises only `tx_slash`. The relation is also algebraic, which suits verifiable encryption.
- **Why data segments rather than blocks?** Writing the ciphertexts into block history would keep them forever. Because data segments' size would then count toward `history_size`, ciphertexts of many GiB per operator would also make a large share of all sectors expire early at each registration (research proposal Section 7.4). AIP-3 data segments do not count toward `history_size`, and `OnRelease` frees them when the stake ends.
- **Why burn by default, and confiscate only as an option?** Burning deters and depends on nothing but Bitcoin. Confiscation also compensates those who lose data, but it needs a bridge, an independent application with its own trust. An AIP should not depend on it. Rewarding the submitter or the operator is excluded in both cases, because it would let the operator recover its own stake. Paying only actual losses, from an account spent by rule, keeps that property under the option. A fixed AI3 bounty for decryption keeps honest slashing live.

## Backward compatibility

- **On Bitcoin:** only standard Taproot outputs and transactions. No soft fork is needed.
- **On Autonomys:**
  - Data Domain runtime changes (stake registry, ceremony records, counting rules, `OperatorDropped` events);
  - AIP-3 data segments with `OnRelease` from the stake registry;
  - a verifier for the verifiable-encryption proofs, on chain or in the domain.
- **Consensus:** no change beyond AIP-2 and AIP-3.

## Security considerations

- **False slashing (griefing).** The forger must produce a statement witness, a fork from `cp` with a drop event. Conditions 2 and 4 require the fork to be built in real time with at least `θ` of the space at `cp`. The forger gains nothing, because the stake is burned, or under the `Bridge` option goes to the insurance account and pays out only for objects actually lost. The cost is a storage majority, the same as rewriting PoAS history.
- **Escape by the operator.**
  - The operator cannot spend the timelock leaf before `T_end`.
  - The stake stops counting at `T_end − M`, so a drop before that leaves time to slash.
  - The slashing leaf needs `P_slash`, which needs all `n` ceremony parties to collude.
- **Withheld ciphertexts.** Counting starts only once the ciphertext segments are `Plotted`, so withholding before counting changes nothing. After that, they are as available as other PoAS data.
- **Incorrect ciphertexts.** These are excluded by the verifiable-encryption proofs. Without them, every ceremony party would have to be trusted to encrypt correctly.
- **Self-dealing.** An operator that fails on purpose loses its stake, burned or, under the option, to insurance. To collect compensation under the option, it would have to make an object it wrote lost, which needs all `r` randomly assigned, independent operators to fail. The decryption bounty is all it can recover, and it is small.
- **Bridge security (`Bridge` option only).** Confiscated BTC and the insurance account inherit the bridge's security. For a witness-encryption bridge, that is typically at least one honest bridge operator, with the same C+T and WE assumptions as AIP-5. A bridge failure loses insurance, not stakes that have not been slashed.
- **Decryption liveness.** Any one party with the witness and enough compute can decrypt. The AI3 bounty pays for it. Proving and decryption times bound `M`, and they are not yet measured.
- **Bitcoin fees.** `tx_slash` has a fixed fee and an anchor output, so anyone can bump it by CPFP during fee spikes.
- **Shrinking space.** Honest slashing fails if space falls below `θ` of the space at `cp`. `θ_count` stops counting earlier, and renewal resets `cp`.
- **WE scheme security.** It is inherited from the WE construction (a practical WE scheme). A break would let anyone slash every stake, which is damage without gain to the breaker.
- **Statement complexity.** The statement includes AIP-2 header verification over the whole term: drand signatures per era, Bitcoin header chains, and PoAS solutions. A recursive SNARK keeps the witness small, but the statement the WE scheme encrypts to is the SNARK verifier. Its cost belongs to the WE scheme's open questions.

## Costs

| Item | Cost | Note |
|---|---|---|
| Ciphertexts | `n` WE ciphertexts per stake term (size depends on the WE scheme; several GiB each for current practical schemes) | one per party; held in AIP-3 data segments, released at the end of the term |
| Bitcoin path (optional) | another `n` ciphertexts per stake term, and Bitcoin fees for challenges (about 1 KB each) and responses (about 100 vB) | scheme Annex A |
| Bridge deposit for confiscation (`Bridge` option only) | the bridge's own ciphertexts per stake term | prepared at registration; released if the stake ends unslashed |
| Bitcoin | stake transaction and, if slashed, `tx_slash` plus a CPFP child | standard Taproot |
| Autonomys | registration, proofs, counting checks; write fee of AIP-3 for the ciphertext segments | |
| Slashing | proving the statement, decrypting `n` ciphertexts, broadcasting | not measured |

## Reference implementation (plan)

1. A statement circuit: recursive AIP-2 header verification, timeliness, space weight, and domain event inclusion.
2. A verifiable-encryption proof for MuSig2 partial signatures under the chosen WE scheme.
3. Ceremony software for parties and operators.
4. Data Domain pallets: the BTC stake registry, counting rules, `OperatorDropped`, the decryption bounty, and the insurance account with rule-based compensation.
5. Only for the `Bridge` option, integration with an independent WE bridge: deposit preparation at registration, crediting the insurance account, peg-out for recipients.
6. A slashing client that watches drops, builds the witness, decrypts, and broadcasts `tx_slash` with CPFP.
7. Rollout: Bitcoin signet and an Autonomys testnet with synthetic drops and forged forks; then an audit; then mainnet with a low cap on total BTC counted.

## Open questions

1. **Verifiable WE.** A verifiable-encryption proof for a discrete-log relation under the chosen WE scheme. Without it, the ceremony must also be trusted to encrypt correctly.
2. **Ciphertext size and decryption time.** These determine the storage cost per stake and the margin `M`.
3. **Where the drop decision lives:** in the Data Domain (current text) or in a consensus pallet, trading statement size against consensus scope.
4. **Calibrating `θ` and `W`** against historical space fluctuations on mainnet.
5. **The Bitcoin path (scheme Annex A).** Specified, and its costliest step is measured: proving that a full block holds no response costs `3.0 × 10^7` SP1 gas (`analysis/btc_slash/`), about `4.3 × 10^9` per one-day window. Open: the full statement circuit with pairing checks; `Δ` against observed fee spikes; whether to ship it before AIP-2. With the default `Burn`, a deployment on this path depends on Bitcoin alone; with the `Bridge` option, compensation also depends on the bridge.
6. **BitVM2 and Babylon's progress.** (Also scheme Open issue 6, a shared output with Babylon's double-signing leaf.) Re-assess whether a BitVM-style or Babylon-style slashing path would be simpler when AIP-5 is scheduled.
7. **Delegated BTC stake**, and how rewards in AI3 are split.
8. **Fallback bootstrap.** If AIP-3 lags, ciphertexts could be placed in blocks instead. This is permanent, causes a wave of early sector expiry per operator, and is limited to very few operators (research proposal Section 7.4).
9. **Insurance and caps.** Whether, and how much, the accumulated insurance may count toward caps or lower `margin` in AIP-4.
10. **Enabling the `Bridge` option.** Which independent WE bridge qualifies, the criteria for enabling it, and whether its deposit can be prepared at registration for a deposit that may never be made.
11. **Bridge denominations and capacity.** Limits on deposit sizes would limit stake sizes `V`.

## References

- Research proposal Sections 5.4.4 (C+T), 6 (Data Domain), 7.2 (blob availability), 7.4 (measured constraints on writing and deletion).
- AIP-2 (beacon challenges and Bitcoin timestamps), AIP-3 (retention predicates), AIP-4 (Data Domain), drafts.
- E. N. Tas, D. Tse, F. Yu, and S. Kannan, [Babylon: Reusing Bitcoin Mining to Enhance Proof-of-Stake Security](https://arxiv.org/abs/2201.07946), 2022.
- J. Nick, T. Ruffing, and Y. Seurin, MuSig2: Simple Two-Round Schnorr Multi-Signatures, CRYPTO 2021; BIP-327.
- BIP-341 (Taproot), BIP-65 (`OP_CHECKLOCKTIMEVERIFY`).

---

## 中文摘要

**AIP-5：Data Domain 运营者的原生 BTC 质押，用见证加密执行罚没（草案）**

- **定位**：原来设想的 AIP-4 二期，单独成为一个提案；它是通用规范 `aigg:staking:we-slash-btc:v1`（`specs/staking/we-slashable-btc-stake-v1.md`）在 Data Domain 上的部署，本提案只固定各项配置。AIP-4 不依赖它就能运行。它是整个系列中唯一押注通用 WE 的 AIP（后备是 BitVM 类验证），依赖可验证 WE 和 AIP-3（数据段存放密文）；只有 Autonomys 路径才依赖 AIP-2。
- **质押输出**：BTC 留在运营者自己的 Taproot 输出里，有两条路径：
  - 期满后由运营者取回的时间锁路径（期限约 6 个月）；
  - 罚没路径，需要运营者签名加 `P_slash` 签名，而且只能花到注册时预签的 `tx_slash`。默认**销毁**质押；如果已有独立的 WE 桥，可以选择改为**没收**进桥的存入地址；另留一个 CPFP 锚点输出。
- **加密的是部分签名，而不是密钥**：
  - `P_slash` 是 n 个仪式参与方的 MuSig2 聚合公钥；
  - 每方用 WE 加密自己对 `tx_slash` 的部分签名，附可验证加密证明，然后删除私钥；
  - 即使明文泄露，也只能销毁质押或把它转入保险账户，无法付给别人；
  - 信任假设：至少一方真的删除了私钥。
- **罚没语句**：
  - 从注册时的检查点 cp 起，有一条按 AIP-2 有效、每个 era 都按时写入比特币的链；
  - 链上有 Data Domain 的 `OperatorDropped` 事件，并且已经过 domain 挑战期；
  - **空间权重**：每个 era 隐含的空间 ≥ θ（0.5）× cp 时的空间。这一条用来挡住“实时构建并加盖时间戳的少数分叉”，因为 WE 语句只能表达“存在”，没法做分叉选择。
- **两条罚没路径**：
  - Autonomys 路径：由 Data Domain 判定剔除，依赖 AIP-2，覆盖所有对象，用于日常；
  - 比特币路径（通用规范附录 A）：运营者签名的收据加上比特币上的挑战与响应，30 天内有 3 次挑战在 Δ（≥ 144 块）内未被响应，或者两张收据重复占用同一份质押额度，就满足罚没条件。它只依赖比特币，伪造一个窗口约需 234 BTC 的出块收益；适合所有者凭收据升级执法，但只覆盖由所有者密钥或比特币高度释放的对象；
  - 两条路径同时启用时，密文数量翻倍；AIP-2 未就绪时，可以只用比特币路径上线；
  - 默认销毁时完全只依赖比特币；选择没收进保险时，“赔得了”还依赖桥。
- **计入上限的条件**：
  - 比特币上确认 6 块；
  - 运营者签名和可验证加密证明都已验证；
  - 密文所在的数据段已达到 Plotted；
  - 如果选择没收，桥存入已在注册时准备好，相应密文也已达到 Plotted。
  
  质押在 `T_end − M`（M 约 14 天）时停止计入；全网空间低于 cp 时的 θ_count（0.7）时也停止计入，需要续期。
- **默认销毁；可选没收进保险；绝不奖励**：
  - WE 桥是独立应用，不属于本系列；默认销毁只依赖比特币，有可用的桥时，治理可以为之后登记的质押启用没收；
  - 启用后，桥把没收的 BTC 以 pBTC 记入 Data Domain 的保险账户；
  - 只在对象真正丢失（没有任何副本，修复窗口已过）时，按规则赔付给对象的退款账户，金额不超过声明的风险价值；
  - 余额留在保险账户，用于以后的损失；账户只能按规则赔付，治理不能动用，否则就变成托管；
  - 运营者故意失败，质押全部进入保险，自己拿不回来；单个运营者也凑不出“对象丢失”，因为副本随机分配到互相独立的运营者上；
  - 不能把罚没奖励给提交者，否则运营者可以故意失败、抢先提交，取回自己的质押；
  - 诚实罚没靠固定的少量 AI3 解密赏金维持活性。
- **成本**：每个质押期 n 个罚没密文（大小取决于 WE 方案，目前每个为数 GiB），选择没收时另加桥存入所需的密文；都放在 AIP-3 数据段，期满且未被罚没时通过 OnRelease 释放。
- **待定**：可验证 WE；密文大小和解密时间（决定 M）；罚没判定放在 domain 还是共识层；θ 和 W 的校准；只依赖比特币的罚没条件；BitVM2 和 Babylon 的进展；委托质押；AIP-3 落后时改用区块自举的后备方案及其代价；保险能否计入上限或降低余量；启用没收的条件和桥的选择；桥的面额和容量限制。
