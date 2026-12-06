# AIP-5: Native BTC Stake for Data Domain Operators, Slashed by Witness Encryption

| | |
|---|---|
| **AIP** | 5 (draft number) |
| **Title** | Native BTC stake for Data Domain operators, slashed by witness encryption |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Domains, staking, Bitcoin |
| **Requires** | AIP-4 (Data Domain) and practical, verifiable witness encryption; AIP-3 (retention predicates) and AIP-6 (`Recoverable`) for full-scale ciphertext storage; AIP-2 only for the Autonomys slashing path (an early bounded MVP can run on AIP-4 + the Bitcoin path + default `Burn`, and ships after AIP-2). Optionally, an independent witness-encryption Bitcoin bridge, for confiscation into insurance (Section 6) |
| **Position in the series** | The only AIP that depends on general-purpose witness encryption. The rest of the series does not depend on it (see the [series overview](./aip-series-overview.md)) |
| **Created** | 2026-12-05 |
| **Specification** | `aigg:staking:we-slash-btc:v1`, the general scheme this AIP deploys |
| **Research and data** | WE storage chain research proposal, Sections 5.4.4, 6, 7.2, 7.4; `analysis/data_domain/` |

## Abstract

AIP-4 secures Data Domain objects with slashable bonds, and caps the value an object may carry at the bond behind it. AI3 bonds limit that cap to the AI3 staked. AIP-5 lets a storage operator bond **native BTC** instead. The BTC stays in the operator's own Taproot output on Bitcoin while it is staked. No bridge, wrapped token, or custodian holds it.

The output has two spending paths:
- a **timelock path** that returns the BTC to the operator when the stake term ends;
- a **slashing path** that can only spend to one pre-signed **slashing transaction**, which **burns** the stake by default. Where an independent witness-encryption bridge exists, a deployment MAY instead **confiscate** the stake into it, and the bridge credits it to the Data Domain's **insurance account** on Autonomys (Section 6).

The slashing transaction needs a signature for a key `P_slash` that nobody holds after registration. The signature exists only as **witness-encryption ciphertexts**. They can be decrypted by anyone who proves the statement “the Data Domain slashed this operator in the canonical Autonomys history” (or the Bitcoin-only challenge statement of Annex A of `aigg:staking:we-slash-btc:v1`). At full scale, the ciphertexts are stored in AIP-3 data segments, and the stake counts toward caps only once those segments are `Recoverable`.

AIP-5 is separate from AIP-4 because it depends on things AIP-4 does not:
- practical, verifiable witness encryption, which makes AIP-5 the series' one bet on general-purpose WE (BitVM-style verification is the fallback);
- AIP-3 and AIP-6, which store the ciphertexts at scale without growing permanent history;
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
| Ciphertext storage (5.2) | AIP-3 data segments with `OnRelease { source: DataDomainStakes, object: stake_id }`, recoverable once AIP-6 marks them `Recoverable` (or public operator-mirrored storage for a capped genesis MVP before AIP-3; Section 4) |
| Disposition (5.3) | `Burn` by default. `Bridge` optional, where an independent WE bridge exists: a deposit credited to the Data Domain insurance account (Section 6 below) |
| Slashed fraction `f` | 1 |
| Subject | the storage operator; staker = subject in this version |

Sections 1–5 below restate the scheme for this deployment. Where they differ, the scheme governs.

**Two slashing paths.** A stake MAY also be registered under the scheme's Bitcoin profile (scheme Annex A, that is, Annex A of `aigg:staking:we-slash-btc:v1`; "Annex A" in this AIP always means it), with its own ciphertexts for the same `tx_slash`:

| | Autonomys path (above) | Bitcoin path (scheme Annex A) |
|---|---|---|
| Obligation | Data Domain assignment | a receipt signed by the operator |
| Event | `OperatorDropped` after repeated failed Data Domain challenges | `m` = 3 challenges on Bitcoin unanswered for `Δ_resp` ≥ 144 blocks within 30 days, or two receipts reserving the same stake slots |
| Depends on | AIP-2 | Bitcoin alone with `Burn`; with `Bridge`, compensation also depends on the bridge |
| False slash costs | `θ` of Autonomys space | mining `Δ_resp + d` blocks at half the checkpoint difficulty, about 234 BTC of revenue per window |
| Covers | every object | objects released by the owner's key or by Bitcoin height |
| Use | routine | escalation by owners who hold receipts |

