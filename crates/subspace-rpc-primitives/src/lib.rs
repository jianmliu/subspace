//! Primitives for Subspace RPC.

use parity_scale_codec::{Decode, Encode, EncodeLike, Input, Output};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::objects::GlobalObjectMapping;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::segments::{DataSegmentIndex, SegmentCommitment};
use subspace_core_primitives::solutions::{LiveSetProof, RewardSignature, Solution, SolutionRange};
use subspace_core_primitives::{BlockHash, BlockNumber, PublicKey, SlotNumber};
use subspace_farmer_components::FarmerProtocolInfo;
use subspace_networking::libp2p::Multiaddr;

/// Defines a limit for number of segments that can be requested over RPC
pub const MAX_SEGMENT_HEADERS_PER_REQUEST: usize = 1000;

/// Information necessary for farmer application
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FarmerAppInfo {
    /// Genesis hash of the chain
    #[serde(with = "hex")]
    pub genesis_hash: [u8; 32],
    /// Bootstrap nodes for DSN
    pub dsn_bootstrap_nodes: Vec<Multiaddr>,
    /// Whether node is syncing right now
    pub syncing: bool,
    /// How much time farmer has to audit sectors and generate a solution
    pub farming_timeout: Duration,
    /// Protocol info for farmer
    pub protocol_info: FarmerProtocolInfo,
}

impl Encode for FarmerAppInfo {
    fn size_hint(&self) -> usize {
        0_usize
            .saturating_add(Encode::size_hint(&self.genesis_hash))
            .saturating_add(Encode::size_hint(
                &self
                    .dsn_bootstrap_nodes
                    .iter()
                    .map(|addr| addr.as_ref())
                    .collect::<Vec<_>>(),
            ))
            .saturating_add(Encode::size_hint(&self.syncing))
            .saturating_add(Encode::size_hint(&self.farming_timeout))
            .saturating_add(Encode::size_hint(&self.protocol_info))
    }

    fn encode_to<O: Output + ?Sized>(&self, output: &mut O) {
        Encode::encode_to(&self.genesis_hash, output);
        Encode::encode_to(
            &self
                .dsn_bootstrap_nodes
                .iter()
                .map(|addr| addr.as_ref())
                .collect::<Vec<_>>(),
            output,
        );
        Encode::encode_to(&self.syncing, output);
        Encode::encode_to(&self.farming_timeout, output);
        Encode::encode_to(&self.protocol_info, output);
    }
}

impl EncodeLike for FarmerAppInfo {}

impl Decode for FarmerAppInfo {
    fn decode<I: Input>(input: &mut I) -> Result<Self, parity_scale_codec::Error> {
        Ok(FarmerAppInfo {
            genesis_hash: <[u8; 32]>::decode(input)
                .map_err(|error| error.chain("Could not decode `FarmerAppInfo::genesis_hash`"))?,
            dsn_bootstrap_nodes: Vec::<Vec<u8>>::decode(input)
                .map_err(|error| {
                    error.chain("Could not decode `FarmerAppInfo::dsn_bootstrap_nodes`")
                })?
                .into_iter()
                .map(Multiaddr::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    parity_scale_codec::Error::from("Failed to decode bytes as Multiaddr")
                        .chain(error.to_string())
                        .chain("Could not decode `FarmerAppInfo::dsn_bootstrap_nodes`")
                })?,
            syncing: bool::decode(input)
                .map_err(|error| error.chain("Could not decode `FarmerAppInfo::syncing`"))?,
            farming_timeout: Duration::decode(input).map_err(|error| {
                error.chain("Could not decode `FarmerAppInfo::farming_timeout`")
            })?,
            protocol_info: FarmerProtocolInfo::decode(input)
                .map_err(|error| error.chain("Could not decode `FarmerAppInfo::protocol_info`"))?,
        })
    }
}

/// Information about new slot that just arrived
#[derive(Debug, Copy, Clone, Eq, PartialEq, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotInfo {
    /// Slot number
    pub slot_number: SlotNumber,
    /// Global slot challenge
    pub global_challenge: Blake3Hash,
    /// Acceptable solution range for block authoring
    pub solution_range: SolutionRange,
    /// Acceptable solution range for voting
    pub voting_solution_range: SolutionRange,
    /// PoC-2: proof of time of the slot, from which `global_challenge` is derived. Storage
    /// tickets carry it (AIP-6 Section 5.4.1, `Ticket::V0::proof_of_time`).
    pub proof_of_time: PotOutput,
}

/// Response of a slot challenge consisting of an optional solution and
/// the submitter(farmer)'s secret key for block signing.
#[derive(Clone, Debug, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SolutionResponse {
    /// Slot number.
    pub slot_number: SlotNumber,
    /// Solution farmer has for the challenge.
    ///
    /// Corresponds to `slot_number` above.
    pub solution: Solution<PublicKey>,
}

/// Reward info that needs to be signed.
#[derive(Clone, Copy, Debug, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardSigningInfo {
    /// Hash to be signed.
    #[serde(with = "hex")]
    pub hash: [u8; 32],
    /// Public key of the plot identity that should create signature.
    pub public_key: PublicKey,
}

/// Signature in response to reward hash signing request.
#[derive(Clone, Copy, Debug, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardSignatureResponse {
    /// Hash that was signed.
    #[serde(with = "hex")]
    pub hash: [u8; 32],
    /// Pre-header or vote hash signature.
    pub signature: Option<RewardSignature>,
}

