//! PoC-4 for AIP-7, step 2: the node components of data availability sampling on the DSN.
//!
//! Design: `aip/aip-7-analysis/poc-4-design.md` (Sections 3–6). This crate is a proof of
//! concept for design validation, not production code.
//!
//! - [`segments`]: the mock chain feed of `Pending` segments and era parameters
//!   ([`segments::PendingFeed`]), and each node's cache of checked commitment manifests.
//! - [`store`]: the [`store::CustodyStore`], rows and proof sets of pending segments by
//!   `(data_index, row)`, with a small cache of extended rows.
//! - [`custody`]: the [`custody::CustodyManager`], which computes the node's custody topics per
//!   era from its routing table and finds a topic's custodians by a DHT lookup cached per era.
//! - [`node`]: [`node::DasNode`], one node's DAS state, its request handlers for the sample,
//!   row and row-offer protocols of `subspace-networking`, and custody intake (fetch, check,
//!   replicate).
//! - [`sampler`]: sampling a pending segment (`k` = 75 secret draws, routed to custodians,
//!   retries within `T_s`, verification against the checked manifest).
//! - [`writer`]: the writer's push of a segment's rows to custodians.
//! - [`metrics`]: per-node counters for the test network.
//! - [`testing`]: helpers for in-process test networks.

pub mod custody;
pub mod metrics;
pub mod node;
pub mod sampler;
pub mod segments;
pub mod store;
pub mod testing;
pub mod writer;

pub use node::{DasConfig, DasNode};
pub use segments::{EraParams, PendingFeed, SegmentAnnouncement};
