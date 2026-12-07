//! PoC-2 tooling for AIP-3/AIP-6 data segments (implementation plan Section 5).
//!
//! - [`piece_dir`]: the on-disk contract with the farmer (`--poc2-data-pieces-dir`):
//!   `<dir>/data-segment-<index>/piece-<position>.bin`, raw `Piece` bytes.
//! - [`blob`]: data segments and their 256 pieces from blob bytes (writer side of AIP-6).
//! - [`chain`] (feature `driver`): signed extrinsics, storage reads and block inspection over a
//!   node's JSON-RPC.
//! - [`metrics`] (feature `driver`): block import times from a node's Prometheus endpoint.
//!
//! Binaries: `poc2-tools` (blob writer and lifecycle driver, feature `driver`) and `poc2-bench`
//! (verification benchmarks without a node, feature `bench`).

pub mod blob;
#[cfg(feature = "driver")]
pub mod chain;
#[cfg(feature = "driver")]
pub mod metrics;
pub mod piece_dir;
