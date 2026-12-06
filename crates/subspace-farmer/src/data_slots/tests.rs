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
/// Data segments on chain in the mock: every list of the tests is below it
pub(crate) const SEGMENT_COUNT: u64 = 400;
/// Storage-ticket range the mock reports
const TICKET_RANGE: SolutionRange = 1 << 50;

fn sector_id() -> SectorId {
    SectorId::new(Blake3Hash::from([7; 32]), 3, HistorySize::ONE)
}

pub(crate) fn live_list() -> Vec<DataSegmentIndex> {
    (0..5).map(|i| DataSegmentIndex(i * 3 + 2)).collect()
}

fn commitment(segment: DataSegmentIndex) -> SegmentCommitment {
    SegmentCommitment::from([segment.0 as u8 + 1; SegmentCommitment::SIZE])
}

/// Node answering only data-slot calls, from chain state the test changes
#[derive(Debug)]
pub(crate) struct MockNode {
    /// Active version
    active: parking_lot::Mutex<u32>,
    /// What the chain committed to for each version
    committed: parking_lot::Mutex<HashMap<u32, Vec<DataSegmentIndex>>>,
    /// Versions whose tree the node still keeps, i.e. serves through `subspace_liveSet`
    kept: parking_lot::Mutex<HashSet<u32>>,
    /// What `subspace_liveSet` serves for the active version instead of the committed list, if set
    lie: Option<Vec<DataSegmentIndex>>,
    statuses: parking_lot::Mutex<HashMap<DataSegmentIndex, DataSegmentStatus>>,
    /// Whether `subspace_liveSetVersionInfo` fails (e.g. the node is unreachable)
    fail_version_info: std::sync::atomic::AtomicBool,
    /// `DataSlotsInfo::data_segment_count` the node reports
    segment_count: AtomicU64,
}

impl MockNode {
    pub(crate) fn new(list: Vec<DataSegmentIndex>) -> Self {
        let node = Self {
            active: parking_lot::Mutex::new(VERSION),
            committed: parking_lot::Mutex::default(),
            kept: parking_lot::Mutex::default(),
            lie: None,
            statuses: parking_lot::Mutex::default(),
            fail_version_info: std::sync::atomic::AtomicBool::new(false),
            segment_count: AtomicU64::new(SEGMENT_COUNT),
        };
        node.add_version(VERSION, list);
        node
    }

    /// Commit `list` as `version`, kept and with every segment live
    pub(crate) fn add_version(&self, version: u32, list: Vec<DataSegmentIndex>) {
        let mut statuses = self.statuses.lock();
        for &segment in &list {
            statuses.insert(segment, DataSegmentStatus::Live);
        }
        self.committed.lock().insert(version, list);
        self.kept.lock().insert(version);
    }

