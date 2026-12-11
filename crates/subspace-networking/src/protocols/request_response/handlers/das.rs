//! Request-response protocols of data availability sampling (AIP-7, PoC-4 design Section 4).
//!
//! - `/subspace/das-sample/0.2.0` ([`DasSampleRequest`]): up to [`DasSampleRequest::MAX_GROUPS`]
//!   cell groups of one row of a data segment; per group, the 16 cells and their Merkle paths to
//!   the segment root, or nothing if the server does not hold it. (0.1.0 carried KZG
//!   multi-proofs; the hash commitments of the 2026-12-08 revision replaced them.)
//! - `/subspace/das-row/0.2.0` ([`DasRowRequest`]): a whole row (the record, 1 MiB), for
//!   custody: the writer's push, replication among custodians, repair, and reconstruction. (0.1.0
//!   also carried the row's FK20 proof set.)
//! - `/subspace/das-row-offer/0.1.0` ([`DasRowOfferRequest`]): the push in the other direction.
//!   The offerer names rows; the receiver answers which it accepts and then fetches them from the
//!   offerer with [`DasRowRequest`], so that a node never accepts unsolicited megabytes.
//! - `/subspace/das-reconstructors/0.1.0` ([`DasReconstructorsRequest`]): a small registry of
//!   reconstructors per era and stratum, kept by the DHT servers closest to a well-known key.
//!   Reconstructors are Kademlia clients, which lookups never return; they announce themselves
//!   to the registry, and samplers ask it for their peer IDs and addresses (PoC-4 step 5).
//!   Since 0.2.0 an announcement may be signed by a farmer key, which registry nodes and samplers
//!   check against the keys eligible in the era ([`DasReconstructorAnnouncement`]).
//! - `/subspace/das-reconstruction/0.1.0` ([`DasReconstructionNotice`]): a reconstructor tells
//!   the other reconstructors that it started on a segment, and the samplers that asked it for
//!   rows it lacked that it recovered them (PoC-4 step 6).
//! - `/subspace/das-fraud-proof/0.1.0` ([`DasFraudProofRequest`]): a proof that a data segment is
//!   inconsistent (AIP-7 Section 4). A node verifies it before acting on it or passing it on, and
//!   passes on at most one per (segment, record): it offers it to connected peers, which fetch it
//!   only if they lack one, standing in for gossip.
//!
//! Messages carry plain bytes; checking them (`subspace-das`) and serving them (`sc-das`) is up
//! to the caller. A sample's index fields are those of the request.

use crate::protocols::request_response::handlers::generic_request_handler::{
    GenericRequest, GenericRequestHandler,
};
use crate::utils::multihash::{Multihash, MultihashCode};
use parity_scale_codec::{Decode, Encode};

/// Cells per group (`c`).
pub const DAS_CELLS_PER_GROUP: usize = 16;
/// Bytes of a cell (a 32-byte scalar).
pub const DAS_CELL_BYTES: usize = 32;
/// Hashes in a group subtree's path to its record root.
pub const DAS_GROUP_PATH_LEN: usize = 12;
/// Hashes in a record root's path to the segment root.
pub const DAS_RECORD_PATH_LEN: usize = 8;

/// The DHT key of a custody topic: `subspace-das`'s 32-byte custody key wrapped in a multihash,
/// placed in the XOR metric as piece-cache keys are.
pub fn das_custody_multihash(custody_key: &[u8; 32]) -> Multihash {
    Multihash::wrap(u64::from(MultihashCode::DasCustodyKey), custody_key)
        .expect("Input never exceeds allocated size; qed")
}

/// Samples of one row: several cell groups per request, because a sampler's draws on the same
/// row go to the same custodians.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasSampleRequest {
    /// Data segment index
    pub data_index: u64,
    /// Row (piece position in the segment)
    pub row: u8,
    /// Cell groups, each below 4,096; at most [`Self::MAX_GROUPS`]
    pub groups: Vec<u16>,
}

impl DasSampleRequest {
    /// Max groups per request.
    pub const MAX_GROUPS: usize = 16;
}

impl GenericRequest for DasSampleRequest {
    const PROTOCOL_NAME: &'static str = "/subspace/das-sample/0.2.0";
    const LOG_TARGET: &'static str = "das-sample-request-response-handler";
    type Response = DasSampleResponse;
}

