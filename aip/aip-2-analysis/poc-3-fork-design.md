# PoC-3 fork design: AIP-2 in code

| | |
|---|---|
| **Covers** | [AIP-2](../aip-2-beacon-challenges-draft.md): replacing proof of time with drand challenges, Bitcoin anchors, and Bitcoin timestamps |
| **Builds on** | the shadow mode in [`shadow/`](./shadow/) (real drand, Bitcoin, and mainnet slot data) |
| **Status** | Design, 2026-12-05. Step 1 (`sp-beacon`, `sp-bitcoin-anchor`) and step 2 (`sc-beacon` with gossip, `sc-bitcoin-follower`) built (Section 12) |
| **Code base** | this repository at `1b94fb0d0`. Line numbers below refer to that commit |

This document turns AIP-2 into a code-level plan for the PoC-3 fork: which crates and functions change, what is new, how activation works, and how it is tested. It also proposes answers to AIP-2's two remaining open questions (Section 10) and lists the changes to AIP-2 that the design needs (Section 11).

Bitcoin is followed through a validating Bitcoin node over Bitcoin Core's RPC and ZMQ interfaces. Embedding a Bitcoin node in the Autonomys client (for example subcoin) is kept as an alternative behind the same interface and is not part of this PoC.

## 1. Where proof of time is today

Proof of time is entangled in more places than AIP-2's plan lists. The survey found eight areas.

| Area | Main locations | What depends on PoT |
|---|---|---|
| Challenge derivation | `subspace-core-primitives/src/pot.rs:278` `PotOutput::derive_global_randomness`; `src/lib.rs:111` `Randomness::derive_global_challenge` | `subspace-verification/src/lib.rs:255` (`verify_solution_with_pos_seed`, the single verification choke point); farmer RPC `sc-consensus-subspace-rpc/src/lib.rs:468`; `pallet-subspace/src/lib.rs:894` (`BlockRandomness`); domains `sp-domains/src/lib.rs:284` and `domain-operator/src/bundle_producer_election_solver.rs:72` |
| Header formats | `sp-consensus-subspace/src/digests.rs:20` `PreDigest::V0 { slot, solution, pot_info }`, :58 `PreDigestPotInfo`; `src/lib.rs:51` `SubspaceJustification::PotCheckpoints`; `src/lib.rs:153` `ConsensusLog::{PotSlotIterations, PotParametersChange}`; `src/lib.rs:180` `Vote::V0 { proof_of_time, future_proof_of_time }` | SCALE-encoded consensus formats in headers, justifications (archived, `must_be_archived`) and the `vote` extrinsic |
| PoT crates | `subspace-proof-of-time` (AES prove/verify); `sc-proof-of-time` (`PotSourceWorker`, timekeeper, gossip `/subspace/subspace-proof-of-time/1`, `PotVerifier`, `start_slot_worker`) | dependents: `sc-consensus-subspace`, `subspace-service`, `subspace-node` (domain slot stream, `commands/run/domain.rs:519`) |
| Slot timing | `sc-proof-of-time/src/lib.rs:74-115`: slots come from the PoT stream, the worker claims `slot − BLOCK_AUTHORING_DELAY` | there is **no wall-clock slot source and no future-block check**; the verifier estimates "now" from the sync target (`verifier.rs:483`) |
| Verification | `sc-consensus-subspace/src/verifier.rs:238-338` (checkpoint verification, sampled during sync), `block_import.rs:403-492` (seed and output continuity) | `VerifySolutionParams.proof_of_time` (`subspace-verification/src/lib.rs:186`) |
| Runtime | `pallet-subspace` config :183-200 (`BlockAuthoringDelay`, entropy injection), storage :510-521 (`PotSlotIterations`, `PotEntropy`, `BlockRandomness`), call `set_pot_slot_iterations` :627, `do_initialize` :894-1022, `check_vote` :1385-1600; host function `PotExtension` / `is_proof_of_time_valid` (`sp-consensus-subspace/src/lib.rs:424-530`, implemented in `subspace-service/src/lib.rs:271-386`); `pallet-domains/src/lib.rs:2344` `check_slot_and_proof_of_time`; runtime API `pot_parameters` | runtime, host function and node change together |
| Fork weight | `subspace-verification/src/lib.rs:199` `calculate_block_fork_weight = SolutionRange::MAX − solution_range`; `block_import.rs:656-756` (cumulative weight in aux, `ForkChoiceStrategy::Custom`) | persisted cumulative `u128` |
| Archiving depth | verifier rejects broadcast blocks deeper than `K` = 100 (`verifier.rs:424`); archiver refuses forks past the archived block (`archiver.rs:1236`) | anchor replacement must stay within `K` |

The farmer is already decoupled: it receives only `SlotInfo { slot_number, global_challenge, solution_range, voting_solution_range }` (`subspace-rpc-primitives/src/lib.rs:98`). **Farmers and plots need no change.**

There is no drand, Bitcoin, or beacon code in the node. The quicknet BLS verifier written for the SP1 measurement (`drand_sp1/program/src/verify.rs`, `bls12_381` 0.8) is the starting point for the native verifier.

## 2. Approach

- **Version the formats; keep the old path for history.** Blocks before activation keep `PreDigest::V0` and are verified exactly as today. Blocks from activation on use a new `PreDigest::V1`. Every dispatch is on the pre-digest version, so no code needs to know the activation height to verify a block.
- **Keep PoT verification, drop PoT production.** Syncing nodes must still verify about 10.7 million pre-fork blocks. The `PotVerifier` and checkpoint verification stay, used only for `V0` blocks (already sampled during sync). The timekeeper, PoT gossip, `PotSourceWorker`, and entropy injection stop at activation and are removed in a later cleanup release, once a checkpoint after activation lets fresh nodes skip pre-fork PoT verification.
- **One new slot source.** A wall-clock slot stream replaces `PotSlotInfoStream`. It emits slot `s` when its inputs (beacon entry and confirmed anchor) are available, so the slot worker, the farmer RPC, and the domain operator keep their shape.
- **Challenge as an input to verification.** `VerifySolutionParams` takes a precomputed `global_challenge` instead of `proof_of_time`. Callers derive it from whichever pre-digest version they hold. This is the one interface change that touches every caller, and it isolates `subspace-verification` from both PoT and beacon types.

