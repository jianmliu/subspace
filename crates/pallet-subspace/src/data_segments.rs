//! PoC-2: data segments, live-set versions and the `φ` split in the runtime (AIP-3 Sections 4, 5
//! and 7; AIP-6 Section 5.1).
//!
//! State kept here:
//! - the number of history slots `H`, set once (default `H = M`, no data slots);
//! - a registry of data segments: commitment and status;
//! - live-set versions: every version's root, length and creation block, and its list (the PoC
//!   keeps every list; AIP-3 lets old lists be pruned once only Merkle proofs need them).
//!
//! Verification (`check_vote` here, block import and the slot worker through the runtime API)
//! resolves the chain state a data-slot witness names with
//! [`Pallet::data_slot_piece_check_params`], so every verifier uses one source.

use crate::pallet::{
    BlobHits, Blobs, Config, CountingDataSegments, CurrentLiveSetVersion, DataSegments,
    DataSlotSolutionsPerVersion, Error, Event, HardExpiryQueue, HistorySlots, LiveSetChanges, LiveSetVersions, LiveTreeKeptFrom, LiveWorkingTree, NextDataSegmentIndex, Pallet, SegmentHits,
    SoftExpiryAt,
};
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};
use frame_support::dispatch::DispatchResult;
use frame_support::ensure;
use frame_support::traits::Get;
use frame_support::BoundedVec;
use frame_support::weights::Weight;
use frame_system::pallet_prelude::BlockNumberFor;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sp_runtime::{SaturatedConversion, Saturating};
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, LIVE_SET_LEAF_BITS, live_set_commitment,
};
use crate::live_sum_tree::{
    LIVE_SET_CHANGES_PER_BLOCK, LIVE_SET_LEAF_UPDATES_PER_SEAL, LiveTreeRoot,
    MAX_QUEUED_LIVE_SET_CHANGES, UpdateStats,
};
use subspace_core_primitives::solutions::LiveSetProof;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::{
    DataSegmentIndex, RecordedHistorySegment, SegmentCommitment,
};
use subspace_core_primitives::solutions::DataSlotWitness;
use subspace_verification::DataSlotPieceCheckParams;

/// What the chain keeps about a data segment.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct DataSegmentInfo<BlockNumber> {
    /// Commitment to its 256 record commitments
    pub commitment: SegmentCommitment,
    /// Status (AIP-3 Section 4, AIP-6 Section 5.1)
    pub status: DataSegmentStatus,
    /// Block of the last status change
    pub status_changed_at: BlockNumber,
    /// First live-set version that lists it (`v_b` of AIP-6 Section 5.4), once it is listed
    pub first_live_version: Option<u32>,
    /// Blob it belongs to; `None` for segments registered by root
    pub blob: Option<BlobId>,
}

/// A live-set version (AIP-3 Section 4). Every version's root is kept; the items of its tree only
/// while it is at or after `LiveTreeKeptFrom`.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct LiveSetVersionInfo<BlockNumber> {
    /// Commitment to the live set: the root of its sum tree (AIP-3 Section 4a)
    pub root: Blake3Hash,
    /// Number of live segments
    pub len: u64,
    /// The version's tree, from which its items are read while the version is kept
    pub tree: LiveTreeRoot,
    /// Block at which the version was created; it applies to verification `D_v` blocks later
    pub created_at: BlockNumber,
}

/// Status changes allowed (AIP-3 Section 4, AIP-6 Section 5.1); statuses only move forward.
pub fn is_valid_status_transition(from: DataSegmentStatus, to: DataSegmentStatus) -> bool {
    use DataSegmentStatus::*;
    matches!(
        (from, to),
        (Pending, Live)
            | (Pending, Dropped)
            | (Live, Plotted)
            | (Live, SoftExpired)
            | (Live, Demoted)
            | (Plotted, SoftExpired)
            | (SoftExpired, HardExpired)
    )
}

impl<T: Config> Pallet<T> {
    /// Number of history slots `H = ⌊φ · M⌋` (AIP-3 Section 5). `M` until set: no data slots.
    pub fn history_slots() -> u16 {
        HistorySlots::<T>::get().unwrap_or_else(T::MaxPiecesInSector::get)
    }

    /// Latest live-set version active for verification at `block_number`: created at least
    /// `D_v` blocks before it (AIP-3 Section 4).
    pub fn active_live_set_version_at(block_number: BlockNumberFor<T>) -> Option<u32> {
        let mut version = CurrentLiveSetVersion::<T>::get()?;
        loop {
            let info = LiveSetVersions::<T>::get(version)?;
            if info
                .created_at
                .saturating_add(T::LiveSetActivationDelay::get())
                <= block_number
            {
                return Some(version);
            }
            version = version.checked_sub(1)?;
        }
    }

    /// Latest live-set version active for verification at the current block.
    pub fn active_live_set_version() -> Option<u32> {
        Self::active_live_set_version_at(frame_system::Pallet::<T>::block_number())
    }

