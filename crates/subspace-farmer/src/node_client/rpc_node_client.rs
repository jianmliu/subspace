//! Node client implementation that connects to node via RPC (WebSockets)

use crate::node_client::{NodeClient, NodeClientExt};
use crate::tickets::block_slot_from_digest_logs;
use async_lock::Semaphore;
use async_trait::async_trait;
use futures::{Stream, StreamExt};
use jsonrpsee::core::client::{ClientT, Error as JsonError, SubscriptionClientT};
use jsonrpsee::rpc_params;
use jsonrpsee::ws_client::{WsClient, WsClientBuilder};
use serde::Deserialize;
use std::pin::Pin;
use std::sync::Arc;
use subspace_core_primitives::pieces::{Piece, PieceIndex};
use subspace_core_primitives::segments::{DataSegmentIndex, SegmentHeader, SegmentIndex};
use subspace_core_primitives::{BlockHash, SlotNumber};
use subspace_rpc_primitives::{
    DataSegmentState, DataSlotsInfo, FarmerAppInfo, LiveSetMembership, LiveSetVersionInfo,
    RewardSignatureResponse, RewardSigningInfo, SlotInfo, SolutionResponse,
    TICKET_REJECTED_ERROR_CODE, TicketSubmission,
};

/// TODO: Node is having a hard time responding for many piece requests, specifically this results
///  in subscriptions become broken on the node: https://github.com/paritytech/jsonrpsee/issues/1409
///  This needs to be removed after Substrate upgrade when we can take advantage of new Substrate
///  API that will prevent subscription breakage:
///  https://github.com/paritytech/jsonrpsee/issues/1409#issuecomment-2303914643
const MAX_CONCURRENT_PIECE_REQUESTS: usize = 10;

/// Node client implementation that connects to node via RPC (WebSockets).
///
/// This implementation is supposed to be used on local network and not via public Internet due to
/// sensitive contents.
#[derive(Debug, Clone)]
pub struct RpcNodeClient {
    client: Arc<WsClient>,
    piece_request_semaphore: Arc<Semaphore>,
}

impl RpcNodeClient {
    /// Create a new instance of [`NodeClient`].
    pub async fn new(url: &str) -> Result<Self, JsonError> {
        let client = Arc::new(
            WsClientBuilder::default()
                .max_request_size(20 * 1024 * 1024)
                .build(url)
                .await?,
        );
        let piece_request_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PIECE_REQUESTS));
        Ok(Self {
            client,
            piece_request_semaphore,
        })
    }
}

#[async_trait]
impl NodeClient for RpcNodeClient {
    async fn farmer_app_info(&self) -> anyhow::Result<FarmerAppInfo> {
        Ok(self
            .client
            .request("subspace_getFarmerAppInfo", rpc_params![])
            .await?)
    }

    async fn subscribe_slot_info(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SlotInfo> + Send + 'static>>> {
        let subscription = self
            .client
            .subscribe(
                "subspace_subscribeSlotInfo",
                rpc_params![],
                "subspace_unsubscribeSlotInfo",
            )
            .await?;

        Ok(Box::pin(subscription.filter_map(
            |slot_info_result| async move { slot_info_result.ok() },
        )))
    }

    async fn submit_solution_response(
        &self,
        solution_response: SolutionResponse,
    ) -> anyhow::Result<()> {
        Ok(self
            .client
            .request(
                "subspace_submitSolutionResponse",
                rpc_params![&solution_response],
            )
            .await?)
    }

    async fn subscribe_reward_signing(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = RewardSigningInfo> + Send + 'static>>> {
        let subscription = self
            .client
            .subscribe(
                "subspace_subscribeRewardSigning",
                rpc_params![],
                "subspace_unsubscribeRewardSigning",
            )
            .await?;

        Ok(Box::pin(subscription.filter_map(
            |reward_signing_info_result| async move { reward_signing_info_result.ok() },
        )))
    }

    /// Submit a block signature
    async fn submit_reward_signature(
        &self,
        reward_signature: RewardSignatureResponse,
    ) -> anyhow::Result<()> {
        Ok(self
            .client
            .request(
                "subspace_submitRewardSignature",
                rpc_params![&reward_signature],
            )
            .await?)
    }

    async fn subscribe_archived_segment_headers(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SegmentHeader> + Send + 'static>>> {
        let subscription = self
            .client
            .subscribe(
                "subspace_subscribeArchivedSegmentHeader",
                rpc_params![],
                "subspace_unsubscribeArchivedSegmentHeader",
            )
            .await?;

        Ok(Box::pin(subscription.filter_map(
            |archived_segment_header_result| async move { archived_segment_header_result.ok() },
        )))
    }

    async fn segment_headers(
        &self,
        segment_indices: Vec<SegmentIndex>,
    ) -> anyhow::Result<Vec<Option<SegmentHeader>>> {
        Ok(self
            .client
            .request("subspace_segmentHeaders", rpc_params![&segment_indices])
            .await?)
    }