## 3. New and changed crates

### 3.1 New crates

| Crate | `no_std` | Contents |
|---|---|---|
| `sp-beacon` | yes | `BeaconEntry { round: u64, signature: [u8; 48] }`; `BeaconParameters { chain_hash, public_key: [u8; 96], genesis_time, period }`; `round_for_slot`; `verify_entry` (RFC 9380 hash to G1, one pairing check); `derive_global_randomness(σ, anchor_hash)`. Shared by node, runtime (through a host function) and verifiers |
| `sp-bitcoin-anchor` | yes | `BtcHeader` (80 bytes), `median_time_past`, `anchor_height(headers, T(r), Δ)`, `is_confirmed(anchor, tip, k)`, the anchor rule's check given a header range; the `OP_RETURN` commitment format (Section 8); the header-chain rules (retargeting, work, header checks), transaction parsing and Merkle branches, which `pallet-bitcoin-timestamps` uses. Pure functions over header slices, tested against the shadow-mode replay |
| `sc-beacon` | no | drand client: polls several HTTP relays (`/{chain_hash}/public/{round}` and `/latest`) and subscribes where relays support it; verifies and caches entries by round; re-gossips on a notification protocol `/autonomys/beacon/1`; exposes `BeaconSource::entry(round)` and a stream of new rounds |
| `sc-bitcoin-follower` | no | the `BitcoinFollower` interface (Section 5) with the Bitcoin Core RPC and ZMQ backend and a header-only backend; a header store covering at least `Δ` + 12 h behind the tip plus every anchor used by an unarchived block; the anchor-checkpoint table (Section 7) |
| `pallet-bitcoin-timestamps` | yes | a Bitcoin header relay in the runtime and the timestamp extrinsic (Section 8) |
| `aip2-relayer` (binary) | no | posts era commitments to Bitcoin and submits their proofs (Section 8) |

### 3.2 Changed crates

**`sp-consensus-subspace`**

- `digests.rs:20`: add `PreDigest::V1 { slot, solution, beacon: BeaconEntry, anchor: AnchorRef }` with `AnchorRef { height: u32, hash: BlockHash }` (Section 11, item 1). Accessors return an enum `ChallengeInput::{Pot(PotOutput), Beacon(BeaconEntry, AnchorRef)}`; `pot_info()` stays for `V0`.
- `extract_subspace_digest_items` (`digests.rs:416-571`): for `V1` blocks, `pot_slot_iterations` and `pot_parameters_change` must be absent. Add `CompatibleDigestItem::beacon_parameters_change` for an emergency key rotation (AIP-2 open question 1).
- `lib.rs:51` `SubspaceJustification`: no new variant. `V1` blocks carry no justification; their anchor is in the pre-digest, so the archive keeps it (Section 7).
- `lib.rs:180` `Vote`: add `Vote::V1 { …, beacon: BeaconEntry, anchor: AnchorRef }` without the PoT outputs.
- Host functions: add `BeaconExtension::verify_beacon_entry(round, signature) -> bool` (BLS is too slow in Wasm). `PotExtension` stays for pre-fork votes and bundles in flight at activation and is removed with PoT.
- Runtime API: `SubspaceApi` version 3 adds `beacon_parameters() -> Option<BeaconParameters>` and `beacon_activation() -> Option<Activation { block: BlockNumber, t_fork: u64 }>`. `pot_parameters()` returns the last parameters until cleanup.
- `ChainConstants`: `block_authoring_delay` keeps its pre-fork meaning for `V0` blocks; `V1` blocks ignore it (Section 4.4).

**`subspace-core-primitives` and `subspace-verification`**

- `VerifySolutionParams { global_challenge: Blake3Hash, solution_range, piece_check_params }` replaces `proof_of_time` (`subspace-verification/src/lib.rs:186`). `verify_solution_with_pos_seed` (:231) stops deriving the challenge (:255).
- `global_challenge_v1(σ, anchor_hash, s) = blake3("autonomys-beacon-challenge-v1" ‖ σ ‖ anchor_hash ‖ s_le)` in `sp-beacon`. The existing `Randomness::derive_global_challenge` stays for `V0`.
- `calculate_block_fork_weight` (:199) gains a version argument: `V0` keeps `SolutionRange::MAX − solution_range` (with its `testing` case); `V1` uses `(2^96 − 1) / max(solution_range, 1)`.

**`sc-consensus-subspace`**

- `slot_worker.rs`: `on_proof` (:233) becomes `on_slot(slot, ChallengeInput)`; `claim_slot` (:360) drops the PoT checks and justification rebuild (:407-485) for `V1`, reads the beacon entry and anchor for its slot from the slot source, derives the challenge, and builds `PreDigest::V1`. `create_vote` (:798) builds `Vote::V1`. `NewSlotInfo.proof_of_time` (:120) becomes `global_challenge`, which also simplifies the RPC.
- `verifier.rs`: for `V1` headers, a wall-clock future check (Section 4.3), `verify_entry` on the beacon, the anchor check against the follower (Section 6), and `verify_solution` with the derived challenge. The PoT branch (:181-338) runs only for `V0`.
- `block_import.rs`: the PoT continuity checks (:403-492) run only for `V0`. For `V1`: slot strictly increasing; the first `V1` block's slot is at least `s_fork` and its parent is the activation block (Section 4); round equals `round_for_slot(slot)`; per-version fork weight at :656-683. Blocks whose inputs are missing go to the holding queue (Section 4.3) rather than failing.
- New `holding_queue.rs` in the import queue.
- `archiver.rs`: unchanged except that the follower is told each newly archived block (Section 7).

**`sc-consensus-subspace-rpc`**: `subscribe_slot_info` (:405-492) forwards `NewSlotInfo.global_challenge` directly. The farmer-facing `SlotInfo` is unchanged.

**`sc-proof-of-time`**: `PotSourceWorker` stops producing and gossiping after the activation block and stops the timekeeper. `PotVerifier` stays.

**`subspace-service`**: wires `sc-beacon`, `sc-bitcoin-follower`, the slot source, and `BeaconExtension` (next to `SubspaceExtensionsFactory`, `lib.rs:271`); registers the beacon gossip protocol next to the PoT one (:903); passes the new slot stream to the slot worker (:1273) and to domains (:1354).

