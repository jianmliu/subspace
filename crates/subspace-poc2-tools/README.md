# subspace-poc2-tools

PoC-2 tooling for AIP-3/AIP-6 data segments (implementation plan Section 5): run the data
segment lifecycle end to end on a single-node `--dev` chain, and measure block import and
solution verification with data slots.

- `poc2-tools` (feature `driver`, default): blob writer, lifecycle driver, timeline, import-time
  collector. Talks to the node over JSON-RPC (WebSocket).
- `poc2-bench` (feature `bench`): verification benchmarks, no node, no runtime.

## The piece directory (contract with the farmer)

`<dir>/data-segment-<index>/piece-<position>.bin`: raw `Piece` bytes (`Piece::SIZE`), `<index>`
the data segment index the chain assigned at `close_blob`, `<position>` in `0..256` (source and
parity interleaved, as `build_from_bytes` returns them), both decimal. The farmer reads it with
`--poc2-data-pieces-dir <dir>` (`crates/subspace-farmer/src/data_slots.rs`, `data_piece_path`).

The writer builds all pieces into `<dir>/.staging-<blob id>/segment-<k>/` first, submits the
blob, reads the indices from the `BlobClosed` event, checks that the chain's segment commitments
equal its own, and only then renames each segment's directory to `data-segment-<index>`. The
farmer never sees partial segments, and never segments that are not on chain. Each data segment is
256 MiB of piece files (plus 128 MiB of source bytes in memory while building).

## How extrinsics are built

`src/chain.rs`: the runtime's own types (`subspace_runtime::{RuntimeCall, SignedExtra,
UncheckedExtrinsic}`), signed the way `subspace-malicious-operator` signs: immortal era, no tip,
implicit data `(spec_version, transaction_version, genesis hash, genesis hash as birth block)`
read from the node (`state_getRuntimeVersion`, `chain_getBlockHash(0)`), nonce from
`system_accountNextIndex`, sr25519 dev key (`//Alice`, the dev chain's sudo key). Root calls are
wrapped in `Sudo::sudo`. Submission uses `author_submitAndWatchExtrinsic`; the outcome is read from
`System::Events` of the including block (`ExtrinsicFailed`, `Sudid` errors, `pallet-subspace`
errors decoded by name). Several `add_records` go out at once with consecutive nonces.

Tests check the implicit data against the runtime's own `TransactionExtension::implicit`, the
signature against the runtime's `Checkable::check` (and that another genesis hash fails), and
that the writer's segment commitment equals `derive_data_segment_commitment` (what `add_records`
computes on chain) with every piece valid at its position.

The tool links the runtime crate for types only, so build it with `SKIP_WASM_BUILD=1`. It must
be built from the same sources as the node's runtime (rebuild it when the runtime changes). It
works with and without `poc2-dev-params` (same call and storage encodings).

## `poc2-dev-params` (subspace-runtime feature)

Dev chain only; default builds are unchanged (checked by the `runtime_poc2_parameters` test with
and without the feature).

| Parameter | Default | `poc2-dev-params` |
|---|---|---|
| `EraDuration` | 2016 blocks | 20 blocks |
| `LiveSetActivationDelay` `D_v` | 100 blocks | 10 blocks |
| `BlobOpenTimeout` `T_open` | 2016 blocks (one era) | 100 blocks |
| `HardExpiryGracePeriod` `G` | 2016 blocks (one era) | 10 blocks |
| `HardExpiryRatePermille` `x` | 100 | 100 (unchanged) |
| `MaxBlobSegments` | 4096 | 4096 (unchanged) |

Why the era: hard expiry is budgeted at era boundaries (`process_hard_expiry_queue` when
`block_number % EraDuration == 0`): at most `max(1, x · counting segments)` segments per era, of
those eligible at the boundary, spent over the era's first blocks (at most 1024 per block). With
the default era that is hours; with 20 blocks a segment hard-expires at most `G + 20` = 30 blocks
after release, and with fewer than 10 counting segments one segment per era (a 2-segment blob
takes two eras).

What else the era changes: `EraDuration` is the solution range adjustment interval
(`enact_era_change`; `derive_next_solution_range` scales by the actual slots of the era over
`EraDuration` and clamps to x4, so any era length works) and is reported in `chain_constants`.
The dev chain starts with `ShouldAdjustSolutionRange = false`, so era changes keep the solution
range as it is unless root enables adjustment; with adjustment enabled, a 20-block era just
adjusts more often and more noisily. The era length must not change on a running chain (the
pallet notes it would brick block production), which is why it is a build feature: always start
a fresh `--dev` chain after switching it.