    async fn piece(&self, piece_index: PieceIndex) -> anyhow::Result<Option<Piece>> {
        let _permit = self.piece_request_semaphore.acquire().await;
        let client = Arc::clone(&self.client);
        // Spawn a separate task to improve concurrency due to slow-ish JSON decoding that causes
        // issues for jsonrpsee
        let piece_fut = tokio::task::spawn(async move {
            client
                .request("subspace_piece", rpc_params![&piece_index])
                .await
        });
        Ok(piece_fut.await??)
    }

    async fn acknowledge_archived_segment_header(
        &self,
        segment_index: SegmentIndex,
    ) -> anyhow::Result<()> {
        Ok(self
            .client
            .request(
                "subspace_acknowledgeArchivedSegmentHeader",
                rpc_params![&segment_index],
            )
            .await?)
    }

    // PoC-2: data-slot RPCs (`subspace_liveSet` and `subspace_liveSetMemberships` are unsafe RPCs:
    // the node must allow them, e.g. `--rpc-methods unsafe`)
    async fn data_slots_info(&self, at: Option<BlockHash>) -> anyhow::Result<DataSlotsInfo> {
        Ok(self
            .client
            .request("subspace_dataSlotsInfo", rpc_params![&at])
            .await?)
    }

    async fn live_set(
        &self,
        version: u32,
        at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<DataSegmentIndex>>> {
        Ok(self
            .client
            .request("subspace_liveSet", rpc_params![version, &at])
            .await?)
    }

    async fn live_set_version_info(
        &self,
        version: u32,
        at: Option<BlockHash>,
    ) -> anyhow::Result<Option<LiveSetVersionInfo>> {
        Ok(self
            .client
            .request("subspace_liveSetVersionInfo", rpc_params![version, &at])
            .await?)
    }

    async fn live_set_memberships(
        &self,
        version: u32,
        live_indexes: Vec<u64>,
        at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<Option<LiveSetMembership>>>> {
        Ok(self
            .client
            .request(
                "subspace_liveSetMemberships",
                rpc_params![version, &live_indexes, &at],
            )
            .await?)
    }

    async fn data_segment(
        &self,
        index: DataSegmentIndex,
        at: Option<BlockHash>,
    ) -> anyhow::Result<Option<DataSegmentState>> {
        Ok(self
            .client
            .request("subspace_dataSegment", rpc_params![&index, &at])
            .await?)
    }

    // PoC-2: `subspace_submitTicket` is an unsafe RPC (allowed on localhost by default,
    // `--rpc-methods unsafe` otherwise); its parameter is `sp_core::Bytes`, hex with `0x`.
    // A rejection is an error with its own code; any other error is a failure to submit.
    async fn submit_ticket(&self, signed_ticket: Vec<u8>) -> anyhow::Result<TicketSubmission> {
        match self
            .client
            .request::<(), _>(
                "subspace_submitTicket",
                rpc_params![format!("0x{}", hex::encode(signed_ticket))],
            )
            .await
        {
            Ok(()) => Ok(TicketSubmission::Submitted),
            Err(JsonError::Call(error)) if error.code() == TICKET_REJECTED_ERROR_CODE => {
                Ok(TicketSubmission::Rejected(error.message().to_string()))
            }
            Err(error) => Err(error.into()),
        }
    }

    // PoC-2: the standard `chain_subscribeNewHeads` (new best blocks); the slot is read from the
    // Subspace pre-runtime digest of each header (see `tickets::block_slot_from_digest_logs`)
    async fn subscribe_block_slots(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SlotNumber> + Send + 'static>>> {
        let subscription = self
            .client
            .subscribe::<HeaderDigestOnly, _>(
                "chain_subscribeNewHeads",
                rpc_params![],
                "chain_unsubscribeNewHeads",
            )
            .await?;

        Ok(Box::pin(subscription.filter_map(|header| async move {
            block_slot_from_digest_logs(&header.ok()?.digest.logs)
        })))
    }
}

/// PoC-2: the digest of a header as `chain_subscribeNewHeads` returns it (other fields ignored)
#[derive(Debug, Deserialize)]
struct HeaderDigestOnly {
    digest: HeaderDigestLogs,
}

#[derive(Debug, Deserialize)]
struct HeaderDigestLogs {
    /// Hex-encoded SCALE `DigestItem`s
    logs: Vec<String>,
}

#[async_trait]
impl NodeClientExt for RpcNodeClient {
    async fn cached_segment_headers(
        &self,
        segment_indices: Vec<SegmentIndex>,
    ) -> anyhow::Result<Vec<Option<SegmentHeader>>> {
        self.segment_headers(segment_indices).await
    }

    async fn last_segment_headers(&self, limit: u32) -> anyhow::Result<Vec<Option<SegmentHeader>>> {
        Ok(self
            .client
            .request("subspace_lastSegmentHeaders", rpc_params![limit])
            .await?)
    }
}
