# AIP-9: Post-Quantum Backup Keys for Accounts and Farmers, Registered Ahead of Need

| | |
|---|---|
| **AIP** | 9 (draft number) |
| **Title** | Post-quantum backup keys for accounts and farmers, registered ahead of need |
| **Author** | Jianming Liu |
| **Status** | Draft, not built; implementation paused 2026-12-08 ([status](./pq-analysis/README.md#0-where-things-stand)) |
| **Category** | Runtime, consensus, wallets |
| **Requires** | — (pairs with AIP-8 for history) |
| **Created** | 2026-12-08 |
| **Research and data** | [`pq-analysis/`](./pq-analysis/README.md), sections 1, 3 and 4; Delving Bitcoin, "Design for a Bitcoin cryptography upgrade" (2026-12-07) |

## Abstract

Accounts and farmers on Autonomys sign with sr25519 (Schnorr over Ristretto25519), and their public keys are on chain: an SS58 address is the public key. A quantum computer running Shor's algorithm, or a classical break of the discrete logarithm, turns every such public key into its private key. Keys can be rotated, but only while a signature still proves who is rotating: after a break, an sr25519 signature proves nothing, and a rotation can no longer be told apart from a theft.

AIP-9 lets every account and every farmer identity register, now, the hash of a post-quantum backup public key, authorized by an sr25519 signature while sr25519 is sound. It fixes in advance what happens when sr25519 is declared broken:

- by a **tripwire**, a bounty on a public key nobody holds;
- or by governance.

From then on, an account or farmer with a registered backup acts only through its backup key, and the plot of a farmer stays valid. The signature scheme is not fixed: the registration names it, with SHRINCS as the first candidate.

## Motivation

- **The window closes at the break, not before it.** Any rule for recovering from a broken key must rest on something registered while the key was still sound. This is the same reason as for AIP-8's hash commitments to history.
- **Public keys are already exposed.** Unlike Bitcoin's hashed addresses, every Autonomys account's public key is its address. There is no "unexposed" group to protect by default.
- **Farmers are identified by key.** A plot is derived from the hash of the farmer's public key, and blocks and votes are signed with it. A break would let anyone sign as any farmer: steal block rewards, or sign two blocks with an honest farmer's solution and have that farmer punished for equivocation.
- **The Bitcoin design leaves exposed coins open.** The Bitcoin cryptography-upgrade design adds a new output type with a post-quantum leaf and takes no stance on coins with exposed keys. Autonomys can do more, because its runtime can hold a registration per account.

## Specification

### 1. Backup key registration

- **Commitment.** `backup = H("aip9/backup" ‖ scheme_id ‖ pq_public_key)`, 32 bytes, with `H` = SHA-256 (see Rationale). `scheme_id` names the post-quantum signature scheme and its parameters:
  - `1`: SHRINCS (stateless or stateful);
  - `2`: SLH-DSA-SHA2-128s (FIPS 205);
  - further values by later AIPs.
- **Accounts.** `register_backup_key(backup)`, signed by the account with sr25519. It stores `Backup[account] = (backup, registered_at)`. A small deposit covers the storage.
- **Farmers.** `register_farmer_backup_key(farmer_public_key, backup, signature)`. The signature is the farmer key's sr25519 signature over `"aip9/farmer-backup" ‖ genesis_hash ‖ backup`, and any account may submit the call. It stores `FarmerBackup[hash(farmer_public_key)] = (backup, registered_at)`.
- **Changes are delayed.** A change to or removal of a registered backup takes effect `T_b` after it is submitted (proposed: 30 days). The registered backup key can cancel the pending change with a post-quantum signature. Without the delay, an attacker who broke sr25519 privately, before any tripwire, could replace a victim's backup and then rescue the account as its own.
- **No change after a trip.** Once emergency mode starts (Section 3), registrations and pending changes are frozen; pending changes that had not taken effect are dropped.
- **Wallets** SHOULD derive the backup key deterministically from the same seed, so that a restored wallet can recreate it, and SHOULD register it by default.

### 2. Tripwire on sr25519

- **Tripwire key.** `P_trip = hash_to_ristretto255("aip9/sr25519-tripwire/v1")` (RFC 9380). Nobody knows its private key.
- **Claim.** `claim_sr25519_tripwire(signature)`, a signed call. It succeeds if `signature` is a valid sr25519 signature by `P_trip` over `"aip9/sr25519-tripwire/claim" ‖ genesis_hash ‖ claimant account`. Binding the message to the claimant keeps an observer from copying a claim from the transaction pool. The first valid claim is paid a bounty held by the runtime and starts emergency mode.
- **Governance** can also start emergency mode (a root call), for a break known from evidence that does not trip the tripwire.
- **The tripwire is not a defense.** A patient attacker will not claim it. It gives a breaker who is willing to report an unambiguous, verifiable way to do so, and it fixes the consequences in advance.

### 3. Emergency mode

From the block that starts emergency mode:

- **Accounts with a registered backup.**
  - sr25519 signatures by the account are no longer accepted.
  - The account acts through `rescue(pq_public_key, call, pq_signature)`, an unsigned call. It is valid if `H("aip9/backup" ‖ scheme_id ‖ pq_public_key)` equals the account's registered backup, and if `pq_signature` signs `"aip9/rescue" ‖ genesis_hash ‖ account ‖ nonce ‖ call`. Fees are taken from the account.
  - The first useful calls are transfers to a new account, and registering a new account's backup without delay.
  - By registering, the owner opted in to this rule.
- **Farmer identities with a registered backup.**
  - Solutions keep the farmer's public key, so plots and sector identities stay valid.
  - The block and vote signatures, and the reward signature, are post-quantum signatures by the registered backup key instead of sr25519. The header carries the backup public key once per farmer and era; nodes cache it.
  - No replotting is needed.
- **Accounts and farmers without a backup.** AIP-9 takes no stance on whether they are frozen, kept spendable, or given another recovery path. That is a separate governance decision, as in the Bitcoin design.
- **Other schemes.** Node identities (libp2p ed25519) rotate without on-chain state and need no backup. drand (AIP-2) and witness encryption (AIP-4, AIP-5) are out of scope; see [`pq-analysis`](./pq-analysis/README.md).

### 4. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `T_b` (delay of a backup change) | 30 days | long enough for an owner to notice and cancel |
| Deposit per registration | about the storage cost of 64 bytes | refunded on removal |
| Tripwire bounty | set by governance | large enough to make reporting worth more than staying quiet for some breakers |
| First scheme | SHRINCS | stateful signatures suit farmers; SLH-DSA-SHA2-128s as a standardized fallback |

## Rationale

- **Register a hash now, sign with the key later.** Before a break, a backup costs 32 bytes of state and one sr25519 signature, and the post-quantum key is never used. Its signatures are only needed after a break, when their size matters less than their existence.
- **SHA-256 for the commitment.** The commitment must outlive the break of sr25519, and SHRINCS and SLH-DSA-SHA2 rest on SHA-256 alone. Using the same hash keeps the post-quantum path dependent on one assumption. AIP-8's roots use BLAKE3; whether to align them is AIP-8's open question 5.
- **The scheme is named, not fixed.** The Bitcoin design gives this reason: parameters chosen on a compressed timeline might later be found insecure. `scheme_id` allows a new scheme without a new registration mechanism.
- **SHRINCS first.** The Bitcoin design states that SHRINCS rests on SHA-256 only. Its signatures are at most 5,777 bytes stateless and as small as 548 bytes stateful, against 7,856 bytes for SLH-DSA-SHA2-128s, with 48-byte keys. Farmers sign one block or vote per win, so a stateful signer suits them, provided the farmer software keeps the state reliably.
- **Hybrid signatures not required.** The Bitcoin design offers hybrid SHRINCS + P-521 as a safeguard against faulty post-quantum implementations. Before a break, Autonomys accounts keep signing with sr25519 and the backup is unused, so there is no window in which a faulty post-quantum signer alone protects funds. After a break, elliptic curves add nothing.
- **A delay on changes.** It protects backups from an attacker who breaks sr25519 before anyone trips the tripwire. Owners lose nothing but the ability to change their backup instantly.
- **Opt-in consequences.** Only accounts that registered a backup lose sr25519 in emergency mode. Accounts without one are not touched by this AIP.

## Backward compatibility

- **Runtime upgrade:** the registration calls and storage, the tripwire, emergency mode, `rescue`, and post-quantum verification of the named schemes.
- **Client:** in emergency mode, nodes verify post-quantum block, vote and reward signatures; farmers sign with the backup key.
- **Wallets:** derive, register and back up the post-quantum key.
- Before emergency mode, nothing changes for accounts or farmers that do not register.

## Security considerations

- **Before a break**, AIP-9 adds storage and calls only; sr25519 remains the only signature in use.
- **An attacker who breaks sr25519 quietly** can steal from accounts without a backup, and from accounts with one until emergency mode starts. Once it starts, the backup key controls the account. Accounts whose backups the attacker tried to replace are protected by `T_b`, provided emergency mode starts within `T_b` of the first such attempt. Monitoring for unexpected backup changes gives warning.
- **Stateful signature misuse.** Reusing a SHRINCS state can leak the key. Farmer software MUST persist the state before releasing a signature, and SHOULD use the stateless mode after a restore.
- **Tripwire claims** cost one sr25519 verification each and cannot be copied from the transaction pool.
- **Scheme risk.** A post-quantum scheme found weak after registration is replaced by registering a backup under another `scheme_id`, before a break; after a break, only the registered scheme is available. Wallets MAY register under two schemes by committing to both keys (a later extension).

## Costs

| Item | Cost |
|---|---|
| Registration | 32 bytes of commitment plus bookkeeping per account or farmer; one sr25519 signature |
| Tripwire | one stored public key and bounty; one sr25519 verification per claim |
| In emergency mode, per slot (1 block + about 9 votes, about 10 signatures) | SHRINCS stateful about 5.5 KB, stateless up to about 58 KB; SLH-DSA-SHA2-128s about 79 KB. Figures from the Bitcoin design's sizes, not measured here |

## Reference implementation (plan)

Nothing is built yet.

1. `pallet-pq-backup` (or part of `pallet-subspace` for farmers): registration, delayed changes, the tripwire, emergency mode, `rescue`.
2. Signature verification for SHRINCS and SLH-DSA in the runtime: native host functions, and weights measured in Wasm as in PoC-5.
3. Farmer and node: post-quantum block, vote and reward signatures in emergency mode.
4. A development-chain test: register, trip the tripwire with a test key, rescue an account, and keep farming with a backup key on an existing plot.

## Open questions

1. The fate of accounts and farmers without a backup in emergency mode.
2. SHRINCS's independent cryptanalysis and its relation to FIPS 205; whether hardware signers support its parameters.
3. `T_b`, the deposit and the bounty.
4. Whether one registration may commit to keys of two schemes.
5. Multisig and proxy accounts: how their backups are defined.

## 中文摘要

- **问题**：账户和农民都用 sr25519 签名，公钥就在链上（地址即公钥）。Shor 算法或离散对数的经典攻破会让每个公钥变成私钥。密钥可以轮换，但前提是签名还能证明是谁在轮换；攻破之后，sr25519 签名证明不了任何事，轮换和盗窃就分不开了。
- **做法**：
  - **登记**：现在就让每个账户和农民身份用 sr25519 签名登记一个抗量子备份公钥的哈希，`H("aip9/backup" ‖ scheme_id ‖ pq_public_key)`，用 SHA-256，32 字节。签名方案由 `scheme_id` 指明，首选 SHRINCS，备选 SLH-DSA-SHA2-128s。
  - **延迟生效**：更改备份需延迟 `T_b`（建议 30 天）才生效，原备份密钥可以取消，以防攻击者悄悄攻破后替换备份。
  - **sr25519 绊线**：用哈希到曲线生成一个没人有私钥的公钥 `P_trip`，谁能用它对"领取者账户"签名，谁就领走赏金，并开启应急模式。治理也可以开启应急模式。
  - **应急模式**：已登记备份的账户不再接受 sr25519 签名，只能通过 `rescue` 用备份密钥操作；已登记备份的农民，解里仍用原公钥（绘图不变、无需重绘），区块、投票和奖励签名改由备份密钥签出。未登记的账户如何处理不在本 AIP 范围内，与比特币方案一样，留给治理另行决定。
- **参考**：Delving Bitcoin 上的比特币密码升级设计（2026-12-07）。借鉴了其中的绊线、"现在部署、以后停用并事先写明"、方案不定死、优先只依赖哈希的 SHRINCS。不同之处：我们的公钥都已暴露，所以增加了事先登记和延迟生效；混合签名不是必需的，因为攻破前备份密钥不被使用。
- **成本**：每个账户或农民 32 字节加一次签名；应急模式下每个 slot 的签名开销，SHRINCS 有状态约 5.5 KB，无状态最多约 58 KB（按帖子给出的大小估算，未实测）。
- **尚未实现**；待定：未登记者的处理、SHRINCS 的独立分析、各参数取值、双方案登记、多签和代理账户。