/// One group's cells and their Merkle paths (1,184 bytes).
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasGroupCells {
    /// The 16 cells, in the order of the group's columns
    pub cells: [[u8; DAS_CELL_BYTES]; DAS_CELLS_PER_GROUP],
    /// Path of the group's subtree root to the record root
    pub group_path: [[u8; 32]; DAS_GROUP_PATH_LEN],
    /// The record root
    pub record_root: [u8; 32],
    /// Path of the record root to the segment root
    pub record_path: [[u8; 32]; DAS_RECORD_PATH_LEN],
}

/// Samples of one row, in the order of the request's groups.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasSampleResponse {
    /// Per requested group, its cells and paths if the server holds them
    pub groups: Vec<Option<DasGroupCells>>,
}

/// Sample request handler
pub type DasSampleRequestHandler = GenericRequestHandler<DasSampleRequest>;

/// A whole row of a data segment.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasRowRequest {
    /// Data segment index
    pub data_index: u64,
    /// Row (piece position in the segment)
    pub row: u8,
}

impl GenericRequest for DasRowRequest {
    const PROTOCOL_NAME: &'static str = "/subspace/das-row/0.2.0";
    const LOG_TARGET: &'static str = "das-row-request-response-handler";
    type Response = DasRowResponse;
}

/// A row: the record, if the server holds it.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasRowResponse {
    /// The record (2^15 32-byte chunks, 1 MiB)
    pub record: Option<Vec<u8>>,
}

/// Row request handler
pub type DasRowRequestHandler = GenericRequestHandler<DasRowRequest>;

/// An offer of rows of one data segment; the receiver fetches the rows it accepts from the
/// offerer with [`DasRowRequest`].
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasRowOfferRequest {
    /// Data segment index
    pub data_index: u64,
    /// Rows offered
    pub rows: Vec<u8>,
}

impl GenericRequest for DasRowOfferRequest {
    const PROTOCOL_NAME: &'static str = "/subspace/das-row-offer/0.1.0";
    const LOG_TARGET: &'static str = "das-row-offer-request-response-handler";
    type Response = DasRowOfferResponse;
}

/// The rows of an offer that the receiver will fetch.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasRowOfferResponse {
    /// Rows accepted
    pub accepted: Vec<u8>,
}

/// Row offer request handler
pub type DasRowOfferRequestHandler = GenericRequestHandler<DasRowOfferRequest>;

/// Announce, or look up, the reconstructors of one stratum in one era at a registry node (one
/// of the DHT servers closest to the stratum's registry key).
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasReconstructorsRequest {
    /// Era
    pub era: u64,
    /// Stratum
    pub stratum: u64,
    /// If set, the sender announces itself (the connection's peer ID) as a reconstructor of the
    /// stratum
    pub announce: Option<DasReconstructorAnnouncement>,
}

/// A reconstructor's announcement: its addresses and, optionally, a farmer key and the key's
/// signature over [`das_reconstructor_announcement_message`].
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasReconstructorAnnouncement {
    /// Encoded multiaddresses
    pub addresses: Vec<Vec<u8>>,
    /// Encoded public key (libp2p protobuf encoding), empty if unsigned
    pub farmer_key: Vec<u8>,
    /// Signature by the farmer key, empty if unsigned
    pub signature: Vec<u8>,
}

/// What a reconstructor's farmer key signs: the era, the stratum and the reconstructor's peer ID,
/// so that a signature cannot be replayed for another peer, era or stratum.
pub fn das_reconstructor_announcement_message(era: u64, stratum: u64, peer: &[u8]) -> Vec<u8> {
    let mut m = b"aip7-reconstructor-announcement".to_vec();
    m.extend_from_slice(&era.to_le_bytes());
    m.extend_from_slice(&stratum.to_le_bytes());
    m.extend_from_slice(peer);
    m
}

impl DasReconstructorsRequest {
    /// Max addresses per announcement.
    pub const MAX_ADDRESSES: usize = 8;
}

impl GenericRequest for DasReconstructorsRequest {
    const PROTOCOL_NAME: &'static str = "/subspace/das-reconstructors/0.2.0";
    const LOG_TARGET: &'static str = "das-reconstructors-request-response-handler";
    type Response = DasReconstructorsResponse;
}