    /// Make `version` active and keep only it and the one before it, as the runtime does
    pub(crate) fn activate(&self, version: u32) {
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
            data_segment_count: self.segment_count.load(Ordering::Relaxed),
            ticket_range: Some(TICKET_RANGE),
            plotting_rate_estimate: None,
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

    async fn live_set_version_info(
        &self,
        version: u32,
        _at: Option<BlockHash>,
    ) -> anyhow::Result<Option<LiveSetVersionInfo>> {
        if self
            .fail_version_info
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(anyhow::anyhow!("node unreachable"));
        }
        // Roots and lengths are never pruned on chain
        Ok(self
            .committed
            .lock()
            .get(&version)
            .map(|list| version_info(version, list)))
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

/// What chain state holds for `version` with live list `list`
fn version_info(version: u32, list: &[DataSegmentIndex]) -> LiveSetVersionInfo {
    LiveSetVersionInfo {
        version,
        root: live_set_root(list),
        len: list.len() as u64,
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
    let expected = version_info(VERSION, &list);

    let live_set = LiveSet::new_checked(&list, SEGMENT_COUNT, &expected).unwrap();
    assert_eq!(live_set.root(), &expected.root);

    // Wrong length
    let longer = LiveSetVersionInfo {
        len: expected.len + 1,
        ..expected.clone()
    };
    assert!(LiveSet::new_checked(&list, SEGMENT_COUNT, &longer).is_err());
    // Another version's root and length
    let other_version = LiveSetVersionInfo {
        version: VERSION + 1,
        ..expected.clone()
    };
    assert!(
        LiveSet::new(VERSION, &list, SEGMENT_COUNT)
            .unwrap()
            .check(&other_version)
            .is_err()
    );
    // A list that is not the one the chain committed to: a segment swapped or dropped
    let mut swapped = list.clone();
    swapped[2] = DataSegmentIndex(399);
    assert!(LiveSet::new_checked(&swapped, SEGMENT_COUNT, &expected).is_err());
    assert!(
        LiveSet::new_checked(
            &list[1..],
            SEGMENT_COUNT,
            &LiveSetVersionInfo {
                len: expected.len - 1,
                ..expected.clone()
            }
        )
        .is_err()
    );
    // The sum tree commits to the set: a reordered list is the same list, `live_v[i]` being the
    // `i`-th live segment in increasing order
    let mut reordered = list.clone();
    reordered.reverse();
    let reordered = LiveSet::new_checked(&reordered, SEGMENT_COUNT, &expected).unwrap();
    assert_eq!(reordered.segments(), list.as_slice());
}

/// Review bug 1: a list naming a data segment at or above the number on chain (or longer than
/// it) is rejected before a tree is built; a tree sized by `u64::MAX / 2` would not fit in memory,
/// so reaching this assertion shows nothing was allocated for it
#[test]
fn unbounded_list_is_rejected_before_building_a_tree() {
    let huge = vec![DataSegmentIndex(2), DataSegmentIndex(u64::MAX / 2)];
    assert!(LiveSet::new(VERSION, &huge, SEGMENT_COUNT).is_err());
    assert!(check_live_list_bounds(VERSION, &huge, SEGMENT_COUNT).is_err());
    // At the bound: the index must be below the count
    assert!(LiveSet::new(VERSION, &[DataSegmentIndex(SEGMENT_COUNT)], SEGMENT_COUNT).is_err());
    assert!(
        LiveSet::new(
            VERSION,
            &[DataSegmentIndex(SEGMENT_COUNT - 1)],
            SEGMENT_COUNT
        )
        .is_ok()
    );
    // Longer than the number of segments on chain
    let duplicates = vec![DataSegmentIndex(1); 3];
    assert!(LiveSet::new(VERSION, &duplicates, 2).is_err());

    // Kept file with a huge index, recording the chain's root and length
    let dir = tempfile::tempdir().unwrap();
    let path = live_set_path(dir.path(), VERSION);
    let expected = version_info(VERSION, &live_list());
    fs::write(
        &path,
        PersistedLiveSet {
            version: VERSION,
            len: expected.len,
            root: expected.root,
            segments: huge,
        }
        .encode(),
    )
    .unwrap();
    assert!(LiveSet::read(&path, &expected, SEGMENT_COUNT).is_err());
    // Kept file larger than any list bounded by the count could be
    fs::write(&path, vec![0u8; 8 * SEGMENT_COUNT as usize + 100]).unwrap();
    let error = LiveSet::read(&path, &expected, SEGMENT_COUNT).unwrap_err();
    assert!(error.to_string().contains("bytes"), "{error}");
}

#[tokio::test]
async fn node_list_with_huge_index_is_rejected() {
    let mut node = MockNode::new(live_list());
    let mut lie = live_list();
    lie[0] = DataSegmentIndex(u64::MAX - 1);
    node.lie = Some(lie);
    let result = DataSlots::new(Arc::new(node), None, Duration::from_secs(60)).await;
    let error = result.unwrap_err();
    assert!(error.to_string().contains("names data segment"), "{error}");
}

#[tokio::test]
async fn lying_node_list_is_rejected() {
    let mut node = MockNode::new(live_list());
    let mut lie = live_list();
    lie[0] = DataSegmentIndex(399);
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

pub(crate) fn list_v2() -> Vec<DataSegmentIndex> {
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
    data_slots.add_farm_directory(farm.path()).await.unwrap();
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
    data_slots.add_farm_directory(farm.path()).await.unwrap();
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

/// Kept files that do not decode, record another root or length than the chain's, or whose list
/// does not match the chain's root are rejected (and removed); a kept file of another version is
/// rejected too. A kept file of a version the node does not know is left on disk, unused.
#[tokio::test]
async fn tampered_kept_live_set_is_rejected() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let list = list_v2();
    let root = live_set_root(&list);
    let node = Arc::new(MockNode::new(live_list()));
    for version in 11..=18 {
        node.add_version(version, list.clone());
    }
    let write = |version: u32, persisted: PersistedLiveSet| {
        fs::write(live_set_path(&dir, version), persisted.encode()).unwrap();
    };
    // Wrong root recorded
    write(
        11,
        PersistedLiveSet {
            version: 11,
            len: list.len() as u64,
            root: Blake3Hash::from([1; 32]),
            segments: list.clone(),
        },
    );
    // Wrong length recorded
    write(
        12,
        PersistedLiveSet {
            version: 12,
            len: list.len() as u64 + 1,
            root,
            segments: list.clone(),
        },
    );
    // A segment changed under the chain's root
    let mut changed = list.clone();
    changed[0] = DataSegmentIndex(399);
    write(
        13,
        PersistedLiveSet {
            version: 13,
            len: list.len() as u64,
            root,
            segments: changed.clone(),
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
    // Self-consistent (records the root of its own list), but not the chain's list: the review's
    // self-certified list
    write(
        18,
        PersistedLiveSet {
            version: 18,
            len: changed.len() as u64,
            root: live_set_root(&changed),
            segments: changed.clone(),
        },
    );
    // Self-consistent, of a version unknown on chain
    write(
        30,
        PersistedLiveSet {
            version: 30,
            len: list.len() as u64,
            root,
            segments: list.clone(),
        },
    );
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
    for version in [11, 12, 13, 14, 16, 18] {
        assert!(
            LiveSet::read(
                &live_set_path(&dir, version),
                &version_info(version, &list),
                SEGMENT_COUNT
            )
            .is_err(),
            "{version}"
        );
    }
    assert_eq!(
        LiveSet::read(
            &live_set_path(&dir, 17),
            &version_info(17, &list),
            SEGMENT_COUNT
        )
        .unwrap()
        .root(),
        &root
    );

    let data_slots = DataSlots::new(node, None, Duration::from_secs(60))
        .await
        .unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    let state = data_slots.state.read();
    for version in [11, 12, 13, 14, 16, 18, 30] {
        assert!(!state.live_sets.contains_key(&version), "{version}");
    }
    for version in [11, 12, 13, 14, 16, 18] {
        assert!(!live_set_path(&dir, version).exists(), "{version}");
    }
    // The node may be behind: not a wrong file
    assert!(live_set_path(&dir, 30).exists());
    assert!(state.unchecked_kept.contains(&30));
    assert!(state.live_sets.contains_key(&17));
    assert!(state.live_sets.contains_key(&VERSION));
}

/// Two farms keep different lists for a version: the one matching the chain is used, whichever
/// farm is loaded first, and the other farm's list is removed
#[tokio::test]
async fn conflicting_kept_lists_resolve_to_the_chain() {
    let wrong_farm = tempfile::tempdir().unwrap();
    let right_farm = tempfile::tempdir().unwrap();
    let node = Arc::new(MockNode::new(live_list()));
    for version in 2..=4 {
        node.add_version(version, list_v2());
    }
    // Version 2 is no longer served by the node
    node.activate(4);
    // Version 2's list was kept by both farms, the first one wrongly (but self-consistently)
    let mut wrong = list_v2();
    wrong.pop();
    for (farm, list) in [(&wrong_farm, &wrong), (&right_farm, &list_v2())] {
        let dir = farm.path().join(LIVE_SETS_DIR);
        fs::create_dir_all(&dir).unwrap();
        LiveSet::new(2, list, SEGMENT_COUNT)
            .unwrap()
            .write(&live_set_path(&dir, 2))
            .unwrap();
    }

    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots
        .add_farm_directory(wrong_farm.path())
        .await
        .unwrap();
    data_slots
        .add_farm_directory(right_farm.path())
        .await
        .unwrap();
    assert_eq!(
        data_slots.state.read().live_sets[&2].root(),
        &live_set_root(&list_v2())
    );
    assert!(tree_witness_verifies(
        &data_slots,
        &list_v2(),
        2,
        PieceOffset::from(H)
    ));
    assert!(!live_set_path(&wrong_farm.path().join(LIVE_SETS_DIR), 2).exists());
}

/// A kept list that cannot be checked against the chain on start (node unreachable) is left on
/// disk, not used, and checked when its version is first wanted
#[tokio::test]
async fn kept_list_is_checked_before_first_use() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let node = Arc::new(MockNode::new(live_list()));
    node.add_version(2, list_v2());
    node.add_version(3, list_v2());
    node.add_version(4, list_v2());
    node.activate(4);
    LiveSet::new(2, &list_v2(), SEGMENT_COUNT)
        .unwrap()
        .write(&live_set_path(&dir, 2))
        .unwrap();

    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    node.fail_version_info
        .store(true, std::sync::atomic::Ordering::Relaxed);
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    assert!(!data_slots.state.read().live_sets.contains_key(&2));
    assert!(live_set_path(&dir, 2).exists());

    // Wanted by a witness: loaded on the next refresh once the chain can be asked
    let offset = PieceOffset::from(H);
    assert!(!tree_witness_verifies(&data_slots, &list_v2(), 2, offset));
    data_slots.refresh().await.unwrap();
    assert!(!data_slots.state.read().live_sets.contains_key(&2));
    node.fail_version_info
        .store(false, std::sync::atomic::Ordering::Relaxed);
    data_slots.refresh().await.unwrap();
    assert!(tree_witness_verifies(&data_slots, &list_v2(), 2, offset));
}

/// Writes: stray temporary files are removed when a farm is added, concurrent writers of one
/// version do not clobber each other, and a failed write is retried on the next refresh
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kept_list_writes_are_safe_and_retried() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let stray = dir.join("1.bin.tmp-1-2");
    fs::write(&stray, [0u8; 3]).unwrap();

    // Concurrent writers of one file
    let live_set = Arc::new(LiveSet::new(2, &list_v2(), SEGMENT_COUNT).unwrap());
    let other = tempfile::tempdir().unwrap();
    let path = live_set_path(other.path(), 2);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| live_set.write(&path).unwrap());
        }
    });
    assert_eq!(
        LiveSet::read(&path, &version_info(2, &list_v2()), SEGMENT_COUNT)
            .unwrap()
            .root(),
        &live_set_root(&list_v2())
    );
    assert_eq!(
        fs::read_dir(other.path()).unwrap().count(),
        1,
        "no temporary file left"
    );

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    assert!(!stray.exists());
    assert!(live_set_path(&dir, VERSION).exists());