    /// Chain state a data-slot witness names, for a solution in block `block_number`, for
    /// `verify_solution`. Statuses and roots are those of the current state.
    pub fn data_slot_piece_check_params_at(
        witness: &DataSlotWitness,
        block_number: BlockNumberFor<T>,
    ) -> DataSlotPieceCheckParams {
        DataSlotPieceCheckParams {
            version: witness.version,
            active_version: Self::active_live_set_version_at(block_number),
            live_set_root: LiveSetVersions::<T>::get(witness.version).map(|info| info.root),
            data_segment: witness.data_segment,
            data_segment_state: Self::data_segment(witness.data_segment),
        }
    }

    /// [`Self::data_slot_piece_check_params_at`] the current block (votes).
    pub fn data_slot_piece_check_params(witness: &DataSlotWitness) -> DataSlotPieceCheckParams {
        Self::data_slot_piece_check_params_at(witness, frame_system::Pallet::<T>::block_number())
    }

    /// [`Self::data_slot_piece_check_params_at`] the next block. Runtime API calls run on the
    /// state of the parent of the block being imported or built, whose number is the current one.
    pub fn data_slot_piece_check_params_for_next_block(
        witness: &DataSlotWitness,
    ) -> DataSlotPieceCheckParams {
        Self::data_slot_piece_check_params_at(
            witness,
            frame_system::Pallet::<T>::block_number().saturating_add(1u32.into()),
        )
    }

    /// [`Self::active_live_set_version_at`] the next block, see
    /// [`Self::data_slot_piece_check_params_for_next_block`].
    pub fn active_live_set_version_for_next_block() -> Option<u32> {
        Self::active_live_set_version_at(
            frame_system::Pallet::<T>::block_number().saturating_add(1u32.into()),
        )
    }

    /// Commitment and status of a data segment.
    pub fn data_segment(index: DataSegmentIndex) -> Option<(SegmentCommitment, DataSegmentStatus)> {
        DataSegments::<T>::get(index).map(|info| (info.commitment, info.status))
    }

    /// The tree of a version, if the version is known and its items are kept.
    fn kept_live_tree(version: u32) -> Option<LiveTreeRoot> {
        if version < LiveTreeKeptFrom::<T>::get() {
            return None;
        }
        LiveSetVersions::<T>::get(version).map(|info| info.tree)
    }

    /// Live segments of a version in increasing order, read from its tree: `live_v[i]` is the
    /// `i`-th. For farmers and tests; it reads the whole tree, so prefer
    /// [`Self::live_set_membership`]. `None` if the version is unknown or no longer kept.
    pub fn live_set(version: u32) -> Option<Vec<DataSegmentIndex>> {
        Some(crate::live_sum_tree::members::<T>(&Self::kept_live_tree(version)?))
    }

    /// The `index`-th live segment of a version and its proof, reading one path of its tree.
    pub fn live_set_membership(
        version: u32,
        index: u64,
    ) -> Option<(DataSegmentIndex, LiveSetProof)> {
        crate::live_sum_tree::membership::<T>(&Self::kept_live_tree(version)?, index)
    }

    /// Memberships for many indexes of one version, reading its record once and one path per
    /// index. `None` if the version is unknown or its tree is no longer kept.
    pub fn live_set_memberships(
        version: u32,
        live_indexes: &[u64],
    ) -> Option<Vec<Option<(DataSegmentIndex, LiveSetProof)>>> {
        let tree = Self::kept_live_tree(version)?;
        Some(
            live_indexes
                .iter()
                .map(|index| crate::live_sum_tree::membership::<T>(&tree, *index))
                .collect(),
        )
    }

    /// Oldest version whose tree items are kept: the one before the active version
    /// (`LIVE_SET_TREE_VERSIONS_BEFORE_ACTIVE`), or every version while none is active.
    pub fn live_set_tree_kept_from() -> u32 {
        LiveTreeKeptFrom::<T>::get()
    }

    /// Advance the kept window to the active version and delete retired items of versions before
    /// it, at most `max_deletions` (AIP-3 Section 4a).
    pub(crate) fn prune_live_set_trees(
        max_deletions: u32,
    ) -> crate::live_sum_tree::UpdateStats {
        if let Some(active) = Self::active_live_set_version() {
            let target = active
                .saturating_sub(crate::live_sum_tree::LIVE_SET_TREE_VERSIONS_BEFORE_ACTIVE);
            LiveTreeKeptFrom::<T>::mutate(|kept_from| *kept_from = (*kept_from).max(target));
        }
        crate::live_sum_tree::prune::<T>(LiveTreeKeptFrom::<T>::get(), max_deletions)
    }

    /// [`Self::prune_live_set_trees`] and its weight: the deletions, the versions read to find the
    /// active one, and the window and cursor.
    pub(crate) fn prune_live_set_trees_weighed(max_deletions: u32) -> Weight {
        let current = CurrentLiveSetVersion::<T>::get().unwrap_or(0);
        let active = Self::active_live_set_version().unwrap_or(0);
        let versions_read = u64::from(current.saturating_sub(active)).saturating_add(1);
        let stats = Self::prune_live_set_trees(max_deletions);
        stats.weight::<T>().saturating_add(
            T::DbWeight::get()
                // `CurrentLiveSetVersion`, versions, `LiveTreeKeptFrom`, `LiveTreePruneCursor`
                .reads_writes(versions_read.saturating_add(3), 2),
        )
    }

