# drand outages, Filecoin's handling, and an outage policy for AIP-2 (open question 1)

Prepared 2026-12-05. **Verified** marks a fact read from a primary source (linked) or from code. **Inference** marks my reasoning, modelling or extrapolation. Status-page times are UTC.

---

## 1. drand networks and their liveness record

### 1.1 Networks run by the League of Entropy (LoE)

| Network | Chain hash (prefix) | Period | Scheme | Genesis | Status (2026-12-05) | Source |
|---|---|---|---|---|---|---|
| `default` (mainnet) | `8990e7a9…` | 30 s | `pedersen-bls-chained` (signatures on G2) | 1595431050 (2020-07-22) | live; `/health` current = expected | [`/v2/beacons/default/info`](https://api.drand.sh/v2/beacons/default/info), [`/health`](https://api.drand.sh/v2/beacons/default/health) |
| `fastnet` | `dbd506d6…` | 3 s | unchained, G1, DST not RFC 9380-compliant | mainnet launched 2023-03-01 | **shut down**; relays stopped 2024-10-21, keys deleted 2024-11-06 | [quicknet-is-live](https://docs.drand.love/blog/2023/10/16/quicknet-is-live), [fastnet sunsetting dates](https://docs.drand.love/blog/fastnet-to-be-sunset/) |
| `quicknet` | `52db9ba7…` | 3 s | `bls-unchained-g1-rfc9380` | 1692803367 (2023-08-23) | live; `/health` current = expected (round ≈ 34.57 M) | [`/v2/beacons/quicknet/info`](https://api.drand.sh/v2/beacons/quicknet/info), [FIP-0063](https://github.com/filecoin-project/FIPs/blob/master/FIPS/fip-0063.md) |
| `evmnet` | `04f1e906…` | 3 s | `bls-bn254-unchained-on-g1` | 1727521075 (2024-09-28) | live | [`/v2/beacons/evmnet/info`](https://api.drand.sh/v2/beacons/evmnet/info), [drand blog 2025-08-26](https://docs.drand.love/blog/2025/08/26/verifying-bls12-on-ethereum) |

`https://api.drand.sh/v2/beacons` lists exactly `default`, `evmnet`, `quicknet` (fetched 2026-12-05).

**Correction to the task premise.** I found no 2022 fastnet liveness incident. Multi-frequency support was announced in February 2022, and fastnet's **mainnet** launched on 2023-03-01. It was retired because its hash-to-curve DST did not conform to RFC 9380, which is a standards problem, not an outage ([2023-07-03 post](https://docs.drand.love/blog/2023/07/03/fastnet-sunset-quicknet-new): "While not a security issue for drand…").

**Quicknet group (verified as far as public).**
- At launch the threshold was 12 of 22 ([quicknet-is-live](https://docs.drand.love/blog/2023/10/16/quicknet-is-live)). The same post also says the League has "currently 23 nodes". FIP-0063 says "12 out of 23".
- Resharings on mainnet:
  - 2024-03-13: an attempt was aborted because "some nodes were unavailable" ([status](https://status.drand.love/incidents/xdyr9s4r1fhx)).
  - 2024-03-14: a resharing completed ([status](https://status.drand.love/incidents/pn8rfgxr012n)).
  - 2025-12-23: 2 nodes onboarded and 2 offboarded; "randomness generation was not impacted" ([status](https://status.drand.love/incidents/cmcpccqr2jd4)).
- **The current group size, threshold and per-node operators are not published** on the LoE page ([drand.love/loe](https://www.drand.love/loe), which lists 15 member organizations), the relays, or the status page. `/group` on the relays returns `Forbidden`.
- **Inference:** a 2-in, 2-out reshare keeps the group size, but the March 2024 reshare may have changed both the group size and the threshold. The current threshold is **unknown**, and AIP-2's "12 of 22" should be dated "at launch".

**Liveness threshold (verified).** The [security model](https://docs.drand.love/docs/security-model/) says "The chain halts for as long as the DoS attack is sustained". **Inference:** under the launch parameters, 11 unavailable nodes out of 22 suffice to halt quicknet.

### 1.2 Incidents (all incidents on the drand status page, plus postmortems)

All eight incidents in the Statuspage API ([`/api/v2/incidents.json`](https://status.drand.love/api/v2/incidents.json)), plus the blog postmortems:

| Date | Network | Kind | Duration | Beacon production affected? | Cause / recovery | Source |
|---|---|---|---|---|---|---|
| 2020-06-11 | testnet | **halt** | ~1 h (01:00–02:00) | yes | "At 100 randomness rounds after the previous deployment the Drand nodes have stopped issuing randomness"; reverted by emergency deployment | [status](https://status.drand.love/incidents/h5jyp5pvd91c) |
| 2020-06-26 | LoE mainnet of the time (before the current `default` genesis of 2020-07-22) | **halt** | ~2 h (05:30–07:30) | yes | "unexpected downtime of some of the 3rd-party nodes … randomness production was stopped for about two hours" | [status](https://status.drand.love/incidents/cfx6xx8kpbbh) |
| 2021-11 | testnet | stuck behind, did not enter catch-up | not stated | yes (testnet) | GitHub issue #863: "the group has ended up behind the expected round, but hasn't realized it should be in catch-up mode"; still open | [drand#863](https://github.com/drand/drand/issues/863) |
| 2023-11-02 → 11-04 | mainnet, Cloudflare nodes and relays | relay/node outage | ~47 h | no (other relays served) | users told to switch to api/api2/api3.drand.sh or StorSwift | [status](https://status.drand.love/incidents/xtnh444743tt) |
| 2024-01-10 → 01-12 | testnet `default` | **halt** then catch-up | first report 01-10 15:38; on 01-11 16:07 "currently catching up and should be fully caught up in ~9 hours"; resolved 01-12 21:20 | yes (testnet) | workaround given to LoE partners | [status](https://status.drand.love/incidents/jtsd16frmcxk) |
| 2024-02-21 | testnet `default`, `testnet-g`, `testnet-unchained-3s` | **halt** during ceremony | "about 45 minutes" (status: 16:09–17:35) | yes; `quicknet-t` "remained relatively stable" | v2.0.2-testnet removed TLS termination, nodes fell to non-TLS and dropped below threshold; the `default` testnet already had 8 operational nodes against a threshold of 7; ceremony abandoned; patched in v2.0.4 | [postmortem](https://docs.drand.love/blog/2024/02/23/testnet-ceremony-post-mortem), [status](https://status.drand.love/incidents/yrlbkbj8qbnq) |
| 2024-12-04 | mainnet relays | `/latest` returned a cached older round | ~7.4 h | no; rounds by number unaffected | nginx cached responses without `Cache-Control` | [status](https://status.drand.love/incidents/pv32tcqrnfyc) |
| 2025-02-18/19 | all v2.0 networks | **security**: one operator could drive DKG on others and recover the group key | none reported | no | DKG gRPC exposed on the private port; v2.1.0 released 2025-02-19; "not known to be exploited" | [postmortem](https://docs.drand.love/blog/2025/03/21/drand-v2-0-postmortem) |
| 2025-12-17 | `api.drand.sh` | HTTP 502 | ~5.5 h | no; api2/api3 fine | not stated | [status](https://status.drand.love/incidents/6k4bjpfdpm6x) |
| 2026-04-22 | mainnet and testnet relays | errors on `/latest` and v2 API | `/latest` back after ~21 min; no resolution posted | no; rounds by number unaffected | not stated | [status](https://status.drand.love/incidents/0dkscfvlv9tg) |

**Planned events that could have affected liveness, none of which did** (from [`/api/v2/scheduled-maintenances.json`](https://status.drand.love/api/v2/scheduled-maintenances.json)):

| Date | Event | Effect reported |
|---|---|---|
| 2024-03-13 / 03-14 | quicknet resharing: first attempt failed ("some nodes were unavailable"), second completed | none |
| 2024-04-03 | `default` resharing "as it is close to threshold" | "All worked" ([status](https://status.drand.love/incidents/bf44wvcxtffv)) |
| 2024-09-25 | mainnet nodes updated to v2.0.4 | "no downtime reported by our tooling"; the notice warned of possible delays of about 1 minute on the PL relays ([status](https://status.drand.love/incidents/6r9fyh2f539k)) |
| 2024-09-30 → 11-06 | fastnet scream tests (relays withheld fastnet for 1 h up to 1 day), relay shutdown on 10-21, key deletion on 11-06 | fastnet ended by design |
| 2025-12-23 | quicknet resharing, 2 in and 2 out | "randomness generation was not impacted" |

**Summary of the record (verified):**
- No halt of LoE mainnet beacon production appears in any source since the current `default` chain started in July 2020, including quicknet since August 2023.
- FIP-0063 (2023) says drand outages "of which there have been none since the launch of Filecoin". The February 2024 postmortem speaks of "the 100% uptime of mainnet".
- All real halts were on testnets or on the pre-July-2020 network.
- Every mainnet incident since 2023 is relay-level: one relay down, or `/latest` misbehaving. Fetching a round **by number** from another relay worked in each of them.

**Near misses (inference):**
- `default` mainnet was "close to threshold" in April 2024, before it was reshared.
- A quicknet reshare failed in March 2024 because nodes were unavailable.
- Group-key recovery through the v2.0 DKG bug was possible for about 8 months (June 2024 to February 2025).
- The liveness margin depends on operator attrition, and drand does not publish it.

**Rate (estimate).** Zero mainnet halts in about 6.4 years of `default`, and 3.3 years of quicknet. The rule-of-three 95% upper bounds are about 0.5 halts a year for the LoE mainnet as a whole and about 0.9 a year for quicknet alone. These are upper bounds from zero events, not estimates of the rate.

### 1.3 How drand recovers from a halt (verified from code and FIP-0063)

- **Every round is eventually produced; no round is skipped.** In [`internal/chain/beacon/node.go`](https://github.com/drand/drand/blob/master/internal/chain/beacon/node.go), `broadcastNextPartial` always signs `round = upon.Round + 1`, the round after the last stored beacon. The spec says "There should never be any gaps in the rounds" ([drand spec](https://docs.drand.love/docs/specification/)).
  - The MegaETH docs say drand "can miss a round" ([MegaETH VRF](https://docs.megaeth.com/developer-docs/vrf)). For production that is inaccurate: rounds can be late, not missing.
  - The exception is a network that is shut down for good. Fastnet's keys were deleted, so its future rounds will never exist.
- **Catch-up mechanism.** In the code, when a new beacon arrives whose round is behind the clock, nodes "enter fast catchup mode": each sleeps `CatchupPeriod` and broadcasts the partial for the next round, repeating "until we arrive at the correct round".
- **Quicknet's catch-up period is 2 s** (FIP-0063: "Quicknet has a catch-up time of 2s per beacon"; also the [2023-07-03 post](https://docs.drand.love/blog/2023/07/03/fastnet-sunset-quicknet-new)). `default` uses 15 s.
- **Inference: recovery takes about twice the outage.** Late rounds arrive every ~2 s while the clock adds one every 3 s, so the backlog shrinks by 1/6 of a round per second.
  - An outage of `D` leaves `D/3` rounds behind, and catch-up takes about `2D`. The current round is next available about `3D` after the halt began.
  - For `default` (15 s catch-up, 30 s period) catch-up takes about `D`.
  - Aggregation latency adds to the 2 s per round. At 2.5 s per round, quicknet's catch-up would take about `5D`. The 2 s figure is a lower bound on the time per round.
- **Rounds produced late are indistinguishable from rounds produced on time.** A beacon carries only `round` and `signature`, with no production timestamp. Any rule keyed to *when* a round appeared cannot be checked later from drand data. This is the same live-versus-syncing ambiguity AIP-2 rejected for Bitcoin timestamps.
- **Catch-up itself has had bugs.** [drand#863](https://github.com/drand/drand/issues/863) is a testnet group that fell behind without entering catch-up mode; it is still open. Filecoin's planned outage test ([lotus#11500](https://github.com/filecoin-project/lotus/issues/11500), opened 2023-12) explicitly "will NOT test Lotus's behaviour of the Drand catchup" and reports no results. FIP-0063 says a catch-up test was "provisionally scheduled for Q1 2024 on testnet"; I found no published result.

---

## 2. Filecoin and other users

### 2.1 Filecoin (verified)

- **An outage halts the chain, with no fallback.** The [Filecoin spec](https://spec.filecoin.io/libraries/drand/) says "any drand beacon outage will effectively halt Filecoin block production", and that a call for a new entry during an outage "should be blocking".
- **Recovery is by catch-up and backdating.** The spec says "Filecoin nodes will backdate their blocks in order to continue using the same time-to-round mapping"; "Miners can then choose to publish their null blocks for the outage period (including the appropriate drand entries …)". It adds: "a heavier chain will emerge after the catch up period and mining can resume as normal."
  - FIP-0063: "If drand halts, Filecoin stops producing blocks… Filecoin, too, has a similar catch-up mechanism that consumes the expected beacons … as they become available."
  - Blocks carry the beacon entries for their own epoch and for any null parent epochs.
- **Switch from `default` to quicknet: [FIP-0063](https://github.com/filecoin-project/FIPs/blob/master/FIPS/fip-0063.md)** (status Final). Filecoin now takes every 10th quicknet round, for time `T − 30` s.
  - It went in at network version 22 (Dragon). Lotus schedules `UpgradePhoenixHeight = UpgradeDragonHeight + 120` = epoch 3,855,480 (2024-04-24 15:00 UTC). The code comment says "120 epochs after the 'rest' of the nv22 upgrade" ([`params_mainnet.go`](https://github.com/filecoin-project/lotus/blob/master/build/buildconstants/params_mainnet.go)).
  - Lotus keeps a client-side `DrandSchedule` keyed by epoch (`0: Incentinet`, `51000: Mainnet`, Phoenix: `Quicknet`). It also keeps the old chain info "forever to allow validating randomness from past epochs" ([`drand.go`](https://github.com/filecoin-project/lotus/blob/master/build/buildconstants/drand.go)).
- **Changing the beacon is a client release, not on-chain governance.** Filecoin has no on-chain mechanism for it: it is a FIP plus a scheduled network upgrade in client code. FIP-0063: "switching to the new drand network must be done through a Filecoin network upgrade."
  - **Inference:** this is why a halted Filecoin chain could still switch beacons. The switch needs only a coordinated client release with an activation epoch, and no block has to be produced first.
  - The draft's phrase "governance key rotation, as Filecoin does" should read "a network upgrade (client release), as Filecoin does".
- **Incidents where drand affected Filecoin mainnet: none found.** FIP-0063 says there had been no drand outage since Filecoin's launch (2020-10).
  - The Lotus drand issues from 2020 ([#2258 "Track DRAND outages"](https://github.com/filecoin-project/lotus/issues/2258), #2193, #1909) date from testnet, before mainnet.
  - Recent Lotus issues are about relay load and gossip, not outages: [#13703](https://github.com/filecoin-project/lotus/issues/13703) (2026-07; keep the HTTPS relays) and [#14015](https://github.com/filecoin-project/lotus/issues/14015) (2026-11; gossipsub primary, HTTP fallback).
- **Emergency procedures: no drand-specific runbook found.** FIP-0063 discusses only planned migration, plus "What happens when `default` dies?": the beacons are stored in headers and the public key stays in Lotus's git history.

### 2.2 Other users (verified where linked)

| User | Use | Outage handling | Source |
|---|---|---|---|
| MegaETH | precompile `DrandOracleQuicknet` (application-level) | none at protocol level; contracts should add "an expiry or fallback path" | [docs](https://docs.megaeth.com/developer-docs/vrf) |
| Nois (Cosmos) | randomness over IBC, relayed by bots (application-level) | not found | [Nois release notes](https://medium.com/coinmonks/nois-network-v0-8-0-enhancing-the-reliability-usability-and-modularity-of-randomness-on-cosmos-4add8be70624) |
| EVM chains | evmnet (BN254) on-chain verification | not stated | [drand blog 2025-08-26](https://docs.drand.love/blog/2025/08/26/verifying-bls12-on-ethereum) |

I found no chain other than Filecoin (and its implementations Lotus and Forest) that uses drand **in consensus**. I found no evidence that Sei or Celestia use drand, but I did not search for either one specifically, so that is unverified.

---

## 3. drand's guidance, commitments and lifecycle

- **No availability SLA (verified).** The LoE page gives operator requirements but no uptime figure. drand calls itself "a public good". The [security model](https://docs.drand.love/docs/security-model/) says users should use "the round number as a marker and not the time accuracy".
- **On relays (verified):**
  - "you should not be relying on any specific relay" ([fastnet sunset](https://docs.drand.love/blog/fastnet-to-be-sunset/)).
  - "we do recommend to avoid relying on any single HTTP relay" ([status, 2025-01-20](https://status.drand.love/incidents/dv1zmsn9q7qn)).
  - "Provenance of the beacons is not important, since they are entirely verifiable" ([how to use drand](https://docs.drand.love/blog/2023/02/17/how-to-use-drand)).
- **Build for key changes (verified).** The 2023 fastnet post advises building systems that can switch to a new public key and chain hash.
- **End-of-life precedent (verified): fastnet.**
  - Announced 2023-07. Dates were set 2024-09-14, about six weeks before relays stopped.
  - Scream tests withheld fastnet from the relays for 1 h up to 1 day.
  - Keys were deleted 2024-11-06, so "the network cannot restart".
  - **Inference:** about 15 months passed from announcement to shutdown, but only about 6 weeks from fixed dates to relay shutdown. Autonomys must be able to ship a beacon change within weeks.
- **`default` is legacy (verified).** FIP-0063 (2023-02) expected it "to be deprecated in Q2 or Q3 2024". The quicknet launch post said it might be deprecated "in the next 18 months, but nothing is set in stone". It is still live in December 2026.
- **evmnet (verified):** "no plan to wind it down as long as there is interest"; the LoE "collectively will decide its fate".
- **Quicknet's end of life (verified):** no statement found.
- **Roadmap (verified):**
  - The v2.0 postmortem calls drand "feature complete", and large refactors have stopped.
  - The [Cloudflare "Future of drand"](https://developers.cloudflare.com/randomness-beacon/about/future/) page lists post-quantum research and standardization.
  - **Inference:** a post-quantum successor network would bring a new scheme and key, so AIP-2 must be able to schedule beacon changes. A move away from BLS12-381 is not announced.
- **Who runs it (verified):** the drand team now ships as Randamu (v2.0 postmortem). The status-page components are three "Protocol Labs | mainnet1–3" nodes.

---

## 4. What a quicknet halt would do to AIP-2 (inference)

- **Blocks.** No block can be built for slot `s` without `σ_{r(s)}`, so production stops: every farmer lacks the challenge. Votes and bundles stop too.
- **Recovery depends on the authoring rule.** Rounds for past slots arrive at about 1 round per 2 s during catch-up.
  - **Current-slot authoring only** (a strict reading of a wall-clock slot worker): nothing is authored until catch-up reaches the present, about `3D` after the halt began. The outage leaves a gap of about `3D` in slots.
  - **Catch-up authoring** (author, in order, for every past slot whose round has arrived and which is above the best block's slot, as Filecoin backdates): the chain resumes as soon as drand does. It advances 1.5 slots per wall-clock second until it is current.
- **Difficulty.** `derive_next_solution_range` scales the solution range by the era's actual slots per block, clamped to 0.25–4× (`subspace-verification/src/lib.rs:470`).
  - A slot gap of `3D` inside an era (an era is about 3.4 h) widens the next era's solution range. A 1 h outage, at `3D` = 3 h of empty slots, would take the next era to the 4× ceiling or near it.
  - Catch-up authoring fills those slots, so it avoids the distortion.
- **Bitcoin timestamps (Section 6).** Era `e` is timely only if a Bitcoin block `b` with `MTP(b) ≤ T(end of era e) + S` includes its commitment, and the commitment needs the era's last block at depth 100.
  - If the halt starts just after an era ends, the 100 confirming blocks come only after recovery.
  - With catch-up authoring they come about 400 s after drand resumes (100 blocks ≈ 600 slots ≈ 200 rounds × 2 s). The era stays timely if `D` is at most about `S` plus the ~1 h MTP lag minus inclusion time: roughly `D ≤ 6 h` at `S` = 6 h.
  - With current-slot authoring only, the condition is `3D ≲ 6–7 h`, so `D ≲ 2 h`.
  - A longer outage makes the honest chain's straddling era **untimely**. Fresh nodes would then reject the honest history unless their trusted checkpoint is past it.
- **Anchors** are unaffected: past rounds' anchors are already deep in Bitcoin.

---

## 5. Options (analysis: inference, built on the facts above)

### (a) Halt, then resume as drand catches up

- **For:**
  - No new trust and no grinding.
  - Every slot's challenge stays a function of `s` alone, and identical across forks.
  - Matches Filecoin, the one production consensus user of drand.
  - drand's design guarantees every round eventually exists (Section 1.3).
- **Against:**
  - Downtime is the outage plus catch-up: about `3D` with current-slot authoring, or `D` plus a quick catch-up with catch-up authoring.
  - (a) alone cannot handle permanent loss (keys destroyed, quicknet retired, threshold permanently lost) or a key compromise.
- **Fit:** ideal for short outages, which are the only kind seen so far (2 h, 45 min, ~1 day, all before mainnet or on testnet).

### (b) Halt, plus beacon rotation via **on-chain** runtime upgrade

- **It cannot run while halted.** A runtime upgrade needs blocks. Autonomys's council and democracy periods are counted in blocks: production defaults are 1-day motions, 1-day voting, 2-day fast track and 1-day enactment (`crates/subspace-runtime-primitives/src/lib.rs:179`, `CouncilDemocracyConfigParams::default`). A halted chain never reaches them.
  - The mainnet runtime also includes `pallet_sudo`. Whether a sudo key is still set on mainnet is **not verified**. Either way it also needs a block.
- **Fit:** on-chain rotation is the right tool **only for planned changes while the chain is live**, for example quicknet's announced end of life or a scheme migration.
  - It uses the `BeaconParametersChange` digest the PoC-3 design proposes, with an activation slot set well ahead.
- **(b′) The emergency path when halted is a client release** that adds a scheduled beacon change keyed by slot, as Lotus's `DrandSchedule` is keyed by epoch.
  - This needs the beacon key to be looked up by slot from a client-side schedule, not only from runtime storage.
  - The runtime's BLS host function, which verifies votes and bundles, must take its key from that same schedule. Otherwise the runtime cannot verify the new beacon until an upgrade it cannot enact.

### (c) Pre-armed fallback beacon with an automatic trigger

- **Candidate fallbacks:**
  - LoE `default`: 30 s, chained, G2. It is legacy, with deprecation pending since 2023.
  - LoE evmnet: BN254, a weaker curve.
  - A non-LoE group: new trust.
  - **Inference:** the LoE networks share the operators, the software (the v2.0 bug hit all v2 networks) and the release process. Their failures are correlated. In February 2024, however, `quicknet-t` survived while the other testnet networks stalled, so independence is partial, not zero.
- **Trigger candidates:**
  1. *"Round `r` not received by `T(r) + W`."* Not deterministic: late rounds look exactly like timely ones (Section 1.3). Live nodes and later syncing nodes would disagree. This is exactly the ambiguity AIP-2 rejected for Bitcoin.
  2. *"Slot gap to parent ≥ G ⇒ slot `s` must use the fallback."*
     - It is deterministic from chain data.
     - It makes the challenge depend on the parent, so two forks get different challenges for the same slot, which the AIP's rationale relies on not happening.
     - It hands a private-fork builder a choice of challenge source, paid for with `G` empty slots.
     - When primary rounds for the same slots later arrive, a competing branch can use them, and both are valid.
     - Switching back needs another producer-chosen rule.
     - A colluding threshold that also runs the fallback (the same LoE) gains a second set of foreknown challenges.
  3. *Bitcoin-based triggers.* Bitcoin cannot observe drand. Anyone can post an "outage attestation", so it proves nothing.
- **Verdict:** no automatic trigger is both deterministic for syncing nodes and outside producers' control. Pre-arming the **data** is useful: ship the fallback's chain info and its scheme's verification code in the client, so an emergency release is only a schedule entry. Pre-arming an automatic **trigger** is not.

### (d) Fall back to chain-internal entropy

- It reopens grinding for whoever builds the fork's blocks, which is the attack PoT and the beacon exist to prevent.
- A trigger would need the same non-deterministic outage detection as (c).
- It would also let colluding beacon signers fake an outage on a private fork and move to entropy they control.
- **Rejected.**

---

## 6. Recommendation

**Use (a) halt-and-resume with Filecoin-style catch-up authoring, plus (b′) slot-keyed beacon changes delivered by client release in an emergency, or by runtime upgrade when planned. Ship fallback chain info, inactive, in the client. Add no automatic fallback and no chain-internal entropy.**

Concrete rules for the AIP:

1. **No block without the beacon.** A block for slot `s` is valid only with `σ_{r(s)}` from the beacon scheduled for `s`. There is no automatic fallback of any kind.
2. **Catch-up authoring.** The slot worker authors, in increasing slot order, for any slot `s` with `t(s) ≤ now` whose round it holds and which exceeds the best block's slot, not only the current slot.
   - Fork choice is by weight, so late blocks need no special validity rule. AIP-2 already sets no lower bound on a block's age.
   - This shortens recovery from about `3D` to about `D`, keeps the era difficulty undistorted, and keeps eras timely for outages up to about 6 h (Section 4).
3. **Fetch by round number, never by `/latest`.**
   - Use at least five HTTP sources: api, api2, api3.drand.sh, drand.cloudflare.com and StorSwift, which are the relays Lotus ships.
   - Add drand gossipsub and Autonomys re-gossip.
   - Both 2024–2026 relay incidents that affected `/latest` left rounds by number working.
4. **Beacon schedule.** Chain spec and client hold a list of `(activation_slot, chain_hash, public_key, scheme, period, genesis)`, as Lotus's `DrandSchedule` does. Verification, including the runtime host function for votes and bundles, looks up the entry by slot. Old entries are kept forever so history can be verified.
5. **Planned changes (chain live).**
   - A runtime upgrade emits `BeaconParametersChange` with `activation_slot ≥ now + 14 days`.
   - Use this for any LoE-announced end of life or migration. The fastnet precedent gave about 6 weeks of fixed dates.
6. **Emergency change (chain halted, or the key is compromised).**
   - **When:** quicknet has produced no new round for **24 h** with no credible LoE recovery ETA, or the LoE announces key compromise or retirement.
   - **How:** the developers publish a client release adding a schedule entry at a future wall-clock slot `s*`, at least about 24 h after release, so operators can upgrade.
   - Pre-armed candidates: LoE `default` (chain info shipped and tested in every release, inactive), then evmnet. A non-LoE beacon would be a new trust decision.
   - The 24 h figure is a judgement call. No mainnet halt has occurred since 2020; testnet halts lasted 45 minutes to about a day. Recovery by catch-up keeps all history, while rotation is a hard fork.
7. **Timeliness after long outages.**
   - If an outage leaves an honest era untimely (about `D > 6 h` with rule 2), the recovery release also moves the fresh-node trusted checkpoint past the outage.
   - Do **not** add an automatic "gap exemption" to the timeliness rule. A forger could manufacture such a gap and gain a head start of the same length.
8. **Monitoring.** Nodes alarm when the newest verified round lags the clock by more than 30 s. Nodes report catch-up progress (`behind = expected − current`, as drand's `/health` does).
9. **Wording fixes in the draft.**
   - Security considerations: "Governance can rotate … via runtime upgrade" cannot apply to a halted chain. Use rules 5 and 6.
   - Open question 1: Filecoin rotates by network upgrade (client release), not by governance.
   - Trust: "12 of 22 at quicknet's launch; the current threshold is not published".

---

## 7. Limitations

- **The status-page record is incomplete.** It holds only what the drand team posted: 8 incidents since 2020, and the maintenance list returned only the latest 50 entries, back to 2024-03. Short beacon delays below a status-worthy level, or delays seen only on some relays, would not appear.
  - I did not reconstruct historical round timing. drand beacons carry no production timestamps, so it cannot be done from the relays.
  - The repository's own one-hour sample showed no missing or late rounds ([`shadow/drand_live_output.txt`](./shadow/drand_live_output.txt)).
- **The current quicknet group size and threshold are unknown** (Section 1.1).
- **The catch-up speed is nominal.** It assumes 2 s per round. I found no published measurement of a quicknet catch-up, and FIP-0063's planned catch-up test reported no result.
- **Some Lotus and drand GitHub issues were read only through their web pages** (the API was not available from this session). Lotus issues #2258, #2193 and #1909 are cited by title only.
- **The Autonomys governance timings come from the local runtime defaults.** Whether mainnet still has a sudo key, and its actual parameters, were not checked on chain.
- **The figures in Section 4 are estimates.** They assume a 6 s average block time, about 1 h of MTP lag, and an outage that begins at an era boundary.

---

## 中文摘要

- **drand 历史**
  - 自 2020 年 7 月 `default` 链启动以来，没有任何来源记录过 League of Entropy 主网（含 2023 年 8 月起的 quicknet）停止出块。
  - 真正的停摆都发生在测试网或 2020 年 6 月的旧网络上：约 2 小时、45 分钟、约 1 天。
  - 2023–2026 年主网事件都只是中继层面的问题（单个中继故障，或 `/latest` 缓存错误）；按轮次号向其他中继取数据始终可行。
  - fastnet 因哈希到曲线的 DST 不符合 RFC 9380 而退役（2024-11-06 删除密钥），并非宕机，也没有“2022 年 fastnet 事故”。
  - quicknet 上线时门限为 12/22；此后经过 2024-03 和 2025-12 两次重分享，当前规模与门限未公开。
- **恢复机制（代码已核实）**
  - drand 不会跳过任何轮次：停摆后按 2 秒一轮补齐。
  - 推论：补齐时间约为停摆时长的 2 倍。
  - 迟到的轮次与准时的轮次无法区分，因此任何“超时即切换”的规则对同步节点都不确定。
- **Filecoin**
  - drand 停摆即停链，恢复后回填区块（backdate）。
  - 切换到 quicknet 是通过 FIP-0063 的网络升级（nv22 之后的 Phoenix，2024-04-24），即客户端版本中按高度生效的 `DrandSchedule`，而不是链上治理。
  - 未发现 drand 影响过 Filecoin 主网。
- **建议**
  - 停链并在 drand 恢复后继续出块，同时允许为已过去的 slot 补块（catch-up authoring）。
  - 信标变更按 slot 写入客户端调度表：计划内变更走运行时升级（提前 ≥ 14 天）；紧急情况（停摆超过 24 小时且无恢复预期，或密钥泄露）由客户端发版并指定未来 slot 生效。
  - 客户端预置 `default` 链参数但不自动启用。
  - 拒绝自动备用信标和链内熵。
  - 超过约 6 小时的停摆需要随恢复版本更新新节点检查点，以免诚实链的纪元失去时效性。
