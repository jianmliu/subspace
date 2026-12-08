# aip2-relayer

The relayer of AIP-2 Section 6: Bitcoin timestamps of Autonomys eras, for
[`pallet-bitcoin-timestamps`](../pallet-bitcoin-timestamps). Design:
[`poc-3-fork-design.md`](../../aip/aip-2-analysis/poc-3-fork-design.md), Section 8.3.

Each step (every 30 s by default) it:

1. **relays headers**: finds where the pallet's header chain and Bitcoin Core's best chain meet, and
   submits the missing headers (unsigned `submit_headers`, up to 500 per step);
2. **posts commitments**: for every era whose last block is 100 blocks deep (the archiving point)
   and that has no timestamp yet, it builds the 72-byte commitment from the era end the pallet
   recorded (`EraEnds`). The wallet then funds, signs and broadcasts a transaction whose outputs are
   the commitment, a 330-sat Taproot output whose key is the reward account, and the change. The
   transaction signals replace-by-fee. The first fee rate is the wallet's estimate for 36 blocks
   (6 h, the timeliness slack), or 1 sat/vB with no estimate. After each Bitcoin block that leaves
   the transaction out, the relayer raises the rate 1.5 times, and by at least Bitcoin Core's
   1 sat/vB incremental relay fee, up to 1,500 sat/vB;
3. **submits proofs**: once the transaction has 6 confirmations and the pallet's canonical chain
   holds its block that deep, it submits the transaction and its Merkle branch (unsigned
   `submit_timestamp`). If the pallet reverts the timestamp after a Bitcoin reorganization, the era
   has no timestamp again, and the relayer proves the transaction in the block that has it now.

What it posted is kept in a state file (`aip2-relayer-state.json`), so a restart does not post
again. Every fee bump is kept too, because any version may be the one that is mined.

## Running

Bitcoin Core 28 or later (JSON-RPC 2.0 replies), with a funded descriptor wallet:

```bash
bitcoind -daemon
bitcoin-cli createwallet relayer
aip2-relayer --bitcoin-rpc http://127.0.0.1:8332/wallet/relayer \
  --bitcoin-cookie ~/.bitcoin/.cookie \
  run --node ws://127.0.0.1:9944 --reward-account <SS58 account>
```

`--bitcoin-user` and `--bitcoin-password` (or `AIP2_BITCOIN_USER` and `AIP2_BITCOIN_PASSWORD`)
replace the cookie. Other options of `run`:

- `--pallet-index` (15);
- the pallet's `--confirmation-depth` (6) and `--max-reorg-depth` (144);
- `--max-timestamps-per-block` (16), the pallet's `MaxTimestampsPerBitcoinBlock`: at most this many commitments wait unconfirmed, and one left out of a full block is posted again;
- `--era-depth` (100) and `--first-era`;
- fees: `--min-fee-rate`, `--max-fee-rate` and `--bump-after-blocks`.

The relay needs a starting point: the pallet's genesis config, or the root call `initialize`.
`checkpoint` prints one in the config's JSON form, with 11 headers ending at the given height (the
relay's base), and the time of the base's retarget block if it is not among them:

```bash
aip2-relayer --bitcoin-rpc ... checkpoint --height 977760
```

## The reward output

The relayer checks every transaction before broadcasting it: the commitment must be present, and
the first Taproot output after it must be the reward account. The wallet places its change output
at random. Bitcoin Core 29's `bumpfee` moved it in front of the commitment in a test run, and it
could equally have landed between the commitment and the reward output, where it would take the
reward. So the relayer:

- funds with `change_type: bech32`, so the change is never a Taproot output (a fee bump keeps the
  original change address);
- replaces with `psbtbumpfee`, signs with `walletprocesspsbt`, checks, then calls
  `sendrawtransaction`. `bumpfee` would broadcast before the check.

The pallet pays the account whose 32 bytes are the key of the first Taproot output after the
commitment. The relayer therefore adds an output to the reward account's own public key, at the
330-sat Taproot dust limit; Bitcoin can never spend it. The design's cheaper variant puts the
change output's key there instead (43 vB and 330 sats less). That key is a Bitcoin wallet key,
and nobody holds an sr25519 secret key for an Autonomys account with those bytes, so the reward
would be paid but could never be spent. That variant needs another way to claim the reward, for
example a signature by the Bitcoin key.

## Tests

```bash
cargo test -p aip2-relayer
```

- **Unit tests:** Merkle branches (every index for 1 to 17 transactions, and block 100,000's real
  root), the unfunded transaction's layout, and Bitcoin Core's replies.
- **`tests/dev_chain.rs`:** the relayer against the farmerless development chain:
  `subspace-test-runtime` with the pallet (eras of 20 blocks, era depth 2) in a `MockConsensusNode`,
  over its JSON-RPC server. Bitcoin is an in-memory regtest node in the test (`tests/common`): it
  mines real regtest blocks (proof of work, Merkle roots, the median-time-past rule), and its
  wallet builds transactions as Bitcoin Core's would. The tests:
  - the relayer's call and storage-key encodings equal the runtime's;
  - two eras are timestamped and timely, and the reward goes to the account named in the
    transaction, once per era;
  - miners leave the commitment out for four blocks: the relayer bumps the fee after each block,
    and after a restart from its state file it posts nothing new and proves the last replacement;
  - a Bitcoin reorganization moves the commitment two blocks higher: the pallet reverts the
    timestamp, the relayer proves the same transaction in its new block, and the reward is not
    paid again.

- **`tests/bitcoin_core.rs`** (ignored unless asked, because it needs the binary): the same chain,
  with `bitcoind -regtest` started by the test and its wallet funding and signing. The relay's
  checkpoint comes from Core (`checkpoint`). The test checks that:
  - the commitment is posted;
  - when miners leave it out of a block (`prioritisetransaction`), the relayer replaces it with
    `psbtbumpfee`;
  - the replacement is proved;
  - in the mined transaction, the only Taproot output is the reward account's, after the
    commitment, at 330 sats;
  - after `invalidateblock` and a longer branch, the pallet reverts the timestamp, the relayer proves
    it again, and the reward is paid once.

  Passed with Bitcoin Core 29.0 (5 runs of 5):

  ```bash
  AIP2_BITCOIND=/path/to/bitcoind cargo test -p aip2-relayer --test bitcoin_core -- --ignored
  ```