    /// Apply queued live-set changes in order, up to `max_leaves` distinct leaves and
    /// `max_entries` changes (AIP-3 Section 4a), and return the weight of what was done.
    ///
    /// A segment added to the working tree gets its `first_live_version` now: the working tree is
    /// sealed as the next version, so that is the first version that lists it. A segment whose
    /// last change here clears it, or that no longer counts, gets none. One added and cleared
    /// again in later blocks before the seal keeps the version, though no version lists it; no
    /// valid witness can name it, so no hit is ever counted for it.
    pub(crate) fn process_live_set_changes(max_leaves: u32, max_entries: u32) -> Weight {
        let db = T::DbWeight::get();
        let mut queue = LiveSetChanges::<T>::get().into_inner();
        if queue.is_empty() {
            return db.reads(1);
        }
        let mut leaves = sp_std::collections::btree_set::BTreeSet::new();
        let mut take = 0;
        for (segment, _) in queue.iter().take(max_entries as usize) {
            let leaf = segment.0 / LIVE_SET_LEAF_BITS;
            if !leaves.contains(&leaf) {
                if leaves.len() as u32 >= max_leaves {
                    break;
                }
                leaves.insert(leaf);
            }
            take += 1;
        }
        let rest = queue.split_off(take);
        let stats = crate::live_sum_tree::apply_segment_changes::<T>(&queue);
        // Last change of each segment in this batch
        let mut last = sp_std::collections::btree_map::BTreeMap::new();
        for (segment, live) in &queue {
            last.insert(*segment, *live);
        }
        let version = crate::live_sum_tree::working_generation::<T>();
        let mut added = 0u64;
        for segment in last
            .into_iter()
            .filter_map(|(segment, live)| live.then_some(segment))
        {
            DataSegments::<T>::mutate(segment, |maybe_info| {
                if let Some(info) = maybe_info
                    && info.status.counts_for_solutions()
                {
                    info.first_live_version.get_or_insert(version);
                }
            });
            added += 1;
        }
        LiveSetChanges::<T>::put(BoundedVec::truncate_from(rest));
        stats.weight::<T>().saturating_add(
            // The queue, `CurrentLiveSetVersion` (twice) and the working tree; each added segment
            db.reads_writes(4, 2)
                .saturating_add(db.reads_writes(1, 1).saturating_mul(added)),
        )
    }

    /// Most weight of [`Self::process_live_set_changes`] for these budgets, whatever the tree.
    pub(crate) fn process_live_set_changes_weight_bound(max_leaves: u32, max_entries: u32) -> Weight {
        let db = T::DbWeight::get();
        UpdateStats::apply_bound(max_leaves)
            .weight::<T>()
            .saturating_add(db.reads_writes(4, 2))
            .saturating_add(db.reads_writes(1, 1).saturating_mul(u64::from(max_entries)))
    }

    /// Root and length of a version's live list, without reading the list.
    /// PoC-2 interface for storage tickets (AIP-6 Section 5.4.4): submit a ticket as an unsigned
    /// extrinsic. Stub until the ticket call lands; the ticket is dropped.
    pub fn submit_ticket(
        _signed_ticket: sp_consensus_subspace::SignedTicket<T::AccountId>,
    ) {
        log::debug!("PoC-2: storage tickets are not implemented yet; ticket dropped");
    }

    /// PoC-2 interface: the ticket range `r_t` of the current era (AIP-6 Section 5.4.1). Stub.
    pub fn ticket_range() -> Option<subspace_core_primitives::solutions::SolutionRange> {
        None
    }

    /// PoC-2 interface: the measured plotting rate `R̂` in sectors per day (AIP-6 Section 6). Stub.
    pub fn plotting_rate_estimate() -> Option<u64> {
        None
    }

    /// Number of data segments ever registered: every data segment index is below it, so it
    /// bounds the indices of any live list (review: callers bound lists before building a tree).
    pub fn data_segment_count() -> u64 {
        NextDataSegmentIndex::<T>::get().0
    }

    pub fn live_set_version_info(version: u32) -> Option<(Blake3Hash, u64)> {
        LiveSetVersions::<T>::get(version).map(|info| (info.root, info.len))
    }

    pub(crate) fn do_set_history_slots(history_slots: u16) -> DispatchResult {
        ensure!(
            HistorySlots::<T>::get().is_none(),
            Error::<T>::HistorySlotsAlreadySet
        );
        ensure!(
            history_slots <= T::MaxPiecesInSector::get(),
            Error::<T>::InvalidHistorySlots
        );
        HistorySlots::<T>::put(history_slots);
        Self::deposit_event(Event::HistorySlotsSet { history_slots });
        Ok(())
    }

    /// Register a `Pending` data segment and return its index.
    pub(crate) fn do_register_data_segment(
        commitment: SegmentCommitment,
        blob: Option<BlobId>,
    ) -> DataSegmentIndex {
        let index = NextDataSegmentIndex::<T>::get();
        NextDataSegmentIndex::<T>::put(DataSegmentIndex(index.0 + 1));
        DataSegments::<T>::insert(
            index,
            DataSegmentInfo {
                commitment,
                status: DataSegmentStatus::Pending,
                status_changed_at: frame_system::Pallet::<T>::block_number(),
                first_live_version: None,
                blob,
            },
        );
        Self::deposit_event(Event::DataSegmentRegistered { index, commitment });
        index
    }