Routine retrieval challenges stay in the Data Domain. An owner who believes an operator withholds data escalates to Bitcoin with its receipt. **Early MVP rollout:** after AIP-2 ships, and without waiting for AIP-3, AIP-5 MAY launch, with or after AIP-4, as a bounded MVP using the Bitcoin path (Annex A) and the default `Burn` disposition alone. This decouples early native BTC staking from further consensus hard forks, consensus-header SNARK circuits, and external WE bridges. Both paths together double the ciphertexts per stake.

### 1. Stake output

A stake is a Taproot output of `V` BTC with an unspendable internal key and two script leaves:

```text
timelock leaf:   <T_end> OP_CHECKLOCKTIMEVERIFY OP_DROP <P_op> OP_CHECKSIG
slashing leaf:   <P_op> OP_CHECKSIGVERIFY <P_slash> OP_CHECKSIG
```

- `P_op` is the operator's key. `P_slash` is produced by the ceremony of Section 4.
- `T_end` is an absolute Bitcoin height that ends the stake term. The proposed term is about 6 months.
- **Slashing transaction `tx_slash`.** It spends the stake output by the slashing leaf. To prevent CPFP package-pinning and fee-cycling attacks that could delay inclusion past `T_end`, `tx_slash` MUST use **`nVersion = 3` (BIP-431 TRUC)** with zero base fee (bounding the topology to one 1-parent-1-child package and capping child virtual size at 1,000 vB). Its two outputs are fixed at registration:
  - a **disposition output** of `V − a`: by default a standard provably unspendable Taproot burn output (NUMS internal key committing to a single `OP_RETURN` script leaf, since Bitcoin standardness policy rejects value-bearing bare `OP_RETURN` outputs); with the optional `Bridge` disposition, the deposit address of an independent witness-encryption bridge, credited to the Data Domain insurance account (Section 6);
  - an anchor output of `a` (a standard pay-to-anchor P2A output; 240 sats proposed) so that anyone can attach a fee by a single v3 CPFP child.
  
  The operator signs `tx_slash` with `SIGHASH_DEFAULT` at registration, and the signature is published in the Data Domain. `tx_slash` is therefore fully determined. The slashing leaf can spend only to `tx_slash`, unless someone holds `P_slash`'s secret.
- **Burned or confiscated, never rewarded.** A reward to whoever submits `tx_slash` would let the operator fail on purpose and submit first, recovering its stake. It would also make false slashing profitable. The outputs therefore only burn the stake or, with the `Bridge` option, pay the bridge deposit, which credits only the insurance account (Section 6). Because ciphertexts and chain witnesses are public and the Data Domain pays an AI3 decryption bounty on confirmed inclusion (Section 5), an operator cannot bribe a single challenger into silence under `Burn` without bribing every observer capable of decrypting.
- **Partial slashing is out of scope.** A single failed challenge is penalised in AIP-4 by slashing a fraction `s` of the AI3 reservation. AIP-5 slashes BTC only when the Data Domain **drops** an operator for repeated failure or for a proven misdeclaration (or when an Annex A challenge goes unanswered on Bitcoin).

### 2. Slashing statement

Under the Autonomys path, the ciphertexts are encrypted to the statement `S(op, stake_id, cp)`. A witness for it consists of:

1. **A chain from the checkpoint.** A chain of Autonomys consensus headers from checkpoint `cp` that is valid under AIP-2: PoAS solutions, drand beacon signatures, and Bitcoin anchors. `cp` is the consensus block at the stake's registration, fixed in the statement.
2. **Timeliness.** Bitcoin timestamps show that every era of the chain is timely (AIP-2, Section 6, slack `S`).
3. **The event.** The chain contains a Data Domain event `OperatorDropped(op, stake_id)`:
   - it is in a domain execution receipt confirmed on the consensus chain, beyond the domain challenge period;
   - it is in the domain block's event root, with a Merkle proof.
4. **Space weight.** For every era `e` from `cp` to the event plus `W` blocks, the space implied by the era's solution range, block count `blocks(e)`, and elapsed beacon slots `Δs(e)` (measured between the era-boundary drand rounds, which are verified 3 s wall-clock rounds, three 1 s slots each, under AIP-2) is at least `θ` times the space implied at `cp`:

   ```text
   implied_space(e) = (blocks(e) / (Δs(e) · SLOT_PROBABILITY)) · space_from_solution_range(solution_range(e)) ≥ θ · space(cp)
   ```

