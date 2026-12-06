//! Node client abstraction
//!
//! During farmer operation it needs to communicate with node, for example to receive slot
//! notifications and send solutions to claim rewards.
//!
//! Implementation is abstracted away behind a trait to allow various implementation depending on
//! use case. Implementation may connect to node via RPC directly, through some kind of networked
//! middleware or even wired without network directly if node and farmer are both running in the
//! same process.

pub mod caching_proxy_node_client;
pub mod rpc_node_client;

use anyhow::anyhow;
use async_trait::async_trait;
use futures::Stream;
use std::fmt;
use std::pin::Pin;
use subspace_core_primitives::pieces::{Piece, PieceIndex};
use subspace_core_primitives::segments::{DataSegmentIndex, SegmentHeader, SegmentIndex};
use subspace_core_primitives::{BlockHash, SlotNumber};
use subspace_rpc_primitives::{
    DataSegmentState, DataSlotsInfo, FarmerAppInfo, LiveSetMembership, LiveSetVersionInfo,
    RewardSignatureResponse, RewardSigningInfo, SlotInfo, SolutionResponse, TicketSubmission,
};

/// Abstraction of the Node Client
#[async_trait]
pub trait NodeClient: fmt::Debug + Send + Sync + 'static {
    /// Get farmer app info
    async fn farmer_app_info(&self) -> anyhow::Result<FarmerAppInfo>;

    /// Subscribe to slot
    async fn subscribe_slot_info(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SlotInfo> + Send + 'static>>>;

    /// Submit a slot solution
    async fn submit_solution_response(
        &self,
        solution_response: SolutionResponse,
    ) -> anyhow::Result<()>;

    /// Subscribe to block signing request
    async fn subscribe_reward_signing(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = RewardSigningInfo> + Send + 'static>>>;

    /// Submit a block signature
    async fn submit_reward_signature(
        &self,
        reward_signature: RewardSignatureResponse,
    ) -> anyhow::Result<()>;

    /// Subscribe to archived segment headers
    async fn subscribe_archived_segment_headers(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SegmentHeader> + Send + 'static>>>;

    /// Get segment headers for the segments
    async fn segment_headers(
        &self,
        segment_indices: Vec<SegmentIndex>,
    ) -> anyhow::Result<Vec<Option<SegmentHeader>>>;

    /// Get piece by index.
    async fn piece(&self, piece_index: PieceIndex) -> anyhow::Result<Option<Piece>>;

    /// Acknowledge segment header.
    async fn acknowledge_archived_segment_header(
        &self,
        segment_index: SegmentIndex,
    ) -> anyhow::Result<()>;

    /// PoC-2: `subspace_dataSlotsInfo`, `H`, `M` and the active live-set version with its length
    /// and root, read at `at` (default: the node's best block). The response names the block it
    /// was read at; pass it as `at` to the other data-slot calls.
    ///
    /// Fails by default: a client without data-slot support must not pretend there are none.
    async fn data_slots_info(&self, _at: Option<BlockHash>) -> anyhow::Result<DataSlotsInfo> {
        Err(anyhow!(
            "Data slots are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: `subspace_liveSet`, the live list of a live-set version at `at`, `None` if unknown
    async fn live_set(
        &self,
        _version: u32,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<DataSegmentIndex>>> {
        Err(anyhow!(
            "Data slots are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: `subspace_liveSetVersionInfo`, root and length of a live-set version at `at`, kept
    /// on chain for every version (also those whose list the node no longer serves), `None` if
    /// unknown. Every live list the farmer keeps or fetches is checked against it.
    async fn live_set_version_info(
        &self,
        _version: u32,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<LiveSetVersionInfo>> {
        Err(anyhow!(
            "Data slots are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: `subspace_liveSetMemberships`, memberships of many indexes of one version's live
    /// list at `at`, `None` if the version is unknown
    async fn live_set_memberships(
        &self,
        _version: u32,
        _live_indexes: Vec<u64>,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<Option<LiveSetMembership>>>> {
        Err(anyhow!(
            "Data slots are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: `subspace_submitTicket`, submit a storage ticket (AIP-6 Section 5.4.4, stage E1):
    /// `signed_ticket` is the SCALE encoding of `sp_consensus_subspace::SignedTicket<PublicKey>`
    /// (see [`crate::tickets`]). The node checks it at its best block and puts it in its
    /// transaction pool as an unsigned extrinsic. A ticket the node rejected (invalid, or refused
    /// by the pool) is [`TicketSubmission::Rejected`] with the node's reason; an error means it
    /// could not be submitted (connection, encoding, RPC not allowed). Unsafe RPC.
    async fn submit_ticket(&self, _signed_ticket: Vec<u8>) -> anyhow::Result<TicketSubmission> {
        Err(anyhow!(
            "Storage tickets are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: slots of the blocks the node imports as its new best block, in order of arrival
    /// (a slot may repeat after a reorg). Storage tickets are accepted only for slots that have a
    /// block (AIP-6 Section 5.4.4, stage E1: the runtime knows the proof of time of those only).
    async fn subscribe_block_slots(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SlotNumber> + Send + 'static>>> {
        Err(anyhow!(
            "Block slots are not supported by this node client (PoC-2)"
        ))
    }

    /// PoC-2: `subspace_dataSegment`, commitment and status of a data segment at `at`
    async fn data_segment(
        &self,
        _index: DataSegmentIndex,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<DataSegmentState>> {
        Err(anyhow!(
            "Data slots are not supported by this node client (PoC-2)"
        ))
    }
}

/// Node Client extension methods that are not necessary for farmer as a library, but might be useful for an app
#[async_trait]
pub trait NodeClientExt: NodeClient {
    /// Get the cached segment headers for the given segment indices.
    /// If there is a cache, it is not updated, to avoid remote denial of service.
    ///
    /// Returns `None` for segment indices that are not in the cache.
    async fn cached_segment_headers(
        &self,
        segment_indices: Vec<SegmentIndex>,
    ) -> anyhow::Result<Vec<Option<SegmentHeader>>>;

    /// Get up to `limit` most recent segment headers.
    /// If there is a cache, it is not updated, to avoid remote denial of service.
    ///
    /// If the node or cache has less than `limit` segment headers, the returned vector will be
    /// shorter. Each returned segment header is wrapped in `Some`.
    async fn last_segment_headers(&self, limit: u32) -> anyhow::Result<Vec<Option<SegmentHeader>>>;
}