    // The directory is gone (e.g. a disk error): the write of version 2 fails and is retried
    fs::remove_dir_all(&dir).unwrap();
    fs::write(&dir, [0u8]).unwrap();
    node.add_version(2, list_v2());
    node.activate(2);
    data_slots.refresh().await.unwrap();
    assert!(
        data_slots
            .state
            .read()
            .pending_writes
            .contains(&(dir.clone(), 2))
    );
    fs::remove_file(&dir).unwrap();
    fs::create_dir_all(&dir).unwrap();
    data_slots.refresh().await.unwrap();
    assert!(data_slots.state.read().pending_writes.is_empty());
    assert!(live_set_path(&dir, 2).exists());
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
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    for version in 2..=5 {
        node.add_version(version, list_v2());
        node.activate(version);
        data_slots.refresh().await.unwrap();
    }
    for version in 1..=5 {
        assert!(live_set_path(&dir, version).exists(), "{version}");
    }

    // Slots use versions 2 and 5; 4 is the one before the active version 5
    let keep_from = data_slots.keep_from().unwrap();
    data_slots.prune_live_sets(farm.path(), keep_from, &HashSet::from([2, 5]));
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
    data_slots.prune_live_sets(farm.path(), keep_from, &HashSet::new());
    let kept = (1..=5)
        .filter(|&version| live_set_path(&dir, version).exists())
        .collect::<Vec<_>>();
    assert_eq!(kept, vec![4, 5]);
}

