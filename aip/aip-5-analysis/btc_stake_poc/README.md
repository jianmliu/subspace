# PoC-6: the Bitcoin side of AIP-5

`src/main.rs` builds the AIP-5 transaction graph and checks every input with **libbitcoinconsensus**: Bitcoin Core's own script verification, built from source by the `bitcoinconsensus` crate (0.106, Core 26) with Taproot enabled. Output: `output.txt`.

```bash
cargo run --release
```

## What is built

| Item | Construction (AIP-5 Section 1; scheme `aigg:staking:we-slash-btc:v1`) |
|---|---|
| Stake output | P2TR, 1 BTC, BIP-341 NUMS internal key (no key path), leaves `<T_end> CLTV DROP <P_op> CHECKSIG` and `<P_op> CHECKSIGVERIFY <P_slash> CHECKSIG` |
| `P_slash` | MuSig2 (BIP-327) aggregate of 3 ceremony parties, untweaked x-only key |
| Ceremony | each party signs the `tx_slash` sighash (SIGHASH_DEFAULT, script path); each partial signature is checked with `PartialSigVerify` (the relation verifiable encryption would prove) and then "encrypted". **Witness encryption is mocked** by XOR with a pad from an escrowed release key |
| `tx_slash` | `nVersion = 3`, no fee; outputs: provably unspendable Taproot burn (NUMS key, single `OP_RETURN` leaf) of `V − 240`, and a P2A anchor of 240 sats |
| CPFP child | `nVersion = 3`; spends the P2A anchor (empty witness) and a fee input (key path) |
| Timelock path | the operator alone, with `nLockTime = T_end` |

## Results (libbitcoinconsensus 2, Taproot flags)

| Check | Expected | Result |
|---|---|---|
| `tx_slash` with the operator's signature and the aggregated `P_slash` signature, after "decryption" | valid | valid |
| `P_slash` signature aggregated from only 2 of 3 partial signatures | invalid | rejected at aggregation |
| slashing leaf with the operator signing for `P_slash` itself | invalid | `ERR_SCRIPT` |
| `tx_slash` with the burn output redirected to the operator, original signatures | invalid | `ERR_SCRIPT` |
| `tx_slash` with a fee taken from the burn output | invalid | `ERR_SCRIPT` |
| CPFP child: P2A anchor input with empty witness | valid | valid |
| CPFP child: fee input | valid | valid |
| timelock leaf at `nLockTime = T_end` | valid | valid |
| timelock leaf at `T_end − 1` | invalid | `ERR_SCRIPT` (CLTV) |
| key-path spend of the stake output | invalid | `ERR_SCRIPT` (NUMS key) |

**Sizes.**
- `tx_slash` is 174 vbytes (696 weight units).
- The CPFP child is 153 vbytes.
- The package is 327 vbytes, so 6,000 sats pay 18.3 sat/vB.

**What this confirms:**
- The two-leaf stake output works as AIP-5 specifies.
- A MuSig2 aggregate key works in tapscript `CHECKSIG`.
- The fixed outputs of `tx_slash` cannot be changed after signing, so neither the operator nor a slasher can redirect the stake or take a fee from it.
- Only the burn and the anchor are possible.
- The timelock path opens exactly at `T_end`.

## Not covered

- **Mempool policy.** libbitcoinconsensus checks consensus only. Not checked:
  - TRUC (BIP-431) topology limits;
  - P2A standardness and its 240-sat value;
  - zero-fee parents relayed as 1-parent-1-child packages;
  - standardness of the Taproot burn output.
  
  These need a Bitcoin Core node in regtest or signet (`submitpackage`, `testmempoolaccept`). That is the next step of PoC-6.
- **Contextual checks.** Block-height finality of `nLockTime`, and the confirmation of the funding transaction, are not checked; only the script's `CHECKLOCKTIMEVERIFY` against the transaction's `nLockTime` is.
- **Witness encryption** is mocked. The scheme's verifiable-encryption proof is represented only by checking each partial signature with `PartialSigVerify` before "encryption".
- **The Bitcoin-only slashing statement (Annex A)** and its proving cost were measured separately (SP1); this PoC covers only the transactions.
