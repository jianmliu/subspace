//! PoC-2: tests of the farmer-side data slots without a node

use super::*;
use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;
use subspace_core_primitives::data_slots::{DataSegmentStatus, verify_live_set_membership};
use subspace_core_primitives::pieces::PieceIndex;
use subspace_core_primitives::segments::{
    HistorySize, SegmentCommitment, SegmentHeader, SegmentIndex,
};
use subspace_rpc_primitives::{
    FarmerAppInfo, RewardSignatureResponse, RewardSigningInfo, SlotInfo, SolutionResponse,
};

const H: u16 = 10;
const M: u16 = 20;
const VERSION: u32 = 1;

fn sector_id() -> SectorId {
    SectorId::new(Blake3Hash::from([7; 32]), 3, HistorySize::ONE)
}

fn live_list() -> Vec<DataSegmentIndex> {
    (0..5).map(|i| DataSegmentIndex(i * 3 + 2)).collect()
}

fn commitment(segment: DataSegmentIndex) -> SegmentCommitment {
    SegmentCommitment::from([segment.0 as u8 + 1; SegmentCommitment::SIZE])
}

/// Node answering only data-slot calls, from fixed chain state
#[derive(Debug)]
struct MockNode {
    /// What `subspace_liveSet` serves; may differ from what the chain committed to
    served_list: Vec<DataSegmentIndex>,
    /// What the chain committed to for the active version
    committed_list: Vec<DataSegmentIndex>,
    statuses: parking_lot::Mutex<HashMap<DataSegmentIndex, DataSegmentStatus>>,
}

impl MockNode {
    fn new(list: Vec<DataSegmentIndex>) -> Self {
        let statuses = list
            .iter()
            .map(|&segment| (segment, DataSegmentStatus::Live))
            .collect();
        Self {
            served_list: list.clone(),
            committed_list: list,
            statuses: parking_lot::Mutex::new(statuses),
        }
    }
}

#[async_trait]
impl NodeClient for MockNode {
    async fn farmer_app_info(&self) -> anyhow::Result<FarmerAppInfo> {
        unimplemented!()
    }

    async fn subscribe_slot_info(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SlotInfo> + Send + 'static>>> {
        unimplemented!()
    }

    async fn submit_solution_response(&self, _: SolutionResponse) -> anyhow::Result<()> {
        unimplemented!()
    }

    async fn subscribe_reward_signing(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = RewardSigningInfo> + Send + 'static>>> {
        unimplemented!()
    }

    async fn submit_reward_signature(&self, _: RewardSignatureResponse) -> anyhow::Result<()> {
        unimplemented!()
    }