/// The reconstructors a registry node knows for the stratum and era.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasReconstructorsResponse {
    /// Per reconstructor, its encoded peer ID and its announcement (so that the asker can check
    /// the signature itself)
    pub reconstructors: Vec<(Vec<u8>, DasReconstructorAnnouncement)>,
}

/// Reconstructor registry request handler
pub type DasReconstructorsRequestHandler = GenericRequestHandler<DasReconstructorsRequest>;

/// What a reconstruction notice says.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode)]
pub enum DasReconstructionEvent {
    /// The sender started reconstructing the segment (to other reconstructors: count it in the
    /// split of the missing rows)
    Started,
    /// The sender recovered rows of the segment and serves them (to samplers that asked it for
    /// rows it lacked: sample again now)
    Recovered,
}

/// A reconstruction notice about one data segment.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasReconstructionNotice {
    /// Data segment index
    pub data_index: u64,
    /// What happened
    pub event: DasReconstructionEvent,
}

impl GenericRequest for DasReconstructionNotice {
    const PROTOCOL_NAME: &'static str = "/subspace/das-reconstruction/0.1.0";
    const LOG_TARGET: &'static str = "das-reconstruction-request-response-handler";
    type Response = DasReconstructionAck;
}

/// Acknowledgement of a notice.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasReconstructionAck;

/// Reconstruction notice handler
pub type DasReconstructionNoticeHandler = GenericRequestHandler<DasReconstructionNotice>;

/// A fraud proof for one data segment, offered first: a request without `proof` names the
/// (segment, record) the sender holds a valid proof for, and the receiver answers whether it
/// wants it; the sender then sends the proof itself. A node thus receives each proof about once
/// instead of once from every peer.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DasFraudProofRequest {
    /// Data segment index
    pub data_index: u64,
    /// The failing record
    pub record: u16,
    /// The encoded proof (`subspace_archiving::hash_da::FraudProof`, about 1 or 2 MiB), or `None`
    /// for an offer
    pub proof: Option<Vec<u8>>,
}

impl GenericRequest for DasFraudProofRequest {
    const PROTOCOL_NAME: &'static str = "/subspace/das-fraud-proof/0.1.0";
    const LOG_TARGET: &'static str = "das-fraud-proof-request-response-handler";
    /// A proof carrying the full record is about 2 MiB.
    const MAX_REQUEST_SIZE: u64 = 4 * 1024 * 1024;
    type Response = DasFraudProofResponse;
}

/// The answer to an offer or a proof.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub enum DasFraudProofResponse {
    /// To an offer: send the proof
    Wanted,
    /// To an offer: the receiver has a proof for this (segment, record) or is fetching one
    NotWanted,
    /// To a proof: it was valid and new
    Accepted,
    /// To a proof: invalid, already held, or for an unknown segment
    Rejected,
}

/// Fraud proof request handler
pub type DasFraudProofRequestHandler = GenericRequestHandler<DasFraudProofRequest>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_sizes() {
        let group = DasGroupCells {
            cells: [[7; DAS_CELL_BYTES]; DAS_CELLS_PER_GROUP],
            group_path: [[1; 32]; DAS_GROUP_PATH_LEN],
            record_root: [2; 32],
            record_path: [[3; 32]; DAS_RECORD_PATH_LEN],
        };
        // 512 cell bytes and 21 hashes, with no length prefixes for fixed arrays.
        assert_eq!(group.encoded_size(), 1184);
        let response = DasSampleResponse {
            groups: vec![Some(group.clone()), None],
        };
        // Vec length (1 byte compact), Option tags (1 byte each).
        assert_eq!(response.encoded_size(), 1 + 1 + 1184 + 1);
        assert_eq!(
            DasSampleResponse::decode(&mut response.encode().as_slice()).unwrap(),
            response
        );
        let request = DasSampleRequest {
            data_index: 5,
            row: 3,
            groups: vec![1, 4095],
        };
        assert_eq!(request.encoded_size(), 8 + 1 + 1 + 4);
        let offer = DasFraudProofRequest {
            data_index: 5,
            record: 3,
            proof: None,
        };
        assert_eq!(offer.encoded_size(), 8 + 2 + 1);
        let key = das_custody_multihash(&[1; 32]);
        assert_eq!(key.digest(), &[1; 32]);
        assert!(matches!(
            MultihashCode::try_from(key.code()),
            Ok(MultihashCode::DasCustodyKey)
        ));
    }
}