    /// Move a data segment to `status`, if that is a forward transition.
    pub(crate) fn do_set_data_segment_status(
        index: DataSegmentIndex,
        status: DataSegmentStatus,
    ) -> DispatchResult {
        DataSegments::<T>::try_mutate(index, |maybe_info| {
            let info = maybe_info.as_mut().ok_or(Error::<T>::UnknownDataSegment)?;
            ensure!(
                is_valid_status_transition(info.status, status),
                Error::<T>::InvalidDataSegmentStatusTransition
            );
            // Number of data segments that count, for the hard-expiry rate limit
            // and the live-set change it causes, queued (AIP-3 Section 4a)
            match (
                info.status.counts_for_solutions(),
                status.counts_for_solutions(),
            ) {
                (false, true) => {
                    LiveSetChanges::<T>::try_append((index, true))
                        .map_err(|()| Error::<T>::LiveSetChangesFull)?;
                    CountingDataSegments::<T>::mutate(|n| *n = n.saturating_add(1));
                }
                (true, false) => {
                    LiveSetChanges::<T>::try_append((index, false))
                        .map_err(|()| Error::<T>::LiveSetChangesFull)?;
                    CountingDataSegments::<T>::mutate(|n| *n = n.saturating_sub(1));
                }
                _ => {}
            }
            info.status = status;
            info.status_changed_at = frame_system::Pallet::<T>::block_number();
            DispatchResult::Ok(())
        })?;
        Self::deposit_event(Event::DataSegmentStatusChanged { index, status });
        Ok(())
    }

    /// Create the next live-set version: seal the working tree (AIP-3 Section 4a). Returns the
    /// version and the weight of the work done.
    ///
    /// PoC-2: this root call stands for the era boundary, and first applies up to
    /// [`LIVE_SET_LEAF_UPDATES_PER_SEAL`] leaves and [`LIVE_SET_CHANGES_PER_BLOCK`] changes still
    /// queued, so that a version made right after a few status changes reflects them. Anything
    /// beyond that waits for `on_initialize` and the next version, as in a production runtime,
    /// which seals only what `on_initialize` applied under `B_live`.
    pub(crate) fn do_advance_live_set_version() -> Result<(u32, Weight), Error<T>> {
        let current = CurrentLiveSetVersion::<T>::get();
        let version = match current {
            // Versions start at 1; `u32::MAX` is the empty-slot sentinel
            None => 1,
            Some(v) => v
                .checked_add(1)
                .filter(|v| *v != subspace_core_primitives::sectors::EMPTY_DATA_SLOT_VERSION)
                .ok_or(Error::<T>::LiveSetVersionOverflow)?,
        };
        let weight = Self::process_live_set_changes(
            LIVE_SET_LEAF_UPDATES_PER_SEAL,
            LIVE_SET_CHANGES_PER_BLOCK,
        )
        .saturating_add(seal_weight::<T>());
        let tree = LiveWorkingTree::<T>::get();
        let root = live_set_commitment(tree.bands, &tree.node);
        let len = tree.node.count;
        LiveSetVersions::<T>::insert(
            version,
            LiveSetVersionInfo {
                root,
                len,
                tree,
                created_at: frame_system::Pallet::<T>::block_number(),
            },
        );
        CurrentLiveSetVersion::<T>::put(version);
        Self::deposit_event(Event::LiveSetVersionCreated { version, root, len });
        Ok((version, weight))
    }
}

/// Weight of sealing itself: `CurrentLiveSetVersion` and the working tree read, the version and
/// `CurrentLiveSetVersion` written.
fn seal_weight<T: Config>() -> Weight {
    T::DbWeight::get().reads_writes(2, 2)
}

/// Declared weight of `advance_live_set_version`: its worst case, the change budget of
/// [`Pallet::do_advance_live_set_version`] on a tree of the most bands, and the seal. With
/// `ParityDbWeight` about 0.5 s; the call refunds down to the work it did.
pub fn advance_live_set_version_weight_bound<T: Config>() -> Weight {
    Pallet::<T>::process_live_set_changes_weight_bound(
        LIVE_SET_LEAF_UPDATES_PER_SEAL,
        LIVE_SET_CHANGES_PER_BLOCK,
    )
    .saturating_add(seal_weight::<T>())
}

/// Most storage reads and writes of one [`Pallet::do_set_data_segment_status`]: the segment,
/// `CountingDataSegments`, and the live-set change queue (its length, then the append).
pub const STATUS_CHANGE_READS_WRITES: (u64, u64) = (3, 3);

/// PoC-2: identifier of a blob, chosen by its writer (AIP-6 Section 2).
pub type BlobId = [u8; 32];

/// Retention predicate fixed at write time (AIP-3 Section 2). Same codec as
/// `subspace_data_segments::header::RetentionPredicate`.
#[derive(
    Debug,
    Copy,
    Clone,
    Eq,
    PartialEq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    TypeInfo,
    MaxEncodedLen,
)]
pub enum RetentionPredicate {
    /// Kept forever
    #[codec(index = 0)]
    Never,
    /// Released by an event from `source` about `object`; source `0` is the blob's owner
    #[codec(index = 1)]
    OnRelease {
        /// Release source
        source: u32,
        /// Object identifier
        object: [u8; 32],
    },
    /// Released at a consensus-chain height
    #[codec(index = 2)]
    AtHeight {
        /// Height
        height: u64,
    },
}

