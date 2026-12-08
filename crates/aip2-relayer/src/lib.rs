//! The AIP-2 Section 6 relayer: Bitcoin timestamps of Autonomys eras.
//!
//! It runs next to a node and a Bitcoin Core wallet (design: `poc-3-fork-design.md`, Section 8.3)
//! and, every step ([`Relayer::step`]):
//!
//! 1. **Relays headers.** Brings `pallet-bitcoin-timestamps`' header chain up to Bitcoin Core's
//!    best chain: finds where they meet and submits the missing headers (unsigned
//!    `submit_headers`), one batch per step.
//! 2. **Posts commitments.** For every era whose last block is `era_depth` blocks deep (the
//!    archiving point) and that has no timestamp yet, it builds the 72-byte commitment from the
//!    era end the pallet recorded, and has the wallet fund, sign and broadcast a transaction with
//!    the commitment output followed by a Taproot output whose key is the reward account
//!    (AIP-2 Section 6: the reward goes to a key named in the transaction, so the proof cannot be
//!    front-run). The transaction signals replace-by-fee; the fee rate starts at the wallet's
//!    estimate and is raised after each Bitcoin block that does not include it, up to a cap.
//! 3. **Submits proofs.** Once the transaction has `confirmation_depth` confirmations and the
//!    pallet's canonical chain holds its block that deep, it submits the transaction and its
//!    Merkle branch (unsigned `submit_timestamp`). If the pallet later reverts the timestamp
//!    (a Bitcoin reorganization), the era has no timestamp again, and the relayer proves the
//!    transaction in the block that includes it now.
//!
//! What it has posted is kept in a state file, so a restart does not post again.

pub mod bitcoin;
pub mod core_rpc;
pub mod encode;
pub mod node;
pub mod relayer;

pub use relayer::{Config, FeePolicy, Relayer, State};
