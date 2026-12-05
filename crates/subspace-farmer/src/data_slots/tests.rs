//! PoC-2: tests of the farmer-side data slots without a node

use super::*;
use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, live_set_root, verify_live_set_membership,
};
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

/// Node answering only data-slot calls, from chain state the test changes
#[derive(Debug)]
struct MockNode {
    /// Active version
    active: parking_lot::Mutex<u32>,
    /// What the chain committed to for each version
    committed: parking_lot::Mutex<HashMap<u32, Vec<DataSegmentIndex>>>,
    /// Versions whose tree the node still keeps, i.e. serves through `subspace_liveSet`
    kept: parking_lot::Mutex<HashSet<u32>>,
    /// What `subspace_liveSet` serves for the active version instead of the committed list, if set
    lie: Option<Vec<DataSegmentIndex>>,
    statuses: parking_lot::Mutex<HashMap<DataSegmentIndex, DataSegmentStatus>>,
}

impl MockNode {
    fn new(list: Vec<DataSegmentIndex>) -> Self {
        let node = Self {
            active: parking_lot::Mutex::new(VERSION),
            committed: parking_lot::Mutex::default(),
            kept: parking_lot::Mutex::default(),
            lie: None,
            statuses: parking_lot::Mutex::default(),
        };
        node.add_version(VERSION, list);
        node
    }

    /// Commit `list` as `version`, kept and with every segment live
    fn add_version(&self, version: u32, list: Vec<DataSegmentIndex>) {
        let mut statuses = self.statuses.lock();
        for &segment in &list {
            statuses.insert(segment, DataSegmentStatus::Live);
        }
        self.committed.lock().insert(version, list);
        self.kept.lock().insert(version);
    }

    /// Make `version` active and keep only it and the one before it, as the runtime does
    fn activate(&self, version: u32) {
        *self.active.lock() = version;
        self.kept.lock().retain(|&kept| kept + 1 >= version);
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
        let active = *self.active.lock();
        let committed = self.committed.lock()[&active].clone();
        Ok(DataSlotsInfo {
            max_pieces_in_sector: M,
            history_slots: H,
            active_live_set_version: Some(active),
            active_live_set_len: Some(committed.len() as u64),
            active_live_set_root: Some(live_set_root(&committed)),
            at: [9; 32],
        })
    }