/// Status of a blob's submission (AIP-6 Section 2). After `close_blob` its data segments carry
/// the availability status.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub enum BlobStatus {
    /// Accepting `add_records`
    Open,
    /// Content fixed; its data segments are registered
    Closed,
}

/// A blob (AIP-6 Sections 1 and 2).
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub struct BlobInfo<AccountId, BlockNumber> {
    /// Account that opened the blob
    pub owner: AccountId,
    /// Retention predicate of every segment of the blob
    pub retention: RetentionPredicate,
    /// Object the blob belongs to
    pub object: [u8; 32],
    /// Account refunded on release
    pub owner_refund: AccountId,
    /// Number of data segments
    pub segments: u32,
    /// Length in bytes; the last segment is zero-padded
    pub length: u64,
    /// Availability stage (AIP-6 Section 5); `Live` is set by root in the PoC
    pub availability_stage: u8,
    /// Block at which it was opened
    pub opened_at: BlockNumber,
    /// Submission status
    pub status: BlobStatus,
    /// Commitment of each segment, once its record commitments are added
    pub segment_commitments: Vec<Option<SegmentCommitment>>,
    /// Data segments, once closed, in segment order
    pub data_segments: Vec<DataSegmentIndex>,
    /// Whether its predicate fired (AIP-3 Section 4); monotone
    pub released: bool,
}

/// Source bytes per data segment: 128 records of `RawRecord::SIZE` (AIP-6 Section 1).
pub const DATA_SEGMENT_SOURCE_BYTES: u64 = RecordedHistorySegment::SIZE as u64;