**Why space weight (with elapsed slots `Δs(e)`).** A WE statement is existential. It sees only the chain the decryptor submits and cannot run fork choice. Bitcoin timestamps stop a forger from building a fork after the fact, but not from building a minority fork in real time and timestamping it too.

- Such a fork would grow at the rate of the forger's storage, taking `1 / α` times as many wall-clock slots per 2,016-block era while the era's `solution_range` has not yet retargeted.
- Measuring `blocks(e)` against `solution_range(e)` alone without dividing by `Δs(e)` would let a slow minority fork pass its first era before retargeting takes effect; including `Δs(e)` catches both the first slow era and subsequent retargeted eras.
- With `θ = 0.5`, a false slash needs as much storage as a 51% attack on PoAS.

**Liveness and mandatory handoff.** If honest space falls below `θ` of the space at `cp`, honest slashing under `cp` becomes impossible. Once the measured space falls below `θ_count` (proposed 0.7) of its `cp` value, the Data Domain stops counting the stake toward new caps and starts a mandatory renewal/handoff window `T_handoff` (proposed 2 eras): the operator MUST either register a replacement stake at the current checkpoint or complete replica handoff within `T_handoff`, failing which the Data Domain drops the operator and emits `OperatorDropped` while space still exceeds `θ`.

**Where the judgement lives.** The statement trusts the domain's confirmed execution receipt. On the canonical chain, receipts are protected by fraud proofs. On a forked chain, condition 4 is what protects them. Moving the drop decision into a consensus-chain pallet would shorten the statement, but would add Data Domain logic to consensus (Open question 3).

### 3. What is encrypted

- **Partial signatures, not keys.** `P_slash` is a MuSig2 aggregate of the `n` ceremony parties' keys `P_1 … P_n`.
- During the ceremony, the parties sign `tx_slash` under BIP-327 two-nonce MuSig2. Each party `i` publishes its nonce pair `(R_{i,1}, R_{i,2})`, derives the binding factor `b` and effective nonce `R_i' = R_{i,1} + b · R_{i,2}` with public aggregate nonce `R = Σ R_i'`, and computes its partial signature `s_i`. When both Autonomys and Bitcoin paths are registered for the same `tx_slash`, both sets of ciphertexts encrypt the **same** `(R, s_i)` produced in a single signing session; generating two distinct nonces for the same `tx_slash` would expose `P_slash`'s secret key if both paths ever became decryptable.
- Each `s_i` is encrypted to `S(op, stake_id, cp)` as ciphertext `C_i`.
- After decrypting all `C_i`, anyone computes the Schnorr signature `(R, Σ s_i)` for `P_slash` on `tx_slash`, completes the witness with the operator's published signature, and broadcasts.
- **What a leak enables.** A leaked plaintext enables only `tx_slash`, which burns the stake or moves it into the insurance account. It cannot pay anyone else.

### 4. Registration ceremony

1. **Choose parties.** The operator chooses the stake `V`, the term `T_end`, and `n` ceremony parties (proposed `n ≥ 3`; any party, including writers who rely on the operator). The Data Domain records the parties.
2. **Build the slashing path.** The parties run MuSig2 key aggregation for `P_slash`. The operator builds the stake output and `tx_slash`, and signs `tx_slash`.
3. **Sign and encrypt.**
   - The parties run two-nonce BIP-327 MuSig2 signing on `tx_slash`. Each party publishes `(R_{i,1}, R_{i,2})` (fixing `R_i'` and `R`) but not `s_i`.
   - Each party encrypts `s_i` to the statement, giving `C_i`.
   - Each party attaches a **verifiable-encryption proof** that `C_i` decrypts to an `s_i` with `s_i · G = R_i' + c · a_i · P_i`, the MuSig2 partial-verification equation on `secp256k1`. Bridging the WE scheme's native proof field/lattice witness (for example, `BN254` in Praxis) to `secp256k1` scalar `s_i` is a dedicated cryptographic R&D item pursued jointly with external cryptography teams (Open question 1).
