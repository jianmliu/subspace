//! PoC-1 for AIP-3 (retention predicates) and AIP-6 (blob ingestion): data segments built from
//! record commitments, data slots, live-set versions, and verification of data-slot solutions.
//!
//! Design: `aigg-spec/proposals/ai3/poc/poc-1-data-segments-design.md`. This crate is a proof of
//! concept for design validation, not production code.
//!
//! Data segments form their own header chain and index space (design option B), so block-history
//! segments, their `SegmentHeader`, and their piece indices are untouched.

pub mod builder;
pub mod header;
pub mod live_set;
pub mod slots;
pub mod verify;
