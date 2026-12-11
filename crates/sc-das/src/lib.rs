//! PoC-4 for AIP-7, steps 2 and 3: the node components of data availability sampling on the DSN.
//! Since the revision of 2026-12-08 the segments are committed by hashes (record and segment
//! roots, two random combinations) instead of KZG; samples carry Merkle paths, custodians run the
//! record check, and a record that fails it becomes a fraud proof ([`fraud`]).
//!
//! Design: `aip/aip-7-analysis/poc-4-design.md` (Sections 3–6). This crate is a proof of
//! concept for design validation, not production code.
//!
//! - [`segments`]: the mock chain feed of `Pending` segments and era parameters
//!   ([`segments::PendingFeed`]), and each node's cache of checked segment manifests.
//! - [`store`]: the [`store::CustodyStore`], rows of pending segments by `(data_index, row)`,
//!   with a small cache of record trees.
//! - [`custody`]: the [`custody::CustodyManager`], which computes the node's custody topics per
//!   era from its routing table and finds a topic's custodians by a DHT lookup cached per era.
//! - [`node`]: [`node::DasNode`], one node's DAS state, its request handlers for the sample,
//!   row and row-offer protocols of `subspace-networking`, and custody intake (fetch, check,
//!   replicate).
//! - [`sampler`]: sampling a pending segment (`k` = 75 secret draws, routed to custodians,
//!   retries within `T_s`, verification of each group's Merkle paths against the segment root).
//! - [`writer`]: the writer's push of a segment's rows to custodians.
//! - [`reconstructor`]: reconstructors (step 3): collect rows of whole strata, recover missing
//!   rows by erasure decoding from any 128 of 256, check them against their committed roots,
//!   and re-seed custodians.
//!
//! Step 3 also added the handover at an era change ([`node::DasNode::ensure_custody`]: new
//! custodians pull their rows from the previous era's custodians, which keep serving for an
//! overlap, [`node::DasConfig::handover_overlap`]), the same pull for joining nodes and repair
//! under churn ([`custody::CustodyManager::refresh_from_lookups`]), and selective serving as an
//! adversary model ([`node::ServePolicy`]).
//! - [`availability`] (step 4): each node's own loop over pending segments: sampling,
//!   re-sampling with back-off after a failed verdict, and the reconstructors' automatic
//!   trigger (on `mark_live` with failed sampling or failing samplers' requests), with
//!   re-seeding split among several reconstructors.
//! - [`discovery`] (step 5): reconstructors announce themselves per era and stratum to a
//!   registry kept by the DHT servers closest to a well-known key; samplers look them up there.
//!   Step 5 also added a re-sampling budget, a confirmation of the reconstructors' trigger (b)
//!   by pulling the rows samplers asked for, and the eviction of undialable peers from cached
//!   custodian sets.
//! - [`metrics`]: per-node counters for the test network.
//! - [`testing`]: helpers for in-process test networks.

pub mod availability;
pub mod custody;
pub mod discovery;
pub mod fraud;
pub mod metrics;
pub mod node;
pub mod reconstructor;
pub mod sampler;
pub mod segments;
pub mod store;
pub mod testing;
pub mod writer;

pub use availability::ResampleBudget;
pub use discovery::DiscoveryPolicy;
pub use node::{DasConfig, DasNode, EarlyStart, ReconstructPolicy};
pub use segments::{EraParams, PendingFeed, SegmentAnnouncement};