/// A kept list that is self-consistent but not what the chain committed to (e.g. a farm reused
/// on a new chain) is removed on load, and written from the node when its version becomes active
#[tokio::test]
async fn kept_live_set_of_another_chain_is_replaced_when_active() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let stale = vec![DataSegmentIndex(40), DataSegmentIndex(41)];
    LiveSet::new(2, &stale, SEGMENT_COUNT)
        .unwrap()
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
    data_slots.add_farm_directory(farm.path()).await.unwrap();

    node.add_version(2, list_v2());
    node.activate(2);
    data_slots.refresh().await.unwrap();
    assert_eq!(data_slots.active_live_set().unwrap().segments(), list_v2());
    assert_eq!(
        LiveSet::read(
            &live_set_path(&dir, 2),
            &version_info(2, &list_v2()),
            SEGMENT_COUNT
        )
        .unwrap()
        .root(),
        &live_set_root(&list_v2())
    );
    assert!(tree_witness_verifies(
        &data_slots,
        &list_v2(),
        2,
        PieceOffset::from(H)
    ));
}

/// Re-review item 2: a kept list of a version the node does not know yet (roots are never pruned
/// on chain, so the node is behind) is left on disk and loaded once the node catches up; a kept
/// list the chain's known root then disagrees with is removed
#[tokio::test]
async fn kept_list_of_a_version_the_node_does_not_know_waits_for_the_node() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let mut wrong = list_v2();
    wrong.pop();
    LiveSet::new(5, &list_v2(), SEGMENT_COUNT)
        .unwrap()
        .write(&live_set_path(&dir, 5))
        .unwrap();
    LiveSet::new(6, &wrong, SEGMENT_COUNT)
        .unwrap()
        .write(&live_set_path(&dir, 6))
        .unwrap();

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    for version in [5, 6] {
        assert!(live_set_path(&dir, version).exists(), "{version}");
        assert!(!data_slots.state.read().live_sets.contains_key(&version));
        assert!(data_slots.state.read().unchecked_kept.contains(&version));
    }
    // Still behind on the next refresh: still kept, still unused
    data_slots.refresh().await.unwrap();
    assert!(live_set_path(&dir, 5).exists());
    assert!(live_set_path(&dir, 6).exists());
    assert!(!data_slots.state.read().live_sets.contains_key(&5));

    // The node catches up (and no longer serves the lists): version 5 is loaded from the farm,
    // version 6's file does not match the chain's root and is removed
    node.add_version(5, list_v2());
    node.add_version(6, list_v2());
    node.kept.lock().retain(|&version| version < 5);
    data_slots.refresh().await.unwrap();
    assert_eq!(
        data_slots.state.read().live_sets[&5].root(),
        &live_set_root(&list_v2())
    );
    assert!(live_set_path(&dir, 5).exists());
    assert!(!live_set_path(&dir, 6).exists());
    assert!(!data_slots.state.read().live_sets.contains_key(&6));
    assert!(data_slots.state.read().unchecked_kept.is_empty());
}