impl<T: Config> Pallet<T> {
    fn ensure_open_blob_of(
        who: &T::AccountId,
        blob_id: &BlobId,
    ) -> Result<BlobInfo<T::AccountId, BlockNumberFor<T>>, Error<T>> {
        let blob = Blobs::<T>::get(blob_id).ok_or(Error::<T>::UnknownBlob)?;
        ensure!(&blob.owner == who, Error::<T>::NotBlobOwner);
        ensure!(blob.status == BlobStatus::Open, Error::<T>::BlobNotOpen);
        ensure!(
            frame_system::Pallet::<T>::block_number()
                <= blob.opened_at.saturating_add(T::BlobOpenTimeout::get()),
            Error::<T>::BlobExpired
        );
        Ok(blob)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn do_open_blob(
        owner: T::AccountId,
        blob_id: BlobId,
        retention: RetentionPredicate,
        object: [u8; 32],
        owner_refund: T::AccountId,
        segments: u32,
        length: u64,
        availability_stage: u8,
    ) -> DispatchResult {
        ensure!(
            !Blobs::<T>::contains_key(blob_id),
            Error::<T>::BlobAlreadyExists
        );
        // A blob holds 1 to `B_max` whole segments, the last one partly filled
        ensure!(
            segments >= 1
                && segments <= T::MaxBlobSegments::get()
                && length > u64::from(segments - 1) * DATA_SEGMENT_SOURCE_BYTES
                && length <= u64::from(segments) * DATA_SEGMENT_SOURCE_BYTES,
            Error::<T>::InvalidBlobSize
        );
        ensure!(
            matches!(availability_stage, 1 | 2),
            Error::<T>::InvalidAvailabilityStage
        );
        Blobs::<T>::insert(
            blob_id,
            BlobInfo {
                owner: owner.clone(),
                retention,
                object,
                owner_refund,
                segments,
                length,
                availability_stage,
                opened_at: frame_system::Pallet::<T>::block_number(),
                status: BlobStatus::Open,
                segment_commitments: vec![None; segments as usize],
                data_segments: Vec::new(),
                released: false,
            },
        );
        Self::deposit_event(Event::BlobOpened {
            blob_id,
            owner,
            segments,
        });
        Ok(())
    }

    pub(crate) fn do_add_records(
        who: T::AccountId,
        blob_id: BlobId,
        segment: u32,
        record_commitments: Vec<RecordCommitment>,
    ) -> DispatchResult {
        let mut blob = Self::ensure_open_blob_of(&who, &blob_id)?;
        let slot = blob
            .segment_commitments
            .get_mut(segment as usize)
            .ok_or(Error::<T>::InvalidBlobSegment)?;
        ensure!(slot.is_none(), Error::<T>::SegmentRecordsAlreadyAdded);
        ensure!(
            record_commitments.len() == RecordedHistorySegment::NUM_RAW_RECORDS,
            Error::<T>::InvalidRecordCommitments
        );
        // Extend to 256 and commit, as the archiver does for history segments (AIP-6 Section 3)
        let commitment =
            sp_consensus_subspace::consensus::data_segment_commitment(record_commitments)
                .ok_or(Error::<T>::InvalidRecordCommitments)?;
        *slot = Some(commitment);
        Blobs::<T>::insert(blob_id, blob);
        Self::deposit_event(Event::BlobRecordsAdded {
            blob_id,
            segment,
            commitment,
        });
        Ok(())
    }

    pub(crate) fn do_close_blob(who: T::AccountId, blob_id: BlobId) -> DispatchResult {
        let mut blob = Self::ensure_open_blob_of(&who, &blob_id)?;
        let commitments = blob
            .segment_commitments
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
            .ok_or(Error::<T>::BlobIncomplete)?;
        // One `Pending` data segment per segment, at contiguous indices
        let data_segments = commitments
            .into_iter()
            .map(|commitment| Self::do_register_data_segment(commitment, Some(blob_id)))
            .collect::<Vec<_>>();
        blob.status = BlobStatus::Closed;
        blob.data_segments = data_segments.clone();
        let retention = blob.retention;
        Blobs::<T>::insert(blob_id, blob);
        Self::deposit_event(Event::BlobClosed {
            blob_id,
            data_segments,
        });
        // Predicates fire on events, never by polling (AIP-3 Section 2)
        if let RetentionPredicate::AtHeight { height } = retention {
            let now: u64 = frame_system::Pallet::<T>::block_number().saturated_into();
            if height <= now {
                Self::soft_release_blob(blob_id);
            } else {
                SoftExpiryAt::<T>::append(height, blob_id);
            }
        }
        Ok(())
    }

    /// Every segment of a blob shares its status (AIP-6 Section 5.1)
    pub(crate) fn do_set_blob_live(blob_id: BlobId) -> DispatchResult {
        let blob = Blobs::<T>::get(blob_id).ok_or(Error::<T>::UnknownBlob)?;
        ensure!(blob.status == BlobStatus::Closed, Error::<T>::BlobNotClosed);
        for index in &blob.data_segments {
            Self::do_set_data_segment_status(*index, DataSegmentStatus::Live)?;
            // A blob released while `Pending` soft-expires once `Live` (AIP-3 Section 4)
            if blob.released {
                Self::soft_expire_data_segment(*index);
            }
        }
        Ok(())
    }

    /// A blob not closed within `T_open` is dropped (AIP-6 Section 2); anyone may remove it.
    pub(crate) fn do_drop_expired_blob(blob_id: BlobId) -> DispatchResult {
        let blob = Blobs::<T>::get(blob_id).ok_or(Error::<T>::UnknownBlob)?;
        ensure!(blob.status == BlobStatus::Open, Error::<T>::BlobNotOpen);
        ensure!(
            frame_system::Pallet::<T>::block_number()
                > blob.opened_at.saturating_add(T::BlobOpenTimeout::get()),
            Error::<T>::BlobNotExpired
        );
        Blobs::<T>::remove(blob_id);
        Self::deposit_event(Event::BlobDropped { blob_id });
        Ok(())
    }
}

/// PoC-2: `ρ_P`, relative replication for `Plotted`, as a fraction (AIP-6 Section 8)
pub const PLOTTED_RELATIVE_REPLICATION: (u64, u64) = (1, 2);
/// PoC-2: `ln(1 / ε_P)` with `ε_P = 10^-3` (AIP-6 Section 8), in Q64.64
pub const PLOTTED_LN_INV_EPSILON: i128 = 127_427_404_401_418_765_786; // 6.907755278982137 * 2^64
/// PoC-2: `h_seg`, hits every segment of a blob needs for `Plotted` (AIP-6 Section 8)
pub const PLOTTED_MIN_SEGMENT_HITS: u32 = 1;

const Q64: i128 = 1 << 64;
/// `ln 2` in Q64.64
const LN_2: i128 = 12_786_308_645_202_655_660;

/// `log2(x / 2^64)` in Q64.64 for `x > 0`, by the binary digit-by-digit method (integers only).
fn log2_q64(x: u128) -> i128 {
    debug_assert!(x > 0);
    let msb = 127 - i128::from(x.leading_zeros());
    let integer = msb - 64;
    // Normalize to y in [1, 2), scaled by 2^62 so that y^2 fits in u128
    let mut y = if msb >= 62 {
        x >> (msb - 62)
    } else {
        x << (62 - msb)
    };
    let mut result = integer * Q64;
    let mut bit = Q64 >> 1;
    for _ in 0..62 {
        y = (y * y) >> 62;
        if y >= 2 << 62 {
            y >>= 1;
            result += bit;
        }
        bit >>= 1;
    }
    result
}

/// `ln(x / 2^64)` in Q64.64 for `x > 0`.
fn ln_q64(x: u128) -> i128 {
    // log2 is below 2^71 in magnitude; split ln 2 to keep the product within i128
    (log2_q64(x) * (LN_2 >> 32)) >> 32
}

/// The `Plotted` test of AIP-6 Section 5.4 for a blob with `hits` observed hits against `mu`
/// expected hits (Q64.64): the lower `1 − ε_P` confidence bound of `ρ = hits / mu` is at least
/// `ρ_P`, i.e. `P(Poisson(ρ_P · mu) ≥ hits) ≤ ε_P`.
///
/// PoC: the tail is bounded with the Chernoff bound `P(X ≥ k) ≤ e^{−λ} (e λ / k)^k` for `k > λ`,
/// which is conservative (it never declares `Plotted` where the exact bound would not), in
/// integer fixed-point arithmetic, instead of the exact Poisson-binomial bound the AIP specifies.
pub fn is_plotted(hits: u32, mu: u128) -> bool {
    let lambda = mu * u128::from(PLOTTED_RELATIVE_REPLICATION.0)
        / u128::from(PLOTTED_RELATIVE_REPLICATION.1);
    let k = u128::from(hits) << 64;
    if lambda == 0 || k <= lambda {
        return false;
    }
    // k ln(k / λ) − k + λ ≥ ln(1 / ε_P)
    let k_ln_ratio = i128::from(hits) * (ln_q64(k) - ln_q64(lambda));
    k_ln_ratio - k as i128 + lambda as i128 >= PLOTTED_LN_INV_EPSILON
}

impl<T: Config> Pallet<T> {
    /// Expected hits `μ(b) = n_b · Σ_{v ≥ v_b} count_v / |live_v|` (AIP-6 Section 5.4), Q64.64.
    pub fn expected_blob_hits(segments: u32, live_version: u32) -> u128 {
        let Some(current) = CurrentLiveSetVersion::<T>::get() else {
            return 0;
        };
        (live_version..=current)
            .filter_map(|version| {
                let len = LiveSetVersions::<T>::get(version)?.len;
                let count = DataSlotSolutionsPerVersion::<T>::get(version);
                (len > 0).then(|| (u128::from(count) << 64) / u128::from(len))
            })
            .fold(0u128, u128::saturating_add)
            .saturating_mul(u128::from(segments))
    }