## Build

From the worktree root, `CARGO_INCREMENTAL=0` throughout.

```sh
# Node with the dev parameters (needs the runtime wasm: do NOT set SKIP_WASM_BUILD).
# substrate-wasm-builder forwards the enabled feature to the wasm build.
CARGO_INCREMENTAL=0 cargo build --release -p subspace-node --features subspace-runtime/poc2-dev-params

# Farmer (the farmer agent adds --poc2-data-pieces-dir)
CARGO_INCREMENTAL=0 cargo build --release -p subspace-farmer --no-default-features --features cluster,binary

# Tools: a debug build is enough (KZG, erasure coding and proof of space are optimized in the
# dev profile; building one data segment takes about 30 s) and avoids a release build of the runtime
CARGO_INCREMENTAL=0 SKIP_WASM_BUILD=1 cargo build -p subspace-poc2-tools --bin poc2-tools

# Benchmarks (release, without the runtime)
CARGO_INCREMENTAL=0 cargo build --release -p subspace-poc2-tools --no-default-features --features bench --bin poc2-bench
```

Tests: `CARGO_INCREMENTAL=0 SKIP_WASM_BUILD=1 cargo test -p subspace-poc2-tools` and
`... cargo test -p subspace-poc2-tools --features poc2-dev-params --lib runtime_poc2_parameters`.

## Run the lifecycle

```sh
T=target/debug/poc2-tools
PIECES=/tmp/poc2-pieces     # 256 MiB per data segment
FARM=/tmp/poc2-farm
mkdir -p $PIECES

# 1. Node. --node-key fixes the peer id for the second node of the import measurements.
target/release/subspace-node run --dev \
  --node-key 0000000000000000000000000000000000000000000000000000000000000001 \
  --prometheus-listen-on 127.0.0.1:9615

# 2. H, BEFORE the farmer plots: it is set once, and sectors plotted while H is unset (H = M)
#    have no data slots. H = 500 of M = 1000 gives 500 data slots per sector.
$T set-history-slots 500

# 3. Farmer (Alice's address as reward address; any address works)
target/release/subspace-farmer farm \
  --reward-address 5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY \
  --poc2-data-pieces-dir $PIECES \
  path=$FARM,size=2GiB

# 4. Wait until the farmer has plotted and blocks are produced, then run the whole lifecycle:
$T lifecycle --pieces-dir $PIECES --random-segments 1
```

`lifecycle` prints a line for every block with PoC-2 activity (`--verbose`: every block) and a
summary timeline at the end:

1. write: build pieces, `open_blob`, `add_records` (128 source record commitments per segment),
   `close_blob`, pieces moved to `data-segment-<index>`: **Pending**
2. `set_blob_live` (root, stands in for the availability attestation): **Live**
3. `advance_live_set_version` (root): **listed** in version `v` (checked against the list)
4. after `D_v` blocks: version `v` **active** (runtime API `active_live_set_version`, as block
   import and the farmer see it for the next block). The farmer refills data slots on the version
   change, reading the pieces from the directory.
5. data-slot solutions of blocks and votes (decoded from pre-digests and `vote` extrinsics),
   `SegmentHits`/`BlobHits` as they grow, then `BlobPlotted` and the segments **Plotted**
   (`--plotted-timeout-blocks`, default 300; on timeout it releases anyway). With one blob alone
   in the live set every data-slot solution is a hit and the Chernoff test needs about 36 of them
   (`k ln 2 − k/2 ≥ ln 1000`), and every segment must be hit at least once.
6. `release_blob` (owner): **SoftExpired**, queued for hard expiry at `release + G`
7. at an era boundary after `G`, through the rate limiter: **HardExpired**
8. `advance_live_set_version`: the next version **without it** (checked), then active.

Steps one by one (same order), with `watch` in another terminal for the timeline:

```sh
$T write --pieces-dir $PIECES --random-segments 2        # prints blob_id and data segment indices
$T watch --blob-id <blob_id>                             # timeline, until Ctrl-C
$T set-live <blob_id>
$T advance-version
$T status --blob-id <blob_id>                            # H, versions and lists, statuses, hits, queue
$T release <blob_id>
$T advance-version                                        # after HardExpired
```

Also: `write --file <path>` (any bytes; the last segment is zero-padded),
`--retention never|at-height=<N>|owner-release`, `drop-expired <blob_id>` (after `T_open`),
`force-status <index> <status>` (root, forward transitions only).