4. **Erase.** Each party erases its secret key and nonce pair.
5. **Store.** At full scale, the ciphertexts `C_1 … C_n` are written to AIP-3 data segments with retention predicate `OnRelease { source: DataDomainStakes, object: stake_id }` and released when the stake ends or after `tx_slash` confirms. In an early Annex A + `Burn` MVP shipped before AIP-3, the ciphertexts are mirrored across the Data Domain's public operator set (verified by KZG commitments recorded in the domain) for a capped genesis operator count.
6. **Fund.** The operator broadcasts the stake transaction.

**When the stake counts toward caps.** The Data Domain counts the stake only once all of the following hold:
- the stake output is confirmed on Bitcoin at depth `k_stake` (proposed 6; not AIP-2's anchor depth `k`). Under AIP-2 it is checked against the Bitcoin header chain that consensus already tracks; in the early Annex A MVP, which does not use the Autonomys path, it is checked against a light Bitcoin header relay in the Data Domain;
- the operator's signature on `tx_slash` and every verifiable-encryption proof have verified;
- the ciphertexts' data segments are `Recoverable`, which proves they can be recovered (AIP-3, AIP-6; or mirrored across all genesis storage operators with passed retrieval challenges in the capped pre-AIP-3 MVP);
- with the `Bridge` option, the bridge deposit for `tx_slash` is prepared, and its ciphertext segments are `Recoverable` too (Section 6).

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
- the stake counts toward caps only once these segments are `Recoverable` too (Section 4).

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
| Counting threshold `θ_count` | 0.7 | stop counting and start mandatory handoff before honest slashing becomes impossible |
| Handoff window `T_handoff` | 2 eras (4,032 blocks) | renew or complete replica handoff after `θ_count` is breached, else drop |
| Space window `W` | one era after the event (2,016 blocks) | |
| Ceremony parties `n` | ≥ 3 | at least one honest |
| Stake confirmation depth `k_stake` | 6 | |
| Anchor output `a` | 240 sats | P2A on v3 TRUC `tx_slash` (zero base fee) |
| Decryption bounty | fixed, in AI3, small next to `V` | paid on proof of `tx_slash` confirmed |

## Rationale

- **Why not slash AI3 for BTC-denominated objects?** Caps would remain bounded by AI3's market value, and a price fall between conversion updates would leave BTC value under-secured. BTC stake moves with the value it secures.
- **Why not stake through a bridge or as wrapped BTC?** While staked, BTC stays in the operator's own output and depends on no bridge. Only confiscated BTC enters a bridge, and only under the optional disposition.
- **Why not BitVM?** BitVM-style fraud proofs can enforce general conditions on Bitcoin, but need an operator set, interactive challenges, and large on-chain disputes. WE does the work off chain: anyone who proves the statement can slash, without an interactive game on Bitcoin. Which path is more mature should be re-assessed when AIP-5 moves forward (Open question 6).
- **Why encrypt partial signatures rather than `P_slash`'s key?** A decrypted key could sign any transaction. A decrypted signature authorises only `tx_slash`. The relation is also algebraic, which suits verifiable encryption.
- **Why data segments rather than blocks?** Writing the ciphertexts into block history would keep them forever. Because their size would then count toward `history_size`, ciphertexts of many GiB per operator would also make a large share of all sectors expire early at each registration (research proposal Section 7.4). AIP-3 data segments do not count toward `history_size`, and `OnRelease` frees them when the stake ends.
- **Why burn by default, and confiscate only as an option?** Burning deters and depends on nothing but Bitcoin. Confiscation also compensates those who lose data, but it needs a bridge, an independent application with its own trust. An AIP should not depend on it. Rewarding the submitter or the operator is excluded in both cases, because it would let the operator recover its own stake. Paying only actual losses, from an account spent by rule, keeps that property under the option. A fixed AI3 bounty for decryption keeps honest slashing live.

## Backward compatibility

- **On Bitcoin:** standard Taproot outputs and BIP-431 v3 (TRUC) + P2A relay policy (Bitcoin Core 28.0+). No Bitcoin consensus soft fork is needed.
- **On Autonomys:**
  - Data Domain runtime changes (stake registry, ceremony records, counting rules, `OperatorDropped` events);
  - AIP-3 data segments with `OnRelease` from the stake registry (at full scale);
  - a verifier for the verifiable-encryption proofs, on chain or in the domain.
- **Consensus:** no change for the early Annex A + `Burn` MVP; no change beyond AIP-2 and AIP-3/6 at full scale.

## Security considerations

- **False slashing (griefing).** The forger must produce a statement witness, a fork from `cp` with a drop event. Conditions 2 and 4 require the fork to be built in real time with at least `θ` of the space at `cp`. The forger gains nothing, because the stake is burned, or under the `Bridge` option goes to the insurance account and pays out only for objects actually lost. The cost is a storage majority, the same as rewriting PoAS history.
- **Escape by the operator.**
  - The operator cannot spend the timelock leaf before `T_end`.
  - The stake stops counting at `T_end − M`, so a drop before that leaves time to slash.
  - The slashing leaf needs `P_slash`, which needs all `n` ceremony parties to collude.
- **Withheld ciphertexts.** Counting starts only once the ciphertext segments are `Recoverable` (or mirrored with passed retrieval challenges across the genesis operator set in the capped MVP), so withholding before counting changes nothing. After `Recoverable`, they are as available as other PoAS data.
- **Incorrect ciphertexts.** These are excluded by the verifiable-encryption proofs. Without them, every ceremony party would have to be trusted to encrypt correctly.
- **Self-dealing.** An operator that fails on purpose loses its stake, burned or, under the option, to insurance. To collect compensation under the option, it would have to make an object it wrote lost, which needs all `r` randomly assigned, independent operators to fail. The decryption bounty is all it can recover, and it is small.
- **Bridge security (`Bridge` option only).** Confiscated BTC and the insurance account inherit the bridge's security. For a witness-encryption bridge, that is typically at least one honest bridge operator, with the same C+T and WE assumptions as AIP-5. A bridge failure loses insurance, not stakes that have not been slashed.
- **Decryption liveness.** Any one party with the witness and enough compute can decrypt. The AI3 bounty pays for it. Proving and decryption times bound `M`, and they are not yet measured.
- **Bitcoin fees and package pinning.** `tx_slash` uses `nVersion = 3` (BIP-431 TRUC) with zero base fee and a P2A anchor output, preventing an attacker from attaching a large low-feerate descendant tree to pin `tx_slash` in the mempool until `T_end`. Any honest party can replace an underpaying child under TRUC RBFe rules.
- **Shrinking space.** Honest slashing fails if space falls below `θ` of the space at `cp`. `θ_count` stops counting earlier and enforces renewal or handoff within `T_handoff`, dropping non-compliant operators while space still exceeds `θ`.
- **WE scheme security.** Practical candidates such as Praxis (`7.88 GiB` ciphertexts at 100-bit security over BN254 Groth16) rest on the Bilinear Generic Group Model (BGGM), Random Oracle Model, and Module-SIS, which are non-falsifiable / heuristic assumptions younger than standard pairing assumptions. A break would let anyone slash every stake, which is damage without gain to the breaker, and total BTC counted is capped initially during rollout.
- **Statement complexity.** The Autonomys-path statement includes AIP-2 header verification over the whole term: drand signatures per era, Bitcoin header chains, and PoAS solutions. A recursive SNARK keeps the witness small, while the early Annex A MVP avoids consensus-header recursion altogether.

## Costs

| Item | Cost | Note |
|---|---|---|
| Ciphertexts | `n` WE ciphertexts per stake term (size depends on the WE scheme; about `7.88 GiB` each in Praxis at 100-bit security) | one per party; held in AIP-3 data segments, released at the end of the term |
| Bitcoin path (optional / MVP) | `n` ciphertexts per stake term, and Bitcoin fees for challenges (about 1 KB each) and responses (about 100 vB) | scheme Annex A; standalone in the early MVP |
| Bridge deposit for confiscation (`Bridge` option only) | the bridge's own ciphertexts per stake term | prepared at registration; released if the stake ends unslashed |
| Bitcoin | stake transaction and, if slashed, v3 TRUC `tx_slash` (174 vB) plus a CPFP child (153 vB with one fee input): a 327 vB package, about 6,000 sats at 18 sat/vB | standard Taproot + P2A; sizes measured in PoC-6 ([`aip-5-analysis/btc_stake_poc`](./aip-5-analysis/btc_stake_poc/)) |
| Autonomys | registration, proofs, counting checks; write fee of AIP-3 for the ciphertext segments | |
| Slashing | proving the statement, decrypting `n` ciphertexts, broadcasting | seconds for decryption in Praxis; SNARK proving time to be measured |

## Reference implementation (plan)

1. **Joint cryptography R&D (external cryptography partner):** cross-field verifiable witness encryption proving that a ciphertext (e.g. Praxis over BN254) encrypts a valid `secp256k1` MuSig2 partial signature `s_i` satisfying `s_i · G = R_i' + c · a_i · P_i`.
2. **Early MVP (Annex A + `Burn`):** Annex A Bitcoin challenge circuit, two-nonce BIP-327 MuSig2 ceremony tooling, v3 TRUC + Taproot-burn `tx_slash` builder, Data Domain BTC stake registry and decryption bounty, and a slashing watcher/broadcaster — launched with a capped operator set and low total BTC cap after AIP-2 and before AIP-3.
3. **Full-scale upgrade:** recursive AIP-2 consensus-header statement circuit (`Valid`, `Timely`, elapsed-slot `Weight`, and domain receipt inclusion), ciphertext storage in `Recoverable` AIP-3 data segments, and (only if an independent WE bridge is later adopted) optional `Bridge` confiscation into the insurance account.
4. **PoC-6 (done for consensus):** the stake output, the MuSig2 `P_slash` of three parties (witness encryption mocked), the v3 `tx_slash` with Taproot burn and P2A anchor, the CPFP child, and the timelock path, checked input by input with libbitcoinconsensus (Taproot rules), with negative cases ([`aip-5-analysis/btc_stake_poc`](./aip-5-analysis/btc_stake_poc/)).
   - It confirmed that only the burn and the anchor can be paid once the operator has signed: redirected outputs, a fee taken from the stake, a 2-of-3 aggregate, and an operator-forged `P_slash` signature are all rejected.
   - It confirmed that the timelock path opens exactly at `T_end`, and that the key path is closed.
   - Mempool policy (TRUC topology, P2A standardness, 1-parent-1-child package relay of the zero-fee parent) still has to be checked on a Bitcoin Core node in regtest or signet.
5. **Rollout:** Bitcoin signet and an Autonomys testnet with synthetic challenges, drops, and forged forks; external cryptography and protocol audits; capped Annex A + `Burn` mainnet MVP after AIP-2; then full AIP-2 + AIP-3/6 integration.

## Open questions

1. **Verifiable WE across curves.** Constructing a practical verifiable-encryption proof linking a BN254/lattice witness-KEM (such as Praxis) to the `secp256k1` discrete-log relation `s_i · G = R_i' + c · a_i · P_i` (pursued via joint R&D with external cryptography teams). Without it, the ceremony must also be trusted to encrypt correctly.
2. **Ciphertext size and proving/decryption time.** Praxis measures `7.88 GiB` ciphertexts and ~2 s encryption/decryption at 100-bit security; end-to-end SNARK proving times for the Annex A and AIP-2 statements still bound `M`.
3. **Where the drop decision lives:** in the Data Domain (current text) or in a consensus pallet, trading statement size against consensus scope.
4. **Calibrating `θ`, `θ_count`, `T_handoff`, and `W`** against historical space fluctuations on mainnet.
5. **The Bitcoin path (scheme Annex A) as MVP.** Specified, and its costliest step is measured: proving that a full block holds no response costs `3.0 × 10^7` SP1 gas (`analysis/btc_slash/`), about `4.3 × 10^9` per one-day window. Open: finalizing the full Annex A circuit with pairing checks and calibrating `Δ_resp` against observed Bitcoin fee spikes for the early `Annex A + Burn` launch.
6. **BitVM2 and Babylon's progress.** (Also scheme Open issue 6, a shared output with Babylon's double-signing leaf.) Re-assess whether a BitVM-style or Babylon-style slashing path would be simpler if verifiable WE is delayed.
7. **Delegated BTC stake**, and how rewards in AI3 are split.
8. **Pre-AIP-3 MVP ciphertext mirroring.** Sizing the genesis operator cap for mirroring ciphertexts in the Data Domain prior to AIP-3 data segments (avoiding permanent consensus-block bloat and early sector expiry; research proposal Section 7.4).
9. **Insurance and caps.** Whether, and how much, the accumulated insurance may count toward caps or lower `margin` in AIP-4.
10. **Enabling the `Bridge` option.** Which independent WE bridge qualifies, the criteria for enabling it, and whether its deposit can be prepared at registration for a deposit that may never be made.
11. **Bridge denominations and capacity.** Limits on deposit sizes would limit stake sizes `V`.
12. **Mempool policy of the slashing package.** PoC-6 checked consensus only. Open: confirming on Bitcoin Core (regtest, then signet) that the zero-fee v3 `tx_slash` with its CPFP child is accepted as a package (`submitpackage`), that P2A at 240 sats and the Taproot burn output are standard, and that TRUC limits leave no pinning path; and re-checking whenever relay policy changes ([`aip-5-analysis/btc_stake_poc`](./aip-5-analysis/btc_stake_poc/)).