    async fn live_set(
        &self,
        version: u32,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Vec<DataSegmentIndex>>> {
        if !self.kept.lock().contains(&version) {
            return Ok(None);
        }
        if version == *self.active.lock()
            && let Some(lie) = &self.lie
        {
            return Ok(Some(lie.clone()));
        }
        Ok(self.committed.lock().get(&version).cloned())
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

    let live_set = LiveSet::new_checked(VERSION, &list, len, &root).unwrap();
    assert_eq!(live_set.root(), &root);

    // Wrong length
    assert!(LiveSet::new_checked(VERSION, &list, len + 1, &root).is_err());
    // A list that is not the one the chain committed to: a segment swapped or dropped
    let mut swapped = list.clone();
    swapped[2] = DataSegmentIndex(999);
    assert!(LiveSet::new_checked(VERSION, &swapped, len, &root).is_err());
    assert!(LiveSet::new_checked(VERSION, &list[1..], len - 1, &root).is_err());
    // The sum tree commits to the set: a reordered list is the same list, `live_v[i]` being the
    // `i`-th live segment in increasing order
    let mut reordered = list.clone();
    reordered.reverse();
    let reordered = LiveSet::new_checked(VERSION, &reordered, len, &root).unwrap();
    assert_eq!(reordered.segments(), list.as_slice());
}

#[tokio::test]
async fn lying_node_list_is_rejected() {
    let mut node = MockNode::new(live_list());
    let mut lie = live_list();
    lie[0] = DataSegmentIndex(1_000);
    node.lie = Some(lie);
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

fn tree_witness_verifies(
    data_slots: &DataSlots,
    list: &[DataSegmentIndex],
    version: u32,
    offset: PieceOffset,
) -> bool {
    let sector_id = sector_id();
    let Some(witness) = data_slots.data_slot_witness(&sector_id, offset, version) else {
        return false;
    };
    let target = derive_data_slot(&sector_id, offset, version, list.len() as u64).unwrap();
    witness.version == version
        && verify_live_set_membership(
            &live_set_root(list),
            witness.live_set_len,
            target.live_index,
            witness.data_segment,
            &witness.live_set_proof,
        )
}

fn list_v2() -> Vec<DataSegmentIndex> {
    // Version 2 drops none of version 1's segments, so slots at version 1 keep counting
    live_list()
        .into_iter()
        .chain((0..4).map(|i| DataSegmentIndex(300 + i * 7)))
        .collect()
}

/// A version kept while it was active still yields witnesses after the node stops serving it,
/// also after a restart (reload from the farm directory)
#[tokio::test]
async fn kept_live_set_outlives_the_node_window() {
    let farm = tempfile::tempdir().unwrap();
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).unwrap();
    let path = live_set_path(&farm.path().join(LIVE_SETS_DIR), VERSION);
    assert!(path.exists(), "active version kept on registration");

    // Versions 2 and 3 become active; the node no longer serves version 1
    node.add_version(2, list_v2());
    node.activate(2);
    data_slots.refresh().await.unwrap();
    assert!(live_set_path(&farm.path().join(LIVE_SETS_DIR), 2).exists());
    node.add_version(3, list_v2());
    node.activate(3);
    data_slots.refresh().await.unwrap();
    assert!(node.live_set(VERSION, None).await.unwrap().is_none());

    let offset = PieceOffset::from(H);
    assert!(tree_witness_verifies(
        &data_slots,
        &live_list(),
        VERSION,
        offset
    ));
    let context = data_slots.context().await.unwrap();
    assert!(
        !data_slots
            .is_slot_dead(&context, &sector_id(), offset, VERSION)
            .await
            .unwrap()
    );
    drop(data_slots);

    // Restart: version 1 is loaded from the farm, the node is never asked for it
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert!(!tree_witness_verifies(
        &data_slots,
        &live_list(),
        VERSION,
        offset
    ));
    data_slots.add_farm_directory(farm.path()).unwrap();
    for offset in H..M {
        assert!(tree_witness_verifies(
            &data_slots,
            &live_list(),
            VERSION,
            PieceOffset::from(offset)
        ));
    }
    let context = data_slots.context().await.unwrap();
    assert!(
        !data_slots
            .is_slot_dead(&context, &sector_id(), offset, VERSION)
            .await
            .unwrap()
    );

    // A version neither kept nor served: no witness, wanted once, logged once
    assert!(
        data_slots
            .data_slot_witness(&sector_id(), offset, 7)
            .is_none()
    );
    data_slots.refresh().await.unwrap();
    assert!(data_slots.state.read().missing_versions.contains(&7));
}

/// Kept files that do not decode or whose list does not match the root or length recorded with
/// them are rejected (and removed); a kept file of another version is rejected too
#[tokio::test]
async fn tampered_kept_live_set_is_rejected() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let list = list_v2();
    let root = live_set_root(&list);
    let write = |version: u32, persisted: PersistedLiveSet| {
        fs::write(live_set_path(&dir, version), persisted.encode()).unwrap();
    };
    // Wrong root
    write(
        11,
        PersistedLiveSet {
            version: 11,
            len: list.len() as u64,
            root: Blake3Hash::from([1; 32]),
            segments: list.clone(),
        },
    );
    // Wrong length
    write(
        12,
        PersistedLiveSet {
            version: 12,
            len: list.len() as u64 + 1,
            root,
            segments: list.clone(),
        },
    );
    // A segment changed under the recorded root
    let mut changed = list.clone();
    changed[0] = DataSegmentIndex(1_000);
    write(
        13,
        PersistedLiveSet {
            version: 13,
            len: list.len() as u64,
            root,
            segments: changed,
        },
    );
    // Another version's file
    write(
        14,
        PersistedLiveSet {
            version: 15,
            len: list.len() as u64,
            root,
            segments: list.clone(),
        },
    );
    // Not SCALE
    fs::write(live_set_path(&dir, 16), [1, 2, 3]).unwrap();
    // Good
    write(
        17,
        PersistedLiveSet {
            version: 17,
            len: list.len() as u64,
            root,
            segments: list.clone(),
        },
    );
    assert!(LiveSet::read(&live_set_path(&dir, 11), 11).is_err());
    assert!(LiveSet::read(&live_set_path(&dir, 12), 12).is_err());
    assert!(LiveSet::read(&live_set_path(&dir, 13), 13).is_err());
    assert!(LiveSet::read(&live_set_path(&dir, 14), 14).is_err());
    assert!(LiveSet::read(&live_set_path(&dir, 16), 16).is_err());
    assert_eq!(
        LiveSet::read(&live_set_path(&dir, 17), 17).unwrap().root(),
        &root
    );

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(node, None, Duration::from_secs(60))
        .await
        .unwrap();
    data_slots.add_farm_directory(farm.path()).unwrap();
    let state = data_slots.state.read();
    for version in [11, 12, 13, 14, 16] {
        assert!(!state.live_sets.contains_key(&version), "{version}");
        assert!(!live_set_path(&dir, version).exists(), "{version}");
    }
    assert!(state.checked.contains(&17));
    assert!(state.checked.contains(&VERSION));
}

/// Pruning removes kept lists no data slot uses, and never the active version, the one before it
/// or newer ones
#[tokio::test]
async fn pruning_removes_unused_versions_only() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).unwrap();
    for version in 2..=5 {
        node.add_version(version, list_v2());
        node.activate(version);
        data_slots.refresh().await.unwrap();
    }
    for version in 1..=5 {
        assert!(live_set_path(&dir, version).exists(), "{version}");
    }

    // Slots use versions 2 and 5; 4 is the one before the active version 5
    data_slots.prune_live_sets(farm.path(), &HashSet::from([2, 5]));
    let kept = (1..=5)
        .filter(|&version| live_set_path(&dir, version).exists())
        .collect::<Vec<_>>();
    assert_eq!(kept, vec![2, 4, 5]);
    {
        let state = data_slots.state.read();
        assert!(!state.live_sets.contains_key(&1));
        assert!(!state.live_sets.contains_key(&3));
        assert!(state.live_sets.contains_key(&2));
    }
    // Slots at version 2 still get witnesses; pruned versions none (the node no longer has them)
    let offset = PieceOffset::from(H);
    assert!(tree_witness_verifies(&data_slots, &list_v2(), 2, offset));
    assert!(
        data_slots
            .data_slot_witness(&sector_id(), offset, 1)
            .is_none()
    );

    // Nothing in use any more: only the window is left
    data_slots.prune_live_sets(farm.path(), &HashSet::new());
    let kept = (1..=5)
        .filter(|&version| live_set_path(&dir, version).exists())
        .collect::<Vec<_>>();
    assert_eq!(kept, vec![4, 5]);
}

/// A kept list that is self-consistent but not what the chain committed to (e.g. a farm reused
/// on a new chain) is replaced from the node when its version becomes active
#[tokio::test]
async fn kept_live_set_of_another_chain_is_replaced_when_active() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let stale = vec![DataSegmentIndex(40), DataSegmentIndex(41)];
    LiveSet::new(2, &stale)
        .write(&live_set_path(&dir, 2))
        .unwrap();

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).unwrap();

    node.add_version(2, list_v2());
    node.activate(2);
    data_slots.refresh().await.unwrap();
    assert_eq!(data_slots.active_live_set().unwrap().segments(), list_v2());
    assert_eq!(
        LiveSet::read(&live_set_path(&dir, 2), 2).unwrap().root(),
        &live_set_root(&list_v2())
    );
    assert!(tree_witness_verifies(
        &data_slots,
        &list_v2(),
        2,
        PieceOffset::from(H)
    ));
}