Without `poc2-dev-params` everything works the same, only slower: `D_v` = 100 blocks, and hard
expiry needs `G` = 2016 blocks plus up to an era; raise `--step-timeout-blocks` accordingly.

## Measurements

### a) Verification benchmarks (no node)

```sh
CARGO_INCREMENTAL=0 cargo run --release -p subspace-poc2-tools --no-default-features --features bench \
  --bin poc2-bench -- --iterations 1000
```

Builds one data segment from random bytes and a live list of `--live-set-len` segments (default
541,000), makes a history-slot solution (offset 0, its history piece from that segment standing
in for history segment 0) and a data-slot solution (offset `H`, the piece at the derived position,
witness with a 20-deep proof) with `ChiaTable` (the node's table) and real KZG, checks that both
verify, then times:

- `verify_solution` history slot and data slot, with the full piece check (`PieceCheckParams`,
  the data-slot one with `data_slot` params), and without a piece check (`piece_check_params:
  None`, what the import queue's verifier runs before block import);
- the data-slot witness check alone (`DataSlotPieceCheckParams::check_witness`) and the Merkle
  membership check alone;
- `LiveSetTree::new`, `live_set_root` and `LiveSetTree::proof` at 541,000 segments.

Options: `--history-slots` (default `M/2`), `--max-pieces-in-sector` (1000), `--live-set-len`,
`--tree-iterations`. `sector_expiration_check_segment_commitment` is `None` in both solutions (one
KZG-free derivation the node adds for both kinds alike).

A debug run (`--iterations 3`, heavy crates optimized in the dev profile) already gave, on the
Mac mini M4: full check ~1.22 ms for both kinds, ~0.58 ms without the piece check, witness check
~1.8 µs, membership ~1.3 µs, tree build ~56 ms, proof ~0.1 µs. Release numbers are the deliverable.

### b) Block import times on the dev chain

Substrate's import queue records per block `substrate_block_verification_and_import_time`
(verifier + `SubspaceBlockImport::import_block`, which runs the full `verify_solution` with the
piece check and executes the block) and `substrate_block_verification_time{result="success"}`
(verifier only: header, proof of space, no piece check). Only blocks from the network go through
the import queue: the authoring node imports its own blocks directly from the slot worker and
records nothing. So run a second, non-farming node that syncs from the first and scrape it:

```sh
# Peer id of node 1 (from its log "Local node identity is: ..."; with --node-key ...01 it is
# 12D3KooWEyoppNCUx8Yx66oV9fJnriXwCcXwDDUA2kj6vnc6iDEp)
target/release/subspace-node run --chain dev --base-path /tmp/poc2-node2 \
  --listen-on /ip4/127.0.0.1/tcp/30334 --allow-private-ips \
  --reserved-peer /ip4/127.0.0.1/tcp/30333/p2p/<node 1 peer id> \
  --dsn-listen-on /ip4/127.0.0.1/tcp/30434 \
  --rpc-listen-on 127.0.0.1:9945 --prometheus-listen-on 127.0.0.1:9616 --sync full

# Record 200 imports, classified by the block's solution and its votes' solutions
$T --rpc ws://127.0.0.1:9945 import-times --metrics http://127.0.0.1:9616/metrics \
  --blocks 200 --csv /tmp/poc2-import-times.csv
```

`import-times` polls the metrics every 100 ms; when the import count grows by exactly one it
attributes the sum's growth to the node's best block (imports that arrive together during
catch-up are skipped and counted). It then reads each block (pre-digest and `vote` extrinsics)
and reports median, p90 and mean of import and verifier time for: all blocks, history-slot vs
data-slot block solutions, and blocks without vs with any data-slot solution (block or vote).
Run it once before the live-set version is active (data slots empty, history solutions only) and
once while the blob is active, or across both. On node 1, `SubspaceBlockImport` also logs a
warning when a block's execution exceeds its weight-based reference time.

## Not verified without a running node

No node or farmer binary was available while this was written, so these parts are only
compile-checked and unit-tested: RPC calls and JSON shapes (`author_submitAndWatchExtrinsic`
statuses, `chain_getBlock`, `state_call` names `SubspaceApi_*`), event and storage decoding against
a live chain, nonce handling for batched `add_records`, the timeline, hit/Plotted observation
(needs the farmer's data-slot support), the second-node sync command and the Prometheus
attribution. Extrinsic encoding and signing, storage key derivation, commitment agreement with the
chain and the piece directory format are covered by unit tests.