## References

- Research proposal Sections 5.4.4 (C+T), 6 (Data Domain), 7.2 (blob availability), 7.4 (measured constraints on writing and deletion).
- `aigg:staking:we-slash-btc:v1`, draft.
- AIP-2 (beacon challenges and Bitcoin timestamps), AIP-3 (retention predicates), AIP-4 (Data Domain), AIP-6 (blob ingestion and `Recoverable`), drafts.
- D. Tse, S. Vanjani, and J. Vesely, *Praxis: Practical Witness Encryption for NP*, IACR Cryptology ePrint Archive 2026/2971, 2026.
- E. N. Tas, D. Tse, F. Yu, and S. Kannan, [Babylon: Reusing Bitcoin Mining to Enhance Proof-of-Stake Security](https://arxiv.org/abs/2201.07946), 2022.
- J. Nick, T. Ruffing, and Y. Seurin, MuSig2: Simple Two-Round Schnorr Multi-Signatures, CRYPTO 2021; BIP-327.
- BIP-341 (Taproot), BIP-65 (`OP_CHECKLOCKTIMEVERIFY`), BIP-431 (Topology Restrictions for Pinning / TRUC v3 transactions).

---

## 中文摘要

**AIP-5：Data Domain 运营者的原生 BTC 质押，用见证加密执行罚没（草案）**

- **定位**：原来设想的 AIP-4 二期，单独成为一个提案；它是通用规范 `aigg:staking:we-slash-btc:v1` 在 Data Domain 上的部署，本提案只固定各项配置。AIP-4 不依赖它就能运行。它是整个系列中唯一押注通用 WE 的 AIP（后备是 BitVM 类验证）：完整形态依赖可验证 WE、AIP-3 与 AIP-6（`Recoverable` 数据段存放密文），只有 Autonomys 路径才依赖 AIP-2；在早期可采用**通用规范附录 A 的纯比特币挑战路径 + 默认 Burn 销毁模式**作为受限规模 MVP，在 AIP-2 之后（与 AIP-4 同时或在其后，不必等 AIP-3）先行上线，并与外部密码学团队联合攻关跨曲线可验证 WE。
- **质押输出与防钉死交易结构**：BTC 留在运营者自己的 Taproot 输出里，有两条路径：
  - 期满后由运营者取回的时间锁路径（期限约 6 个月）；
  - 罚没路径，需要运营者签名加 `P_slash` 签名，且只能花到注册时预签的 `tx_slash`。`tx_slash` 强制采用 **`nVersion = 3`（BIP-431 TRUC）** 与零基础手续费以免疫 CPFP 交易包钉死（package pinning）：输出一是默认的可证明不可花费 Taproot 销毁输出（NUMS 内部密钥挂 `OP_RETURN` 脚本叶，规避比特币标准策略对带金额裸 `OP_RETURN` 的拒收；若已有独立 WE 桥，治理可选择改为没收进桥存入地址），输出二是标准 P2A 锚点（240 sats）供单个 v3 子交易追加手续费。
- **加密的是部分签名，而不是密钥**：
  - `P_slash` 是 n 个仪式参与方的 BIP-327 双随机数 MuSig2 聚合公钥（若同一 `tx_slash` 同时登记两条路径，必须复用同一次签名会话生成的 `(R, s_i)`，严禁对同一交易产生两组不同随机数以免泄露 `P_slash` 私钥）；
  - 每方用 WE 加密自己对 `tx_slash` 的部分签名 `s_i`，附跨曲线可验证加密证明（证明密文对应满足 `secp256k1` 离散对数关系的有效 `s_i`），然后删除私钥与随机数；
  - 即使明文泄露，也只能销毁质押或把它转入保险账户，无法付给别人；公开密文配合链上 AI3 解密赏金也使违约者在 `Burn` 模式下无法通过封口费收买单一挑战者；
  - 信任假设：至少一方真的删除了私钥。
- **罚没语句（Autonomys 路径）**：
  - 从注册时的检查点 cp 起，有一条按 AIP-2 有效、每个 era 都按时写入比特币（AIP-2 第 6 节）的链；
  - 链上有 Data Domain 的 `OperatorDropped` 事件，并且已经过 domain 挑战期；
  - **带槽跨度的空间权重**：每个 era 结合出块数、经过的 drand 时隙跨度 `Δs(e)` 与 `solution_range` 推算的隐含空间 ≥ `θ`（0.5）× cp 时的空间（堵死少数算力分叉在首个未重定标 era 慢速凑满区块的漏洞），挡住“实时构建并加盖时间戳的少数分叉”。
- **两条罚没路径与分阶段演进**：
  - Autonomys 路径：由 Data Domain 判定剔除，依赖 AIP-2，覆盖所有对象，用于日常；
  - 比特币路径（通用规范附录 A）：运营者签名的收据加上比特币上的挑战与响应，30 天内有 3 次挑战在 `Δ_resp`（≥ 144 块）内未被响应，或者两张收据重复占用同一份质押额度，就满足罚没条件。配合默认 `Burn` 时完全只依赖比特币，适合在 AIP-2 上线后、不需要更多共识硬分叉与跨链桥，独立做 MVP 先行验证；
  - 两条路径同时启用时，密文数量翻倍。
- **计入上限与强制交接**：
  - 比特币上确认 6 块；运营者签名和可验证加密证明均已验证；密文所在的数据段已达到 `Recoverable`（早期受限 MVP 在 AIP-3 前由创世运营者集合镜像托管并通过取回挑战）；若选没收，桥存入及相应密文段也已 `Recoverable`；
  - 质押在 `T_end − M`（M 约 14 天）时停止计入；全网空间跌破 cp 时的 `θ_count`（0.7）时停止新增计入并启动 `T_handoff`（2 个 era）强制续期/交接窗口，逾期未完成交接则在空间仍高于 `θ` 时直接触发剔除。
- **默认销毁；可选没收进保险；绝不奖励**：
  - WE 桥是独立应用，不属于本系列；默认销毁只依赖比特币，有可用的桥时，治理可以为之后登记的质押启用没收进 Data Domain 保险账户，且仅在对象真正丢失时按规则赔付；
  - 诚实罚没靠固定的少量 AI3 解密赏金维持活性。
- **成本**：每个质押期 n 个罚没密文（以 Praxis 100-bit 安全参数计每个约 `7.88 GiB`），选择没收时另加桥存入所需的密文；完整形态放在 AIP-3 数据段，期满且未被罚没时通过 `OnRelease` 释放。
- **PoC-6（共识层已验证）**：质押输出、三方 MuSig2 聚合的 `P_slash`（WE 用模拟）、v3 `tx_slash`（Taproot 销毁输出加 P2A 锚点）、CPFP 子交易和时间锁路径，都用 libbitcoinconsensus（启用 Taproot）逐个输入验证；运营者签名后只能付给销毁和锚点，改输出、从质押里扣手续费、只用 2 方聚合、运营者伪造 `P_slash` 签名都会被拒；时间锁恰在 `T_end` 打开，key path 不可用。交易大小：`tx_slash` 174 vB，子交易 153 vB，合计 327 vB。交易池规则（TRUC、P2A、零手续费父交易按包转发）还需在比特币节点的 regtest/signet 上验证。
- **待定**：跨曲线可验证 WE（如 BN254 Praxis 与 `secp256k1` MuSig2 部分签名的衔接，正联合外部密码学团队攻关）；端到端证明与解密耗时（决定 M）；罚没判定放在 domain 还是共识层；`θ`、`θ_count`、`T_handoff` 与 W 的校准；附录 A 完整电路与 `Δ_resp` 校准；BitVM2 和 Babylon 的进展；委托质押；MVP 创世镜像规模上限；保险能否计入上限或降低余量；启用没收的条件及桥容量限制。