/// Re-review item 2: a kept list that cannot be read now (here: no permission) is left on disk and
/// loaded once it can be read
#[cfg(unix)]
#[tokio::test]
async fn kept_list_with_a_read_error_is_kept() {
    use std::os::unix::fs::PermissionsExt;

    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let path = live_set_path(&dir, 2);
    LiveSet::new(2, &list_v2(), SEGMENT_COUNT)
        .unwrap()
        .write(&path)
        .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&path).is_ok() {
        // Running with privileges that ignore permissions: no read error to test
        return;
    }
    let error = LiveSet::read(&path, &version_info(2, &list_v2()), SEGMENT_COUNT).unwrap_err();
    assert!(matches!(error, KeptListError::Io(_)), "{error}");

    let node = Arc::new(MockNode::new(live_list()));
    node.add_version(2, list_v2());
    node.add_version(3, list_v2());
    node.add_version(4, list_v2());
    // Version 2 is no longer served
    node.activate(4);
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    assert!(path.exists());
    assert!(!data_slots.state.read().live_sets.contains_key(&2));
    data_slots.refresh().await.unwrap();
    assert!(path.exists());
    assert!(!data_slots.state.read().live_sets.contains_key(&2));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    data_slots.refresh().await.unwrap();
    assert!(tree_witness_verifies(
        &data_slots,
        &list_v2(),
        2,
        PieceOffset::from(H)
    ));
}