/// Response to object mapping subscription, including a block height.
/// Large responses are batched, so the block height can be repeated in different responses.
#[derive(Debug, Clone, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectMappingResponse {
    /// The block number that the object mapping is from.
    pub block_number: BlockNumber,

    /// The object mappings.
    #[serde(flatten)]
    pub objects: GlobalObjectMapping,
}

/// PoC-2: most live-set memberships returned by one `subspace_liveSetMemberships` request: more
/// than the data slots of one sector at `M = 1000`, `φ = 0.5`.
pub const MAX_LIVE_SET_MEMBERSHIPS_PER_REQUEST: usize = 1024;

/// PoC-2: JSON-RPC error code of `subspace_submitTicket` when the node rejects the ticket: invalid
/// at its best block, or refused by its transaction pool. The message says why. Other failures
/// (a bad encoding, the unsafe call denied, a runtime API failure) have other codes.
pub const TICKET_REJECTED_ERROR_CODE: i32 = 9002;

/// PoC-2: what became of a storage ticket submitted to a node (`subspace_submitTicket`)
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub enum TicketSubmission {
    /// In the node's transaction pool
    Submitted,
    /// Rejected by the node ([`TICKET_REJECTED_ERROR_CODE`]), with its reason
    Rejected(String),
}

/// PoC-2: what a farmer needs to plot data slots (AIP-3 Section 5), at the node's best block.
///
/// Farmers fill data slots only at `active_live_set_version` (a newer version fails
/// verification), fetch each version's live list or memberships once (a version's list never
/// changes), and pass `at` to later data-slot RPCs so that all reads see one state.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSlotsInfo {
    /// `M`, pieces per sector
    pub max_pieces_in_sector: u16,
    /// `H = ⌊φ · M⌋`: offsets below are history slots, offsets from it up are data slots. Equal
    /// to `max_pieces_in_sector` while sectors have no data slots.
    pub history_slots: u16,
    /// Latest live-set version active for solutions in the next block; data slots are filled at
    /// it. `None` while no version is active (data slots then stay empty).
    pub active_live_set_version: Option<u32>,
    /// Length of the active version's live list: the modulus of data-slot targets
    pub active_live_set_len: Option<u64>,
    /// Root of the active version's live list, to check a list fetched or a tree built locally
    pub active_live_set_root: Option<Blake3Hash>,
    /// Number of data segments ever registered: every entry of any live list is below it. Bound a
    /// list by it before building a tree (a tree's size follows its largest index).
    pub data_segment_count: u64,
    /// The current era's storage-ticket range `r_t` (AIP-6 Section 5.4.1): a data-slot audit
    /// result within it, for a segment that takes tickets, is a ticket. `None` while unknown.
    pub ticket_range: Option<SolutionRange>,
    /// The measured plotting rate `R̂` in sectors per day (AIP-6 Section 6), `None` while unknown
    pub plotting_rate_estimate: Option<u64>,
    /// Block these values were read at
    pub at: BlockHash,
}

/// PoC-2: root and length of a live-set version, kept on chain for every version (also for
/// versions whose tree items are pruned), to check a list kept or fetched for that version.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSetVersionInfo {
    /// Live-set version
    pub version: u32,
    /// Commitment of the version's live set
    pub root: Blake3Hash,
    /// Number of live segments in the version
    pub len: u64,
}

/// PoC-2: a data segment's place in a live list, with its Merkle proof: everything a data-slot
/// witness needs besides the version (AIP-3 Section 7).
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSetMembership {
    /// Live-set version
    pub version: u32,
    /// Length of that version's live list
    pub live_set_len: u64,
    /// Index into the live list
    pub live_index: u64,
    /// Data segment at that index
    pub data_segment: DataSegmentIndex,
    /// Merkle path of `data_segment` at `live_index`
    pub live_set_proof: LiveSetProof,
}

/// PoC-2: a data segment's commitment and status on chain (AIP-3 Section 4, AIP-6 Section 5.1).
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSegmentState {
    /// Index of the data segment
    pub index: DataSegmentIndex,
    /// Commitment to its 256 record commitments
    pub commitment: SegmentCommitment,
    /// Status
    pub status: DataSegmentStatus,
}

#[cfg(test)]
mod poc2_tests {
    use super::*;

    #[test]
    fn data_slot_types_round_trip_in_scale() {
        let info = DataSlotsInfo {
            max_pieces_in_sector: 1000,
            history_slots: 500,
            active_live_set_version: Some(3),
            active_live_set_len: Some(9),
            active_live_set_root: Some(Blake3Hash::default()),
            data_segment_count: 12,
            ticket_range: Some(1 << 40),
            plotting_rate_estimate: Some(10_000),
            at: [7; 32],
        };
        assert_eq!(
            DataSlotsInfo::decode(&mut info.encode().as_slice()).unwrap(),
            info
        );
        let membership = LiveSetMembership {
            version: 3,
            live_set_len: 9,
            live_index: 4,
            data_segment: DataSegmentIndex(17),
            live_set_proof: LiveSetProof::new(
                [1; 32],
                vec![subspace_core_primitives::data_slots::LiveSetNode::EMPTY; 4],
            )
            .unwrap(),
        };
        assert_eq!(
            LiveSetMembership::decode(&mut membership.encode().as_slice()).unwrap(),
            membership
        );
        let state = DataSegmentState {
            index: DataSegmentIndex(17),
            commitment: SegmentCommitment::default(),
            status: DataSegmentStatus::Plotted,
        };
        assert_eq!(
            DataSegmentState::decode(&mut state.encode().as_slice()).unwrap(),
            state
        );
    }
}
