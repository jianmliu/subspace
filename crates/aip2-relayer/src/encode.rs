//! `pallet-bitcoin-timestamps` on the wire: storage keys and unsigned extrinsics.
//!
//! The relayer does not depend on a runtime crate: the pallet's name in `construct_runtime!`
//! (`BitcoinTimestamps`) gives the storage keys, and its index (15 in `subspace-runtime` and
//! `subspace-test-runtime`) the call encoding.

use pallet_bitcoin_timestamps::{RawHeader, TimestampProof};
use parity_scale_codec::Encode;
use sp_bitcoin_anchor::BlockHash;
use sp_crypto_hashing::{twox_64, twox_128};

/// The pallet's name in `construct_runtime!`.
pub const PALLET_NAME: &str = "BitcoinTimestamps";

/// Index of `submit_headers` in the pallet's calls.
const SUBMIT_HEADERS: u8 = 1;
/// Index of `submit_timestamp`.
const SUBMIT_TIMESTAMP: u8 = 2;
/// Version byte of an unsigned (bare) extrinsic of format 5, as the runtime's
/// `UncheckedExtrinsic::new_bare` encodes it.
const BARE_EXTRINSIC: u8 = 0b0000_0101;

fn value_key(item: &str) -> Vec<u8> {
    let mut key = twox_128(PALLET_NAME.as_bytes()).to_vec();
    key.extend_from_slice(&twox_128(item.as_bytes()));
    key
}

fn twox64_concat_key(item: &str, key: &impl Encode) -> Vec<u8> {
    let encoded = key.encode();
    let mut out = value_key(item);
    out.extend_from_slice(&twox_64(&encoded));
    out.extend_from_slice(&encoded);
    out
}

/// `BitcoinNetwork`: set once the relay is initialized.
pub fn bitcoin_network_key() -> Vec<u8> {
    value_key("BitcoinNetwork")
}

/// `BestHeader`: hash of the canonical tip.
pub fn best_header_key() -> Vec<u8> {
    value_key("BestHeader")
}

/// `Headers[hash]` (identity hasher).
pub fn header_key(hash: &BlockHash) -> Vec<u8> {
    let mut key = value_key("Headers");
    key.extend_from_slice(&hash.encode());
    key
}

/// `CanonicalChain[height]`.
pub fn canonical_key(height: u32) -> Vec<u8> {
    twox64_concat_key("CanonicalChain", &height)
}

/// `EraEnds[era]`.
pub fn era_end_key(era: u32) -> Vec<u8> {
    twox64_concat_key("EraEnds", &era)
}

/// `Timestamps[era]`.
pub fn timestamp_key(era: u32) -> Vec<u8> {
    twox64_concat_key("Timestamps", &era)
}

/// `TimestampsAtHeight[height]`: eras recorded in the Bitcoin block at `height`.
pub fn timestamps_at_height_key(height: u32) -> Vec<u8> {
    twox64_concat_key("TimestampsAtHeight", &height)
}

/// An unsigned extrinsic of the pallet at `pallet_index`, encoded as the node takes it.
fn unsigned_extrinsic(pallet_index: u8, call_index: u8, args: impl Encode) -> Vec<u8> {
    let mut body = vec![BARE_EXTRINSIC, pallet_index, call_index];
    args.encode_to(&mut body);
    // An extrinsic is length-prefixed, like a `Vec<u8>`
    body.encode()
}

/// `submit_headers(headers)`.
pub fn submit_headers(pallet_index: u8, headers: &[RawHeader]) -> Vec<u8> {
    unsigned_extrinsic(pallet_index, SUBMIT_HEADERS, headers)
}

/// `submit_timestamp(proof)`.
pub fn submit_timestamp(pallet_index: u8, proof: &TimestampProof) -> Vec<u8> {
    unsigned_extrinsic(pallet_index, SUBMIT_TIMESTAMP, proof)
}