    async fn subscribe_archived_segment_headers(
        &self,
    ) -> anyhow::Result<Pin<Box<dyn Stream<Item = SegmentHeader> + Send + 'static>>> {
        unimplemented!()
    }

    async fn segment_headers(
        &self,
        _: Vec<SegmentIndex>,
    ) -> anyhow::Result<Vec<Option<SegmentHeader>>> {
        unimplemented!()
    }

    async fn piece(&self, _: PieceIndex) -> anyhow::Result<Option<Piece>> {
        unimplemented!()
    }

    async fn acknowledge_archived_segment_header(&self, _: SegmentIndex) -> anyhow::Result<()> {
        unimplemented!()
    }

    async fn data_slots_info(&self, _at: Option<BlockHash>) -> anyhow::Result<DataSlotsInfo> {
        Ok(DataSlotsInfo {
            max_pieces_in_sector: M,
            history_slots: H,
            active_live_set_version: Some(VERSION),
            active_live_set_len: Some(self.committed_list.len() as u64),
            active_live_set_root: Some(live_set_root(&self.committed_list)),
            at: [9; 32],
        })
    }

    async fn live_set(
        &self,
        version: u32,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<DataSegmentIndex>>> {
        Ok((version == VERSION).then(|| self.served_list.clone()))
    }

    async fn data_segment(
        &self,
        index: DataSegmentIndex,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<DataSegmentState>> {
        Ok(self
            .statuses
            .lock()
            .get(&index)
            .map(|&status| DataSegmentState {
                index,
                commitment: commitment(index),
                status,
            }))
    }
}

fn test_piece(seed: u8) -> Piece {
    let mut piece = Piece::default();
    piece.as_mut().fill(seed);
    piece
}

#[tokio::test]
async fn dir_source_reads_pieces_with_chain_commitment_and_position() {
    let dir = tempfile::tempdir().unwrap();
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        Some(dir.path().to_path_buf()),
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    let context = data_slots.context().await.unwrap();
    assert_eq!(context.version(), VERSION);
    assert_eq!(context.history_slots(), H);

    let sector_id = sector_id();
    let live_set = data_slots.active_live_set().unwrap();
    let offset = PieceOffset::from(H);
    let (target, segment) = live_set.target(&sector_id, offset).unwrap();
    // Same target as the shared definition
    let expected = derive_data_slot(&sector_id, offset, VERSION, live_list().len() as u64).unwrap();
    assert_eq!(target, expected);
    assert_eq!(segment, live_list()[expected.live_index as usize]);

    // Missing file: slot stays empty
    assert!(
        context
            .data_piece(&sector_id, offset, VERSION)
            .await
            .is_none()
    );

    // File present: served with the commitment and position from chain state
    let path = data_piece_path(dir.path(), segment, target.position);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let piece = test_piece(5);
    fs::write(&path, piece.as_ref()).unwrap();
    let data_piece = context
        .data_piece(&sector_id, offset, VERSION)
        .await
        .unwrap();
    assert_eq!(data_piece.piece.as_ref(), piece.as_ref());
    assert_eq!(data_piece.segment_commitment, commitment(segment));
    assert_eq!(data_piece.position, target.position);

    // Other versions are not served by this run
    assert!(
        context
            .data_piece(&sector_id, offset, VERSION + 1)
            .await
            .is_none()
    );

    // A file of the wrong size is not a piece
    fs::write(&path, [1u8; 10]).unwrap();
    assert!(
        context
            .data_piece(&sector_id, offset, VERSION)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn dir_source_skips_segments_that_do_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        Some(dir.path().to_path_buf()),
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    let sector_id = sector_id();
    let offset = PieceOffset::from(H + 1);
    let (target, segment) = data_slots
        .active_live_set()
        .unwrap()
        .target(&sector_id, offset)
        .unwrap();
    let path = data_piece_path(dir.path(), segment, target.position);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, test_piece(1).as_ref()).unwrap();

    node.statuses
        .lock()
        .insert(segment, DataSegmentStatus::HardExpired);
    let context = data_slots.context().await.unwrap();
    assert!(
        context
            .data_piece(&sector_id, offset, VERSION)
            .await
            .is_none()
    );
    assert!(
        data_slots
            .is_slot_dead(&context, &sector_id, offset, VERSION)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn no_pieces_dir_leaves_data_slots_empty() {
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(node, None, Duration::from_secs(60))
        .await
        .unwrap();
    assert!(data_slots.has_data_slots());
    assert!(!data_slots.can_fill());
    let context = data_slots.context().await.unwrap();
    assert_eq!(context.version(), EMPTY_DATA_SLOT_VERSION);
    assert!(!context.can_fill());
    assert_eq!(context.options().history_slots, H);

    let context = DataSlotsContext::without_data_slots(M);
    assert_eq!(context.options().history_slots, M);
    assert_eq!(context.options().version, EMPTY_DATA_SLOT_VERSION);
}

#[test]
fn live_set_root_check_rejects_mismatch() {
    let list = live_list();
    let root = live_set_root(&list);
    let len = list.len() as u64;

    let live_set = LiveSet::new_checked(VERSION, list.clone(), len, &root).unwrap();
    assert_eq!(live_set.root(), &root);

    // Wrong length
    assert!(LiveSet::new_checked(VERSION, list.clone(), len + 1, &root).is_err());
    // A list that is not the one the chain committed to: reordered, or with a segment swapped
    let mut reordered = list.clone();
    reordered.swap(0, 1);
    assert!(LiveSet::new_checked(VERSION, reordered, len, &root).is_err());
    let mut swapped = list;
    swapped[2] = DataSegmentIndex(999);
    assert!(LiveSet::new_checked(VERSION, swapped, len, &root).is_err());
}

#[tokio::test]
async fn lying_node_list_is_rejected() {
    let mut node = MockNode::new(live_list());
    node.served_list.swap(0, 1);
    let result = DataSlots::new(Arc::new(node), None, Duration::from_secs(60)).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn witness_provider_serves_checked_witnesses_while_segment_counts() {
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    let sector_id = sector_id();
    let root = live_set_root(&live_list());

    for offset in H..M {
        let offset = PieceOffset::from(offset);
        let witness = data_slots
            .data_slot_witness(&sector_id, offset, VERSION)
            .unwrap();
        let target =
            derive_data_slot(&sector_id, offset, VERSION, live_list().len() as u64).unwrap();
        assert_eq!(witness.version, VERSION);
        assert_eq!(witness.live_set_len, live_list().len() as u64);
        assert_eq!(
            witness.data_segment,
            live_list()[target.live_index as usize]
        );
        assert!(verify_live_set_membership(
            &root,
            witness.live_set_len,
            target.live_index,
            witness.data_segment,
            &witness.live_set_proof,
        ));
    }

    // Unknown version: no witness, fetched on refresh (the mock knows only `VERSION`)
    let offset = PieceOffset::from(H);
    assert!(
        data_slots
            .data_slot_witness(&sector_id, offset, VERSION + 1)
            .is_none()
    );
    assert!(
        data_slots
            .state
            .read()
            .wanted_versions
            .contains(&(VERSION + 1))
    );

    // The segment stops counting: no witness after the next refresh
    let segment = data_slots
        .data_slot_witness(&sector_id, offset, VERSION)
        .unwrap()
        .data_segment;
    node.statuses
        .lock()
        .insert(segment, DataSegmentStatus::Demoted);
    data_slots.refresh().await.unwrap();
    assert!(
        data_slots
            .data_slot_witness(&sector_id, offset, VERSION)
            .is_none()
    );
    // Back to counting (e.g. a status the test sets back): witness again
    node.statuses
        .lock()
        .insert(segment, DataSegmentStatus::Plotted);
    data_slots.refresh().await.unwrap();
    assert!(
        data_slots
            .data_slot_witness(&sector_id, offset, VERSION)
            .is_some()
    );
}