    /// Count a verified data-slot solution, from a block or a vote (AIP-6 Section 5.4): every
    /// such solution adds to the expected hits of blobs listed at or before its version; it is a
    /// hit for its segment's blob if its version is at or after the version that first listed
    /// the blob. A blob whose segments are all `Live` becomes `Plotted` once the test passes.
    pub(crate) fn note_data_slot_solution(witness: &DataSlotWitness) {
        DataSlotSolutionsPerVersion::<T>::mutate(witness.version, |count| {
            *count = count.saturating_add(1)
        });
        let Some(info) = DataSegments::<T>::get(witness.data_segment) else {
            return;
        };
        let (Some(blob_id), Some(live_version)) = (info.blob, info.first_live_version) else {
            return;
        };
        if witness.version < live_version {
            return;
        }
        SegmentHits::<T>::mutate(witness.data_segment, |hits| *hits = hits.saturating_add(1));
        let hits = BlobHits::<T>::mutate(blob_id, |hits| {
            *hits = hits.saturating_add(1);
            *hits
        });
        let Some(blob) = Blobs::<T>::get(blob_id) else {
            return;
        };
        // Cheapest first: once `Plotted`, the first segment ends the check
        let all_live = || {
            blob.data_segments.iter().all(|index| {
                DataSegments::<T>::get(index)
                    .is_some_and(|info| info.status == DataSegmentStatus::Live)
            })
        };
        let every_segment_seen = || {
            blob.data_segments
                .iter()
                .all(|index| SegmentHits::<T>::get(index) >= PLOTTED_MIN_SEGMENT_HITS)
        };
        if all_live()
            && every_segment_seen()
            && is_plotted(hits, Self::expected_blob_hits(blob.segments, live_version))
        {
            for index in &blob.data_segments {
                // Cannot fail: all are `Live`
                let _ = Self::do_set_data_segment_status(*index, DataSegmentStatus::Plotted);
            }
            Self::deposit_event(Event::BlobPlotted { blob_id, hits });
        }
    }

    /// Upper bound on the weight of [`Self::note_data_slot_solution`] for `witness` in the current
    /// state, plus the reads made here to find it. Charged when the hit is queued: in
    /// `on_initialize` for the block's own solution, at dispatch for a vote's.
    ///
    /// While every segment of the blob is `Live` a hit reads each segment's status and hits, the
    /// counts of every version since the blob was listed, and may move every segment to
    /// `Plotted`. Otherwise the first segment's status ends the check.
    pub(crate) fn data_slot_hit_weight(witness: &DataSlotWitness) -> Weight {
        let db = T::DbWeight::get();
        // `DataSlotSolutionsPerVersion` read and written, the segment read here and there
        let (mut reads, mut writes) = (3u64, 1u64);
        let listed = DataSegments::<T>::get(witness.data_segment)
            .and_then(|info| Some((info.blob?, info.first_live_version?)))
            .filter(|(_, live_version)| witness.version >= *live_version);
        let Some((blob_id, live_version)) = listed else {
            return db.reads_writes(reads, writes);
        };
        // `SegmentHits` and `BlobHits` read and written, the blob read here and there, and its
        // first segment's status read here and there
        reads += 6;
        writes += 2;
        let Some(blob) = Blobs::<T>::get(blob_id) else {
            return db.reads_writes(reads, writes);
        };
        let first_live = blob.data_segments.first().is_some_and(|index| {
            DataSegments::<T>::get(index).is_some_and(|info| info.status == DataSegmentStatus::Live)
        });
        if first_live {
            let segments = blob.data_segments.len() as u64;
            let versions = CurrentLiveSetVersion::<T>::get().map_or(0, |current| {
                u64::from(current.saturating_sub(live_version)).saturating_add(1)
            });
            // Status and hits of each segment, `CurrentLiveSetVersion` and two per version, and
            // the move to `Plotted` (read and write) of each segment
            reads = reads
                .saturating_add(segments.saturating_mul(3))
                .saturating_add(versions.saturating_mul(2))
                .saturating_add(1);
            writes = writes.saturating_add(segments);
        }
        db.reads_writes(reads, writes)
    }