/// Re-review item 2: a kept list that does not fit a stale, smaller count of data segments is left
/// on disk and loaded once the count is current
#[tokio::test]
async fn kept_list_beyond_a_stale_count_is_kept() {
    let farm = tempfile::tempdir().unwrap();
    let dir = farm.path().join(LIVE_SETS_DIR);
    fs::create_dir_all(&dir).unwrap();
    let path = live_set_path(&dir, 2);
    LiveSet::new(2, &list_v2(), SEGMENT_COUNT)
        .unwrap()
        .write(&path)
        .unwrap();
    let error = LiveSet::read(&path, &version_info(2, &list_v2()), 100).unwrap_err();
    assert!(matches!(error, KeptListError::OutOfBounds(_)), "{error}");

    let node = Arc::new(MockNode::new(live_list()));
    node.add_version(2, list_v2());
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    // A stale reply: list_v2 names segments up to 321
    node.segment_count.store(100, Ordering::Relaxed);
    data_slots.refresh().await.unwrap();
    data_slots.add_farm_directory(farm.path()).await.unwrap();
    assert!(path.exists());
    assert!(!data_slots.state.read().live_sets.contains_key(&2));
    assert!(data_slots.state.read().unchecked_kept.contains(&2));

    // Version 2 is no longer served, so it can only come from the farm
    node.kept.lock().remove(&2);
    node.segment_count.store(SEGMENT_COUNT, Ordering::Relaxed);
    data_slots.refresh().await.unwrap();
    assert!(data_slots.state.read().live_sets.contains_key(&2));
    assert!(path.exists());
}

