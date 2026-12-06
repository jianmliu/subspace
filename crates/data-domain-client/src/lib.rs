//! PoC-5 for AIP-4, step 4: the Data Domain client (writer, reader, challenger) and the
//! abstractions it shares with storage operators (`data-domain-operator`).
//!
//! - [`chain::Chain`]: submit signed calls, read pallet state and events, and read block-body
//!   data. [`frame`] converts the plain types of [`types`] to and from `pallet-data-domain` in
//!   any runtime; [`mock_chain::MockChain`] (feature `mock-chain`) runs the pallet in process.
//! - [`transport::Transport`]: put and get records by endpoint, with signed ingest receipts;
//!   [`transport::LocalNetwork`] delivers in process.
//! - [`records`]: chunking into `subspace-record-v1` records and their commitments, exactly as
//!   the archiver computes them.
//! - [`writer::Writer`], [`reader::Reader`], [`challenger::Challenger`].

pub mod chain;
pub mod challenger;
pub mod frame;
#[cfg(feature = "mock-chain")]
pub mod mock_chain;
pub mod reader;
pub mod records;
pub mod transport;
pub mod types;
pub mod writer;