    /// Soft expiry of a blob whose predicate fired (AIP-3 Section 4): its counting segments
    /// become `SoftExpired` and queue for hard expiry after the grace period. Monotone: a blob
    /// released while `Pending` soft-expires as soon as it becomes `Live`.
    ///
    /// Returns its weight: the blob read and written, and per segment its status read and
    /// possibly changed ([`STATUS_CHANGE_READS_WRITES`]) and the hard-expiry queue appended to.
    pub(crate) fn soft_release_blob(blob_id: BlobId) -> Weight {
        let db = T::DbWeight::get();
        let Some(mut blob) = Blobs::<T>::get(blob_id) else {
            return db.reads(1);
        };
        if blob.released {
            return db.reads(1);
        }
        let segments = blob.data_segments.len() as u64;
        blob.released = true;
        for index in &blob.data_segments {
            Self::soft_expire_data_segment(*index);
        }
        Blobs::<T>::insert(blob_id, blob);
        Self::deposit_event(Event::BlobReleased { blob_id });
        let (r, w) = STATUS_CHANGE_READS_WRITES;
        db.reads_writes(1, 1)
            .saturating_add(db.reads_writes(1 + r, 1 + w).saturating_mul(segments))
    }

    fn soft_expire_data_segment(index: DataSegmentIndex) {
        let counts = DataSegments::<T>::get(index).is_some_and(|info| {
            matches!(
                info.status,
                DataSegmentStatus::Live | DataSegmentStatus::Plotted
            )
        });
        if counts && Self::do_set_data_segment_status(index, DataSegmentStatus::SoftExpired).is_ok()
        {
            let eligible_at = frame_system::Pallet::<T>::block_number()
                .saturating_add(T::HardExpiryGracePeriod::get());
            HardExpiryQueue::<T>::append((index, eligible_at));
        }
    }

    pub(crate) fn do_release_blob(who: T::AccountId, blob_id: BlobId) -> DispatchResult {
        let blob = Blobs::<T>::get(blob_id).ok_or(Error::<T>::UnknownBlob)?;
        ensure!(blob.owner == who, Error::<T>::NotBlobOwner);
        // Only the `Owner` source (0) is implemented; other sources are allow-listed pallets
        ensure!(
            matches!(
                blob.retention,
                RetentionPredicate::OnRelease { source: 0, .. }
            ),
            Error::<T>::NotOwnerReleasable
        );
        ensure!(blob.status == BlobStatus::Closed, Error::<T>::BlobNotClosed);
        ensure!(!blob.released, Error::<T>::BlobAlreadyReleased);
        Self::soft_release_blob(blob_id);
        Ok(())
    }

    /// Per block: fire `AtHeight` predicates; at era boundaries, hard-expire through the rate
    /// limiter (AIP-3 Section 4).
    ///
    /// Returns the weight of what it did.
    pub(crate) fn process_data_segment_expiry(
        block_number: BlockNumberFor<T>,
        era_change: bool,
    ) -> Weight {
        let height: u64 = block_number.saturated_into();
        // `SoftExpiryAt` taken
        let mut weight = T::DbWeight::get().reads_writes(1, 1);
        for blob_id in SoftExpiryAt::<T>::take(height) {
            weight.saturating_accrue(Self::soft_release_blob(blob_id));
        }
        if era_change {
            weight.saturating_accrue(Self::process_hard_expiry_queue(block_number));
        }
        weight
    }

    /// Hard-expire queued segments whose grace period has passed, first in, first out, at most
    /// a fraction `x` of the counting data segments per era (at least one, so that a small live
    /// set still drains), and no more than the live-set change queue has room for: the rest waits
    /// for the next era. Returns the weight of what it did.
    pub(crate) fn process_hard_expiry_queue(block_number: BlockNumberFor<T>) -> Weight {
        let budget = (CountingDataSegments::<T>::get()
            .saturating_mul(u64::from(T::HardExpiryRatePermille::get()))
            / 1000)
            .max(1);
        let mut queue = HardExpiryQueue::<T>::get();
        let ready = queue
            .iter()
            .take_while(|(_, eligible_at)| *eligible_at <= block_number)
            .count()
            .min(budget as usize);
        // Each hard expiry queues one live-set change
        let room = (MAX_QUEUED_LIVE_SET_CHANGES as usize)
            .saturating_sub(LiveSetChanges::<T>::decode_len().unwrap_or(0));
        let ready = ready.min(room);
        for (index, _) in queue.drain(..ready) {
            let _ = Self::do_set_data_segment_status(index, DataSegmentStatus::HardExpired);
        }
        HardExpiryQueue::<T>::put(queue);
        let db = T::DbWeight::get();
        let (r, w) = STATUS_CHANGE_READS_WRITES;
        // `CountingDataSegments`, the queue read and written, the change queue's length
        db.reads_writes(3, 1)
            .saturating_add(db.reads_writes(r, w).saturating_mul(ready as u64))
    }
}