**`subspace-node`**: new options `--bitcoin-rpc-url`, `--bitcoin-rpc-cookie` (or user and password), `--bitcoin-zmq` (`hashblock` endpoint), `--bitcoin-header-only`, `--drand-relay` (repeatable); `--timekeeper` becomes a no-op after activation with a warning. The domain slot stream (`commands/run/domain.rs:519`) maps the new slot stream.

**`pallet-subspace`**

- New storage `BeaconActivation` (block number `N`, `t_fork`), set by a root call; `BeaconParams`.
- `do_initialize` (:814): for `V1` blocks, `BlockRandomness = sp_beacon::derive_global_randomness(σ, anchor_hash)` (:894); skip entropy collection and injection and the `PotSlotIterations` and `PotParametersChange` logs (:910-1022); record the block's `AnchorRef` in a bounded `RecentAnchors` map (height → hash, kept for at least `K` blocks).
- `check_vote` (:1385): for `Vote::V1`, verify the beacon through `BeaconExtension`, require the anchor to be in `RecentAnchors` or equal to the parent's, and derive the challenge; drop the future-PoT check (:1556-1584).
- `set_pot_slot_iterations` is rejected after activation.

**Domains (`sp-domains`, `pallet-domains`, `domain-operator`)**

- `ProofOfElection` (`sp-domains/src/lib.rs:270`) gets a V1 with `beacon: BeaconEntry` and `anchor: AnchorRef` instead of `proof_of_time`; the VRF challenge uses `global_challenge_v1`.
- `check_slot_and_proof_of_time` (`pallet-domains/src/lib.rs:2344`) checks the beacon by the host function and the anchor against `RecentAnchors`.
- `BlockSlot::future_slot` (`subspace-runtime/src/lib.rs:914`) keeps adding `BlockAuthoringDelay` before activation; after activation the bundle slot window is `[parent_slot, parent_slot + MAX_BUNDLE_LOOKAHEAD]` with a new constant equal to today's delay (4), so bundle timing does not change.

**Runtimes (`subspace-runtime`, `subspace-test-runtime`)**: wire the above; `SubspaceApi` version 3; add `pallet-bitcoin-timestamps`. The test runtime keeps its 2 s slots, which AIP-2's slot mapping must then use (one round per 1.5 slots); the PoC uses a test beacon period of 2 s instead (Section 9.1).

## 4. Activation and slots

### 4.1 Parameters

Activation is set by a runtime upgrade well ahead of time:

- **`N`**, the last proof-of-time block;
- **`t_fork`**, the start time of the first beacon slot, a multiple of 3 s after drand genesis, chosen so that block `N` is expected about 10 minutes before `t_fork`.

`s_fork = slot(N) + 1`, read from block `N`'s pre-digest. So the slot numbers continue (AIP-2 Section 2), and both nodes and verifiers can compute `s_fork` from the chain itself.

### 4.2 Transition

- Block `N + 1` must be `V1` and its slot must satisfy `slot ≥ s_fork`. Blocks `≤ N` must be `V0`. A `V0` block above `N` or a `V1` block at or below `N` is invalid.
- Producers stop proving at block `N`. If block `N` arrives before `t_fork`, the chain pauses until `t_fork`; at the 10-minute margin that is a planned, announced pause.
- If block `N` arrives late, after `t_fork`, the first `V1` slot is the current wall-clock slot `s_fork + ⌊now − t_fork⌋`. Slot numbers skip forward by the delay, which is harmless.
- **Competing branches across `N`.** Two branches with different blocks `N` have different `s_fork` values. That is fine: each branch derives its own `s_fork`, and fork weight compares them as usual. Two branches sharing block `N` share `s_fork`.
- **First era after the fork.** Wall-clock slots run 1.6% faster than PoT slots (shadow mode), so block production rises by about 1.6% until the next era adjustment. No special handling is needed. If `N` is chosen as an era's last block, the first post-fork era is clean for measurement.

### 4.3 Slot clock, holding queue, and future blocks

- **Slot source.** `t(s) = t_fork + (s − s_fork)`. A timer fires at each slot start. The source emits slot `s` to the slot worker, the farmer RPC, and the domain operator once it has `σ_{r(s)}` and a confirmed `anchor(r(s))`. Otherwise it waits for whichever is missing. After an outage it does not skip: it emits every past slot above the best block's slot, in order, as its round arrives (catch-up authoring, AIP-2 Section 1).
- **Future blocks (`MAX_DRIFT` = 2 s).** A `V1` block whose slot starts more than 2 s after the local clock is held until it is not, as BABE does, rather than rejected. It is dropped if it would still be early after 30 s (a skewed producer).
- **Holding queue.** A block whose beacon entry or anchor headers are missing is held, keyed by slot. Limits: 512 blocks in total, 32 per peer, 10 minutes per block. A new beacon entry, a new Bitcoin tip, or a clock tick re-checks the queue. Overflow drops the highest slots first. A block that only lacks inputs is never reported as bad to the peer set.
- **Sync.** During major sync (`V1` blocks far behind the tip) the beacon entries are fetched in bulk from relays by round and the Bitcoin headers are already local, so sync does not wait per block.

### 4.4 `BLOCK_AUTHORING_DELAY`

PoT used the delay to pipeline proving. With a beacon, a producer authors for slot `s` as soon as it has `σ_{r(s)}`, the anchor, and a solution (AIP-2 Section 7). For `V1` blocks the slot worker claims the current slot directly, `pending_solutions` is keyed by the current slot, and the future-PoT fields go away. The constant remains only for `V0` blocks and for the bundle window (Section 3.2, domains).

## 5. Bitcoin follower

### 5.1 Interface

```rust
pub trait BitcoinFollower: Send + Sync {
    /// The follower's best valid chain: height and hash of the tip.
    fn best_tip(&self) -> Option<(u32, BlockHash)>;
    /// The header at `height` on the best chain.
    fn header_at(&self, height: u32) -> Option<BtcHeader>;
    /// The header with `hash`, on the best chain or not, if known.
    fn header_by_hash(&self, hash: &BlockHash) -> Option<(u32, BtcHeader)>;
    /// Whether the backend validates blocks in full (Section 10.1).
    fn is_validating(&self) -> bool;
    /// Competing branches with work, for split detection (Section 10.2).
    fn chain_tips(&self) -> Vec<ChainTip>;
    /// New best tips, including reorganizations (old and new tip).
    fn subscribe(&self) -> TipStream;
}
```