/// Re-review item 3: a reply with a huge number of data segments is rejected and does not lift
/// the bound for later lists; an accepted large count is not latched either
#[tokio::test]
async fn huge_data_segment_count_does_not_disable_bounds() {
    assert!(checked_data_segment_count(u64::MAX).is_err());
    assert!(checked_data_segment_count(MAX_DATA_SEGMENT_COUNT + 1).is_err());
    assert_eq!(
        checked_data_segment_count(MAX_DATA_SEGMENT_COUNT).unwrap(),
        MAX_DATA_SEGMENT_COUNT
    );

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();

    node.segment_count.store(u64::MAX, Ordering::Relaxed);
    assert!(data_slots.refresh().await.is_err());
    assert!(data_slots.context().await.is_err());
    assert_eq!(data_slots.data_segment_count(), SEGMENT_COUNT);

    // Accepted (at the ceiling), then back to the real count
    node.segment_count
        .store(MAX_DATA_SEGMENT_COUNT, Ordering::Relaxed);
    data_slots.refresh().await.unwrap();
    node.segment_count.store(SEGMENT_COUNT, Ordering::Relaxed);
    data_slots.refresh().await.unwrap();
    assert_eq!(data_slots.data_segment_count(), SEGMENT_COUNT);

    // A list naming a segment beyond the current count is still rejected, even though the chain
    // committed to it (with a latched bound it would be accepted)
    let mut beyond = list_v2();
    beyond.push(DataSegmentIndex(SEGMENT_COUNT + 600));
    node.add_version(2, beyond);
    node.activate(2);
    let error = data_slots.refresh().await.unwrap_err();
    assert!(error.to_string().contains("names data segment"), "{error}");
}

/// PoC-2 storage tickets: `r_t` comes from `subspace_dataSlotsInfo`, and only segments known to
/// take tickets (`Live` or `Plotted`) get ticket witnesses; `Recoverable` still counts for
/// solutions but takes no tickets
#[tokio::test]
async fn ticket_witnesses_only_for_segments_that_take_tickets() {
    use crate::tickets::TicketWitnesses;

    let node = Arc::new(MockNode::new(live_list()));
    let data_slots = DataSlots::new(
        Arc::clone(&node) as Arc<dyn NodeClient>,
        None,
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert_eq!(data_slots.ticket_range(), Some(TICKET_RANGE));
    assert_eq!(
        data_slots.max_tickets_per_slot(),
        DEFAULT_MAX_TICKETS_PER_SLOT
    );
    data_slots.set_max_tickets_per_slot(0);
    assert_eq!(data_slots.max_tickets_per_slot(), 0);

    let sector_id = sector_id();
    let offset = PieceOffset::from(H);
    let tickets = TicketWitnesses {
        witnesses: &*data_slots,
        takes_tickets: |segment| data_slots.segment_takes_tickets(segment),
    };
    let segment = data_slots
        .data_slot_witness(&sector_id, offset, VERSION)
        .unwrap()
        .data_segment;

    // Status not known yet: a solution witness (the segment is in the active list), no ticket
    assert!(
        tickets
            .data_slot_witness(&sector_id, offset, VERSION)
            .is_none()
    );
    data_slots.refresh().await.unwrap();
    // `Live`: takes tickets
    assert_eq!(
        tickets.data_slot_witness(&sector_id, offset, VERSION),
        data_slots.data_slot_witness(&sector_id, offset, VERSION)
    );
    assert!(
        tickets
            .data_slot_witness(&sector_id, offset, VERSION)
            .is_some()
    );

    for (status, takes_tickets) in [
        (DataSegmentStatus::Plotted, true),
        (DataSegmentStatus::Recoverable, false),
        (DataSegmentStatus::SoftExpired, false),
        (DataSegmentStatus::HardExpired, false),
        (DataSegmentStatus::Live, true),
    ] {
        node.statuses.lock().insert(segment, status);
        data_slots.refresh().await.unwrap();
        assert_eq!(
            data_slots.segment_takes_tickets(segment),
            takes_tickets,
            "{status:?}"
        );
        assert_eq!(
            tickets
                .data_slot_witness(&sector_id, offset, VERSION)
                .is_some(),
            takes_tickets,
            "{status:?}"
        );
        // Solutions are unaffected by tickets
        assert_eq!(
            data_slots
                .data_slot_witness(&sector_id, offset, VERSION)
                .is_some(),
            status.counts_for_solutions(),
            "{status:?}"
        );
    }

    // A segment not on chain takes no tickets
    node.statuses.lock().remove(&segment);
    data_slots.refresh().await.unwrap();
    assert!(!data_slots.segment_takes_tickets(segment));
}