The anchor rule itself is in `sp-bitcoin-anchor` and takes header slices, so the same code runs in the node, the runtime header relay, and a SNARK.

### 5.2 Backends

| Backend | Validates | How | Use |
|---|---|---|---|
| **Bitcoin Core (default)** | yes | RPC `getblockchaininfo`, `getblockhash`, `getblockheader` (verbose for `mediantime`, which cross-checks the local MTP computation), `getchaintips`; ZMQ `hashblock` for new tips, with a 10 s RPC poll as fallback. Pruned nodes are fine (`prune=550`); headers are kept in full | block producers and full nodes |
| **Header-only** | no | Bitcoin P2P `getheaders` from several peers, most cumulative work, PoW and difficulty checks; or headers from `pallet-bitcoin-timestamps` | light clients, verifiers, non-authoring nodes that accept AIP-2's stated risk |
| **Embedded (later)** | yes | an in-process Bitcoin node such as subcoin | not in this PoC |

Bitcoin Core is local or remote; a remote node is a trust choice the operator makes (Section 10.1). The follower checks at start that Core is past initial block download and that its chain includes the anchors of the local chain's unarchived blocks.

### 5.3 Header store

The follower keeps headers from `Δ` + 12 h below the tip (about 100 headers) to the tip, plus every header used as an anchor by an unarchived block, plus the anchor checkpoints of archived blocks (Section 7). MTP needs the 11 headers ending at the queried height. The store is persisted in the node's aux database so that a restart does not wait for the backend.

## 6. Anchor checks and reorganizations

### 6.1 Producing

For slot `s`, round `r = r(s)`: `h = anchor_height(T(r), Δ)` on the follower's best chain; require `best_tip.height ≥ h + k − 1`; put `AnchorRef { h, hash(h) }` into the pre-digest.

### 6.2 Verifying an unarchived block

- `header_by_hash(anchor.hash)` is on the best chain at `anchor.height`;
- `MTP(h) > T(r) − Δ` and `MTP(h − 1) ≤ T(r) − Δ` (the lowest such height);
- the best tip is at least `k − 1` blocks above it.

If the node's headers do not reach that far yet, the block is held (Section 4.3). If the anchor is on a different branch from the node's best Bitcoin chain, the block is **invalid for this node**, but the verdict is not cached as permanently bad: a later Bitcoin reorganization could make it valid again, so the block is dropped and may be fetched again.

### 6.3 When Bitcoin reorganizes

The follower's `TipStream` reports reorganizations. On a reorganization of depth `d`:

1. For every unarchived Autonomys block on the best chain (within `K` = 100), check whether its anchor is still on the best Bitcoin chain at its height. Anchors are usually about 19 blocks deep, so almost always nothing is affected.
2. If a block `B` is affected, mark `B` and its descendants invalid in the import pipeline. The best Autonomys chain moves to `B`'s parent's best valid descendant (in practice `B`'s parent), and the slot worker rebuilds from there with the new anchor. This uses Substrate's existing ability to revert unfinalized blocks; the archiver is not involved because `B` is above the archiving point.
3. If an affected block is archived, do nothing to it (Section 7).

With `k` = 3 the expected rate of step 2 is about 10^-7 per anchor (AIP-2 Section 3), so it is a correctness path that tests exercise on regtest, not an operational one.

## 7. Anchor checkpoints for archived blocks

**What the checkpoint is.** Every `V1` block's pre-digest contains its anchor's height and hash (Section 11, item 1). When the block is archived, its header, and so its anchor, becomes part of the archived history. **The checkpoint is the anchor recorded in the archived header.** No separate storage is needed; this is why the pre-digest carries the hash and not only the height.

**Verifying archived blocks (sync and fresh nodes).**

- If the anchor is on the node's best Bitcoin chain, check it as in Section 6.2, without the confirmation-depth condition.
- If it is not (Bitcoin replaced it after the block was archived), accept it if the node can obtain a **stale-anchor proof**: the Bitcoin headers from a common ancestor on the best chain to the anchor, with valid proof of work at the difficulty the ancestor implies, and the anchor rule holding on that branch. Nodes serve such proofs to peers on request (a request-response protocol `/autonomys/stale-anchor/1`), and the follower keeps the headers of any stale anchor it has seen in its checkpoint table.
- A block whose anchor is neither on the best chain nor provable is held, not rejected, until a peer supplies the proof.

**Why this is enough.** The anchor's job is unpredictability (AIP-2 Section 3): a replaced Bitcoin block still carried real proof of work and could not be foreseen. The stale-anchor proof shows exactly that. Autonomys already refuses forks below its archiving point (`verifier.rs:424`, `archiver.rs:1236`), so archived anchors are final for Autonomys.

**Light clients and SNARKs.** A verifier of history checks the same rule. For eras whose anchors are all on the best chain (expected to be every era), the proof is the header chain it already follows.

## 8. Bitcoin timestamps

### 8.1 Commitment

Once per era, for the era's last block at the archiving point, a 72-byte `OP_RETURN` (AIP-2 Section 6): `AIP2` ‖ genesis hash prefix (4) ‖ block number (8, little-endian) ‖ block hash (32) ‖ latest archived segment header hash prefix (24). `sp-bitcoin-anchor` encodes and parses it.

### 8.2 Runtime: `pallet-bitcoin-timestamps`

- **Built** in [`crates/pallet-bitcoin-timestamps`](../../crates/pallet-bitcoin-timestamps), wired into `subspace-runtime`, with the reward and pruning below, reverting timestamps whose Bitcoin block is reorganized away (reorganizations limited to 144 blocks), and benchmarked weights (implementation plan, Section 7). The relayer is built too (Section 8.3).
- **Header relay.** The pallet keeps a Bitcoin header chain from a checkpoint fixed at activation: anyone submits headers (`submit_headers`, unsigned, fee-free but rate-limited by requiring that each batch extend the stored best chain by at least one header). It checks proof of work, difficulty retargeting, and MTP, keeps the most-work branch, and prunes headers older than 4,032 blocks except those referenced by recorded timestamps. Babylon's Bitcoin light client module is the model. This relay is header-only; it is used for timestamps, not for anchors, which nodes check against their own follower.
- **`submit_timestamp(era, tx, merkle_proof, block_hash)`**, unsigned. It checks that the block is on the stored chain with at least 6 confirmations, that the Merkle proof includes `tx`, that `tx` has the commitment for the era's block (number and hash match the canonical chain), and records `Timestamps[era] = (btc_height, btc_hash, MTP)`. It pays the fixed reward from the treasury to the reward address in an extra output tag of the commitment, first valid proof only. `ValidateUnsigned` rejects duplicates for a recorded era.
- **Timeliness** (`MTP ≤ T(end of era) + S`) is recorded but not enforced by the runtime; it is evaluated by fresh nodes, light clients, and verifiers (AIP-2 Section 6). A runtime API `timestamps(from_era, to_era)` serves them.

The reward recipient is in the Bitcoin transaction itself: the key of the first Taproot output after the commitment, read as an account. (Alternatively, the extrinsic's signer is paid; that makes front-running the proof submission trivial, so it is not used.)

- **Which output.** The plan was the change output's key, which costs nothing extra. That key is a Bitcoin wallet key, though, and nobody holds an sr25519 secret key for the Autonomys account with the same 32 bytes, so that reward could never be spent.
- **What the relayer does.** It adds a Taproot output to the reward account's own public key, at the 330-sat dust limit. Bitcoin can never spend it. It costs 43 vB and 330 sats more, about two thirds of a commitment's normal-time cost ([`timestamp_fees`](./timestamp_fees/)).
- **To keep the cheaper variant,** the pallet would need another way to claim the reward, for example a signature by the change key.

### 8.3 Relayer

`aip2-relayer` runs next to a node and a Bitcoin Core wallet. Built in [`crates/aip2-relayer`](../../crates/aip2-relayer).

1. Relays the headers the pallet lacks, from where its chain and Bitcoin Core's meet, up to 500 per step.
2. For each era whose last block is 100 blocks deep (the archiving point) and that has no timestamp, builds the commitment from the era end the pallet recorded (`EraEnds`).
3. Funds, signs and broadcasts a transaction with Core's wallet (`fundrawtransaction` with replace-by-fee and a non-Taproot change output, `signrawtransactionwithwallet`, `sendrawtransaction`). Its outputs are the commitment, the reward output (Section 8.2) and the change.
4. The first fee rate is Core's estimate for 36 blocks, the 6 h slack. After each Bitcoin block without the transaction, the rate rises 1.5 times, and by at least the 1 sat/vB incremental relay fee, up to 1,500 sat/vB (AIP-2 Section 6). Replacements go through `psbtbumpfee`. Every replaced id is kept, because any version may be mined.
   - **Checked before broadcast.** Every transaction must name the commitment and, as the first Taproot output after it, the reward account. The wallet places change at random: with Core 29, `bumpfee` put it in front of the commitment in a test run. A Taproot change output between the commitment and the reward output would take the reward. Hence non-Taproot change, and `psbtbumpfee` (sign, check, then send) instead of `bumpfee`.
5. After 6 confirmations, once the pallet holds the block that deep, submits `submit_timestamp`. The Merkle branch is computed from the block's transaction ids (`getblock`), not taken from `gettxoutproof`.
6. If a Bitcoin reorganization reverts the timestamp, proves the transaction again in its new block.
7. Keeps what it posted in a state file, so a restart does not post again.

Several independent relayers may run; only the first proof is rewarded. A relayer skips an era once the pallet has a timestamp for it. It does not look for another relayer's commitment in the mempool or in unproved blocks, so two relayers can both pay for the same era.

**Tested** (`crates/aip2-relayer/tests/dev_chain.rs`) against the farmerless development chain over JSON-RPC. The chain runs `subspace-test-runtime`, which now includes the pallet at index 15 with eras of 20 blocks. Bitcoin is an in-memory regtest node in the test that mines real regtest blocks:
- encodings equal the runtime's;
- two eras are timestamped, both timely, each paying once to the named account;
- fee bumps over four blocks without inclusion, and a restart from the state file;
- a reorganization moves the commitment's block; the pallet reverts the timestamp, the relayer proves it again, and the reward is not paid twice.

With Bitcoin Core 29.0 (`tests/bitcoin_core.rs`, `bitcoind -regtest` started by the test; 5 runs of 5):
- the commitment is posted;
- a block leaves it out (`prioritisetransaction`), and the relayer replaces it with `psbtbumpfee`;
- the replacement is proved;
- the only Taproot output is the reward account's;
- `invalidateblock` and a longer branch revert the timestamp, and the relayer proves it again.

This run found the change-position problem above.

## 9. Test plan

### 9.1 Test fixtures

- **Test beacon.** A deterministic local beacon with the same scheme (`bls-unchained-g1-rfc9380`) and a test key in the chain spec. It can delay, drop, or stop rounds on command. Real quicknet rounds (recorded in shadow mode) cover the production key.
- **Bitcoin regtest.** `bitcoind -regtest` with `setmocktime`, `generatetoaddress`, `invalidateblock`, and `reconsiderblock` gives full control over MTP, block gaps, and reorganizations. Two regtest nodes that are not connected model divergent Bitcoin views. (This needs a Bitcoin Core binary in the test environment, for example on the Mac mini; it is not downloaded here.)
- **`MockConsensusNode`** (`test/subspace-test-service`) is extended with a mock beacon and a mock follower, so most consensus tests run without network.

### 9.2 L0: library tests

| Test | Pass condition |
|---|---|
| Anchor rule vectors | `sp-bitcoin-anchor` reproduces `shadow/anchor_replay.py` on the 8,745 real headers for every 1,000th round, including the two shallow-anchor cases |
| BLS | `verify_entry` accepts the recorded quicknet rounds and rejects bit flips, wrong rounds, and wrong keys; native cost measured (AIP-2 expects milliseconds) |
| Challenge | `global_challenge_v1` known-answer vectors, used by node and runtime |
| Fork weight | per-version weights; a `V0` + `V1` chain compares as AIP-2 Section 5 states; no saturation at `solution_range` = 1 for 2^32 blocks (`fork_weight/` figures) |
| Formats | `PreDigest` V0 and V1, `Vote` V1, `ProofOfElection` V1 round-trip; V0 headers from mainnet still decode |
| Commitment and Merkle proofs | encode and parse; proofs from real Bitcoin blocks verify in the pallet |

### 9.3 L1: development chain (single node, regtest, test beacon)

| Scenario | Pass condition |
|---|---|
| Activation | PoT blocks up to `N`, pause until `t_fork`, `V1` blocks from `s_fork`; slot numbers continuous; a `V0` block above `N` and a `V1` block at or below `N` are rejected |
| Late activation | block `N` after `t_fork`: first `V1` slot is the current wall-clock slot |
| Beacon delay | rounds delayed 0–10 s: blocks wait, no invalid blocks, no stuck holding queue |
| Beacon outage | production halts and resumes on the first new round |
| Slow Bitcoin | a 4 h gap with no blocks: rounds wait for the crossing header, then resume |
| Shallow anchor | anchor near the tip: production waits for `k` = 3 |
| Bitcoin reorganization, depth below `k` | no effect on Autonomys |
| Anchor replaced, unarchived block | `invalidateblock` on an anchor's block: the affected Autonomys blocks are reverted and rebuilt with the new anchor |
| Anchor replaced, archived block | the archived block is kept; a fresh node syncs it using a stale-anchor proof from a peer |
| Clock skew | producer ±3 s: its blocks are held or dropped as Section 4.3 states; the honest chain continues |
| Era transition | solution range adjusts normally in the first post-fork era |
| Votes and bundles | votes and domain bundles before, during, and after activation are accepted under their versions |
| Timestamps | a relayer commits every era; the pallet records it and pays once; duplicates are rejected; a late commitment is recorded and reported as not timely |
| Sync | a fresh node syncs pre-fork and post-fork history from DSN and from peers |

### 9.4 L2: multi-node network

- 4–8 nodes with farmers, each with its own regtest node (all connected): fork weight and reorganizations under normal operation.
- **Divergent Bitcoin views:** two groups following disconnected regtest nodes, to exercise the split policy of Section 10.2 (halt and alarm).
- **Partition and rejoin** of the Autonomys network: the heavier branch by `1 / solution_range` weight wins.
- A minority that lowers its space: its `solution_range` eases, and its weight per block falls in proportion.

### 9.5 Measurements to report back to AIP-2

BLS verification time per block; header size change (AIP-2 Costs table); holding-queue occupancy under beacon delays; slots skipped per day under real drand latency (replay `shadow/data/drand_live.jsonl`); sync speed of `V1` history; the relay pallet's weight per header and per timestamp.

## 10. AIP-2's open questions on Bitcoin

### 10.1 Must producers run their own validating Bitcoin node?

**Proposal: required by the client for authoring, not enforceable by consensus, with an explicit opt-out.**

- Consensus cannot tell how a producer learned Bitcoin's state, so the rule cannot be enforced on chain. It can be made the default.
- The client refuses to author if its follower backend does not validate (`is_validating() == false`) unless the operator sets `--unsafe-bitcoin-header-only`. A remote Bitcoin Core is allowed; the operator then trusts its operator.
- **Cost.** A pruned Bitcoin Core node needs about 10 GB of disk and some bandwidth; its first sync takes hours to days (`assumeutxo` shortens it). Against an Autonomys farm of terabytes, that is small, but it is a new operational burden. Pool operators and node operators who serve many farmers carry it; individual farmers using such a node do not.
- **What goes wrong otherwise.** A header-only producer on an invalid most-work branch (a consensus split, Section 10.2) builds blocks that validating nodes reject. This harms the producer, not the network, as long as most block production validates. That is why opt-out is acceptable.

### 10.2 Contentious Bitcoin consensus split

**Proposal: detect, halt authoring, and let governance pick a branch. No automatic choice.**

- **Which rules.** "Valid under Bitcoin Core's consensus rules" means the rules of the Bitcoin Core versions the Autonomys release supports. Each release states its supported range.
- **Detection.** The follower watches `getchaintips`. A split is declared when a branch the node considers invalid (`invalid`) or merely unvalidated (`valid-headers`, `headers-only`) carries at least 6 blocks beyond its fork point and its work is at least 1/4 of the valid branch's work since the fork point. Thresholds are parameters of the client.
- **Response.**
  1. Nodes keep following their own valid branch, but **stop authoring** once the split could reach anchors, which happens about `Δ` (4 h) after the split; until then anchors lie below the fork point and nothing changes.
  2. Nodes raise an alarm (logs, RPC, metrics).
  3. Governance chooses a branch with a runtime call that records a **Bitcoin checkpoint** (height and hash) in the runtime. Followers then follow the most-work valid chain through that checkpoint. A command-line `--bitcoin-checkpoint` lets operators act before governance in an emergency.
- **Why halt.** An automatic rule (most work regardless of validity, or validity under one version) would split Autonomys along the same line as Bitcoin, because nodes running different Bitcoin Core versions disagree. Halting keeps one Autonomys chain at the price of a pause, as AIP-2 already accepts for a drand outage. Bitcoin's own history (BIP50, 2013) shows contentious splits are resolved within hours, inside the 4 h window.
- **Uncontentious soft forks** need nothing: old and new Core versions follow the same most-work chain as long as miners enforce the soft fork.

## 11. Changes AIP-2 needs

This design implies the following changes to AIP-2. They were applied to AIP-2 (Sections 2, 3, 5, 6, 7, backward compatibility, costs, and open questions) on 2026-12-05.

1. **The pre-digest carries the anchor hash** (32 bytes) as well as its height. It makes the archived anchor checkpoint part of the archived history (Section 7) and lets nodes detect disagreement on the anchor immediately. Header size grows by 32 bytes.
2. **Activation by block number and time:** `N` and `t_fork` set in advance, `s_fork = slot(N) + 1`, a short planned pause (Section 4).
3. **Future blocks are held, not rejected,** within `MAX_DRIFT` (Section 4.3).
4. **Votes and domain bundles change too:** `Vote::V1` and `ProofOfElection` V1 carry the beacon entry and anchor; bundle slots use a fixed lookahead in place of `BLOCK_AUTHORING_DELAY`.
5. **PoT verification stays for history** until a post-fork checkpoint lets nodes skip it (Section 2).
6. **The timestamp relay is a runtime Bitcoin header relay;** the relayer's reward goes to a key in the Bitcoin transaction (Section 8).
7. **Answers to the open questions** on validating nodes (Section 10.1) and contentious splits (Section 10.2).

## 12. Step 1 results (library crates)

Step 1's two `no_std` crates are written: [`crates/sp-beacon`](../../crates/sp-beacon) and [`crates/sp-bitcoin-anchor`](../../crates/sp-bitcoin-anchor). Both build for `wasm32v1-none` without `std`. The `VerifySolutionParams` change and the fork weight are left for after PoC-2, which edits the same files.

| Check | Result |
|---|---|
| Anchor rule on the 8,745 real headers (`tests/real_headers.rs`) | identical to the Python replay at `Δ` = 2, 4 and 6 h over 1,721,466 rounds: depth median, 1st percentile and minimum, maximum lookahead, and waiting rounds all match; `check_anchor` agrees with `anchor_height` on every round |
| `k` = 3 at `Δ` = 4 h | 440 rounds wait for confirmations (2.56 × 10^-4), as AIP-2 states |
| MTP | recomputed from timestamps, equal to Bitcoin Core's `mediantime` at every height |
| Headers, proof of work, Merkle branch | Bitcoin's genesis header round-trips, hashes, passes proof of work, and its Merkle root equals the coinbase txid; a changed nonce fails |
| Timestamp commitment | 74-byte script `OP_RETURN OP_PUSHBYTES_72 "AIP2" …` round-trips; wrong magic or length is rejected |
| quicknet BLS (`tests/quicknet.rs`) | all 300 recorded real rounds verify against the quicknet key, and each randomness equals SHA-256 of its signature; a wrong round, another round's signature, a corrupted signature, a wrong key, one bad entry in a batch, and two swapped signatures in a batch all fail |

Native costs on one core of a 2.3 GHz Xeon (4-core cloud machine), `blst` (`examples/verify_timing.rs`):

| Operation | Time |
|---|---|
| `verify_entry`, one beacon entry (one per block) | **0.72 ms** |
| `verify_entries_batch`, 100 or 300 entries (sync) | 0.095 ms per entry, 7.5× faster |
| one era of entries (about 4,100 rounds), batched | about 0.45 s |
| `global_challenge` | 126 ns |

AIP-2's estimate of "a few milliseconds" per block is confirmed: below one millisecond.

**Step 2, first part: the drand client** ([`crates/sc-beacon`](../../crates/sc-beacon)). Several relays queried at once by round number; the first entry that verifies wins; invalid or wrong-round entries are counted against their relay; a bounded cache; verified imports for gossip; a stream of new entries; and a follower loop with catch-up. Mock-relay tests on recorded rounds cover the fastest valid relay winning, forged and wrong-round entries, all relays failing, imports, and the cache bound. Followed live for 30 minutes ([`beacon_client/`](./beacon_client/)): 600 of 600 rounds, each verified within 0.55 s of emission (median at most 0.33 s), so at least 2.45 s before its first slot; no invalid entry from any relay; 100 past rounds caught up in 3.3 s.

**Step 2, second part: the Bitcoin follower and beacon gossip** ([`crates/sc-bitcoin-follower`](../../crates/sc-bitcoin-follower), [`sc-beacon::gossip`](../../crates/sc-beacon/src/gossip.rs); results in [`bitcoin_follower/`](./bitcoin_follower/)).

- **Sources:** Bitcoin Core JSON-RPC (the only validating source), Esplora, and recorded replay. Every header a source serves is re-checked locally.
- **Header chain:** linkage, proof of work, mainnet retargeting with the 4× clamp, time above MTP and at most 2 h ahead. Branches are kept; the best chain follows the validating source, or else the most work. Reorgs are reported with the headers disconnected, and the chain is stored in aux storage or a file.
- **Anchor service:** `anchor(T(r))`, and checks of received anchors that tell holding a block apart from rejecting it.
- **Split policy (Section 10.2):** a branch at least 6 blocks deep with at least 1/4 of the best chain's work since the fork gives `Split`, then `Halted` once anchors would fall past the fork. A governance or `--bitcoin-checkpoint` setting resolves it.
- **Authoring:** refused without a validating source unless `--unsafe-bitcoin-header-only` is set.
- **Gossip:** drand entries are forwarded only after they verify, once per round, within round bounds and a per-peer rate limit; a peer is banned after 3 invalid entries. The transport is in-memory for now; the `sc-network-gossip` adapter comes with step 3.

**Tests:**

- Sync from the 975,744 retarget over 2,067 real mainnet headers, with every hash and MTP matching, and the 977,760 retarget recomputed by Core's rule.
- Replay of 10,337 drand rounds: every anchor equals `sp-bitcoin-anchor`'s on the shadow data.
- Regtest reorgs, split, halt and checkpoint, and a heavier invalid branch that Core rejects.
- Core RPC and Esplora against mock servers.
- Gossip on 6 nodes with a single relay: every node got all 300 rounds; forged and conflicting entries went no further than the first node.

**Live:** 30 minutes on mainnet, header-only through Esplora. 1,201 headers synced in 222 s; new tips seen 11–43 s after their timestamp (the poll interval is 30 s); the current round's anchor 15–21 blocks deep; no reorg, split or rejected header.

**Not done:** Core and the regtest `invalidateblock` scenarios on a real `bitcoind`, which is not available here; ZMQ; a P2P `getheaders` backend; the stale-anchor checkpoint table (Section 7); and pinning anchors used by unarchived blocks.

## 13. Work breakdown

| Step | Content | Effort (person-weeks) |
|---|---|---|
| 1 | `sp-beacon`, `sp-bitcoin-anchor`, `VerifySolutionParams` change, fork weight, formats; L0 tests | 1.5 |
| 2 | `sc-beacon` (relays, gossip, cache) and `sc-bitcoin-follower` (Core RPC/ZMQ, header-only, store) | 2 |
| 3 | Slot source, slot worker, verifier, block import, holding queue, activation | 2.5–3 |
| 4 | Runtime: `pallet-subspace`, host function, votes, domains | 1.5–2 |
| 5 | Reorganization handling and stale-anchor proofs | 1 |
| 6 | `pallet-bitcoin-timestamps` and `aip2-relayer` | 1.5–2 |
| 7 | L1 and L2 tests, measurements | 1–2 |
| | **Total** | **11–13.5** |

This is slightly above the implementation plan's 8–12 person-weeks: the survey found votes, domain bundles, and the runtime header relay, which the plan did not count. Steps 1–3 alone (a chain that runs on beacon challenges, without timestamps) take about 6 person-weeks and are the minimum to measure liveness.

---

## 中文摘要

**PoC-3 正式分支设计：把 AIP-2 落到代码**

- **现状**：PoT 牵涉的地方比 AIP-2 计划列的多。除了挑战派生、预摘要、两个 PoT crate、slot worker、校验和分叉权重，还有投票（`Vote::V0` 带 PoT 输出）、domain 的 bundle 选举（`ProofOfElection.proof_of_time`）、运行时的 `BlockRandomness` 和熵注入、宿主函数 `PotExtension`。节点里目前没有任何墙钟 slot 源和未来区块检查。农民端已经解耦，**农民和 plot 都不用改**。
- **总体做法**：
  - 预摘要分版本，激活前的区块用 V0、照旧校验，激活后用 V1；
  - 保留 PoT 校验，只用于同步历史，停掉 PoT 生成；
  - 用一个墙钟 slot 源替代 PoT slot 流；
  - `VerifySolutionParams` 改为直接传入挑战值。
- **新 crate**：
  - `sp-beacon`：drand 条目、BLS 校验、挑战派生；
  - `sp-bitcoin-anchor`：MTP、锚点规则、承诺格式；
  - `sc-beacon`：多中继拉取、gossip、缓存；
  - `sc-bitcoin-follower`：比特币跟随接口，默认后端是 Bitcoin Core 的 RPC/ZMQ，另有仅区块头后端，subcoin 之类的内嵌节点留作以后的备选；
  - `pallet-bitcoin-timestamps` 和中继程序 `aip2-relayer`。
- **激活**：
  - 提前用运行时升级设定最后一个 PoT 区块 N 和起始时刻 t_fork，s_fork = slot(N) + 1，slot 编号保持连续；
  - N 早到时链计划性暂停到 t_fork（约 10 分钟），晚到时从当前墙钟 slot 开始；
  - 未来区块在 2 s 漂移内暂缓而不拒绝；
  - 缺少信标或锚点的区块进入有上限的暂存队列。
- **锚点检查点**：预摘要同时带锚点高度和**哈希**，区块归档时锚点随区块头一起进入归档历史，检查点就是归档区块头里的锚点，不需要另外存储。比特币重组替换了未归档区块的锚点时，节点回退并用新锚点重建；替换的是已归档区块的锚点时，区块保留，新节点向对等节点索取“陈旧锚点证明”（从共同祖先到该锚点的区块头，工作量和锚点规则都要成立）。
- **比特币时间戳**：
  - 运行时内置一个比特币区块头中继（参照 Babylon 的轻客户端模块）；
  - `submit_timestamp` 校验 Merkle 证明和承诺内容并记录，只奖励第一个有效证明，奖励付给交易中标记的地址，防止抢跑；
  - 时效性由新节点、轻客户端和验证者判断，运行时不强制。
- **AIP-2 的两个开放问题，建议的答案**：
  - **出块者是否必须自己运行验证型比特币节点**：共识无法强制，客户端默认要求验证型后端才允许出块，可显式选择不验证；远程 Core 也可以，由运营者自己承担信任。剪枝节点约 10 GB。
  - **比特币出现有争议的共识分裂**：监测 `getchaintips`；分裂约 4 h 后才会影响锚点，在那之前停止出块并报警，由治理在运行时记录比特币检查点来选边，紧急时运营者可以用命令行参数先行。不自动选边，因为不同版本的 Core 会把 Autonomys 也分裂开。
- **测试方案**：
  - L0：锚点规则用影子模式的真实区块头回放，BLS 用录下的真实 quicknet 轮次，另有挑战、分叉权重、格式和 Merkle 证明的测试；
  - L1：单节点加 regtest 比特币和测试信标，覆盖激活、信标延迟和中断、比特币长时间不出块、浅锚点、比特币重组（未归档和已归档）、时钟偏差、纪元调整、投票和 bundle、时间戳、同步；
  - L2：多节点，覆盖比特币视图分歧、网络分区和少数派降低空间。
  - regtest 需要 Bitcoin Core 二进制，可以放在 Mac mini 上跑。
- **AIP-2 需要的修改**（已写进 AIP-2）：
  - 预摘要加锚点哈希；
  - 按区块号和时刻激活；
  - 未来区块暂缓；
  - 投票和 bundle 也换成新格式；
  - PoT 校验保留给历史；
  - 时间戳采用运行时区块头中继；
  - 上述两个开放问题的答案。
- **第 2 步前半已完成**：drand 客户端 `sc-beacon`。实测 30 分钟 600 个轮次全部收到，按轮次号获取时每轮在发出后 0.55 秒内验签完成（中位数不超过 0.33 秒），距离首个使用它的 slot 至少还有 2.45 秒；各中继没有返回过无效条目。影子模式的 1.11 秒来自 `latest` 接口。
- **第 1 步已完成**：`sp-beacon` 和 `sp-bitcoin-anchor` 两个 no_std crate。锚点规则在 8,745 个真实区块头、1,721,466 个轮次上与 Python 回放结果完全一致，k = 3 时 440 个轮次需等待（2.56 × 10⁻⁴）；300 个真实 quicknet 轮次全部验签通过，各类伪造都被拒绝。单条验签 0.72 ms，同步时批量验签每条 0.095 ms（快 7.5 倍），一个 era 约 0.45 s。
- **工作量**：11–13.5 人周，比实施计划的 8–12 略多，因为多了投票、domain 和区块头中继。只做前三步、先让链跑在信标挑战上大约 6 人周。
