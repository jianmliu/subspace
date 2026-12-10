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
    Blobs, Config, CountingDataSegments, CurrentLiveSetVersion, DataSegments, Error, Event,
    HardExpiryAllowance, HardExpiryQueue, HardExpiryQueueBounds, HistorySlots, LiveSetChanges,
    LiveSetVersions, LiveTreeKeptFrom, LiveWorkingTree, NextDataSegmentIndex, Pallet, SoftExpiryAt,
    SoftExpiryCount, SoftExpiryCursor,
};
// PoC-2: the soft release in progress and the ticket state it deletes
use crate::live_sum_tree::{
    LIVE_SET_CHANGES_PER_BLOCK, LIVE_SET_LEAF_UPDATES_PER_SEAL, LIVE_SET_MIN_CHANGES_PER_BLOCK,
    LIVE_SET_MIN_ITEM_DELETIONS_PER_BLOCK, LiveTreeRoot, MAX_QUEUED_LIVE_SET_CHANGES,
};
use crate::pallet::{BlobTickets, SegmentTicketPositions, SegmentTickets, SoftReleaseInProgress};
use crate::weights::WeightInfo as _;
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};
use frame_support::dispatch::DispatchResult;
use frame_support::traits::Get;
use frame_support::weights::Weight;
use frame_support::{BoundedVec, ensure};
use frame_system::pallet_prelude::BlockNumberFor;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sp_runtime::{Perbill, SaturatedConversion, Saturating};
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, LIVE_SET_LEAF_BITS, live_set_commitment,
};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::{
    DataSegmentIndex, RecordedHistorySegment, SegmentCommitment,
};
use subspace_core_primitives::solutions::{DataSlotWitness, LiveSetProof};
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
            | (Plotted, Recoverable)
            | (Plotted, SoftExpired)
            | (Recoverable, SoftExpired)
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
    ///
    /// Reads `CurrentLiveSetVersion` and at most [`ACTIVE_VERSION_LOOKUP_MAX_READS`] versions,
    /// however many versions were created within `D_v` blocks: see
    /// `Self::find_active_live_set_version`.
    pub fn active_live_set_version_at(block_number: BlockNumberFor<T>) -> Option<u32> {
        Self::find_active_live_set_version(block_number).0
    }

    /// [`Self::active_live_set_version_at`] and the number of versions it read.
    ///
    /// Versions are created in order, so their creation blocks never decrease and the active ones
    /// are a prefix `1..=a`. The newest [`ACTIVE_VERSION_LINEAR_LOOKBACK`] versions are checked one
    /// by one (in the steady state, with one version per era, the current or the previous one is
    /// active), then the older ones are bisected: at most 32 more reads for `u32` versions, so the
    /// lookup is bounded even if many versions were sealed within `D_v` blocks. `None` if no
    /// version is active, or if a version it reads is missing (never pruned in the PoC).
    pub(crate) fn find_active_live_set_version(
        block_number: BlockNumberFor<T>,
    ) -> (Option<u32>, u64) {
        let Some(current) = CurrentLiveSetVersion::<T>::get() else {
            return (None, 0);
        };
        let delay = T::LiveSetActivationDelay::get();
        let is_active = |version: u32| {
            LiveSetVersions::<T>::get(version)
                .map(|info| info.created_at.saturating_add(delay) <= block_number)
        };
        let mut reads = 0u64;
        // Every version after `newest` is known not to be active yet
        let mut newest = current;
        for _ in 0..ACTIVE_VERSION_LINEAR_LOOKBACK {
            if newest == 0 {
                return (None, reads);
            }
            reads += 1;
            match is_active(newest) {
                None => return (None, reads),
                Some(true) => return (Some(newest), reads),
                Some(false) => newest -= 1,
            }
        }
        // Bisect `1..=newest` for the last active version
        let (mut low, mut high, mut found) = (1u32, newest, None);
        while low <= high {
            let middle = low + (high - low) / 2;
            reads += 1;
            match is_active(middle) {
                None => return (None, reads),
                Some(true) => {
                    found = Some(middle);
                    low = middle + 1;
                }
                // `middle >= 1`
                Some(false) => high = middle - 1,
            }
        }
        (found, reads)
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

    /// PoC-4: data segments of a blob, in segment order; empty until the blob is closed. `None`
    /// if the blob is unknown (never opened, or dropped after expiring open).
    pub fn blob_data_segments(blob_id: BlobId) -> Option<Vec<DataSegmentIndex>> {
        Blobs::<T>::get(blob_id).map(|blob| blob.data_segments)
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
        Some(crate::live_sum_tree::members::<T>(&Self::kept_live_tree(
            version,
        )?))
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
    pub(crate) fn prune_live_set_trees(max_deletions: u32) -> crate::live_sum_tree::UpdateStats {
        if let Some(active) = Self::active_live_set_version() {
            let target =
                active.saturating_sub(crate::live_sum_tree::LIVE_SET_TREE_VERSIONS_BEFORE_ACTIVE);
            LiveTreeKeptFrom::<T>::mutate(|kept_from| *kept_from = (*kept_from).max(target));
        }
        crate::live_sum_tree::prune::<T>(LiveTreeKeptFrom::<T>::get(), max_deletions)
    }

    /// [`Self::prune_live_set_trees`] within what remains of `budget` (at least
    /// [`LIVE_SET_MIN_ITEM_DELETIONS_PER_BLOCK`] units of work), and its weight: the deletions,
    /// the versions read to find the active one, and the window and cursor. The budget is
    /// charged the bounds [`live_set_pruning_overhead`] and [`live_set_deletions_weight`].
    pub(crate) fn prune_live_set_trees_within(
        max_deletions: u32,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        budget.consume(live_set_pruning_overhead::<T>());
        let (base, per_deletion) = live_set_deletions_weight::<T>();
        let max_deletions = budget.affordable(
            base,
            per_deletion,
            LIVE_SET_MIN_ITEM_DELETIONS_PER_BLOCK.min(max_deletions),
            max_deletions,
        );
        let (_, versions_read) =
            Self::find_active_live_set_version(frame_system::Pallet::<T>::block_number());
        let stats = Self::prune_live_set_trees(max_deletions);
        // One read per unit of work: an item deleted or a version found drained
        budget.consume(base.saturating_add(per_deletion.saturating_mul(u64::from(stats.reads))));
        // The deletions as counted, or as measured (benchmark `prune_live_set_trees`, with the
        // compute of each deletion), whichever is more
        let deletions = stats
            .weight::<T>()
            .max(T::WeightInfo::prune_live_set_trees(stats.deletes / 2));
        deletions.saturating_add(
            T::DbWeight::get()
                // `CurrentLiveSetVersion`, versions, `LiveTreeKeptFrom`, `LiveTreePruneCursor`
                .reads_writes(versions_read.saturating_add(3), 2),
        )
    }

    /// Apply queued live-set changes in order, up to `max_leaves` distinct leaves and
    /// `max_entries` changes (AIP-3 Section 4a), with no budget besides (sealing, benchmarks,
    /// tests), and return the weight of what was done.
    pub(crate) fn process_live_set_changes(max_leaves: u32, max_entries: u32) -> Weight {
        Self::process_live_set_changes_within(
            max_leaves,
            max_entries,
            &mut OnInitializeBudget::unlimited(),
        )
    }

    /// Apply queued live-set changes in order, up to `max_leaves` distinct leaves and
    /// `max_entries` changes (AIP-3 Section 4a) and within what remains of `budget`, though at
    /// least [`LIVE_SET_MIN_CHANGES_PER_BLOCK`] changes; return the weight of what was done. The
    /// budget is charged [`live_set_changes_weight`] of the batch, its measured or counted bound.
    ///
    /// A segment added to the working tree gets its `first_live_version` now: the working tree is
    /// sealed as the next version, so that is the first version that lists it. A segment whose
    /// last change here clears it, or that no longer counts, gets none. One added and cleared
    /// again in later blocks before the seal keeps the version, though no version lists it; no
    /// valid witness can name it, so no hit is ever counted for it.
    pub(crate) fn process_live_set_changes_within(
        max_leaves: u32,
        max_entries: u32,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let mut queue = LiveSetChanges::<T>::get().into_inner();
        if queue.is_empty() {
            budget.consume(db.reads(1));
            return db.reads(1);
        }
        let mut leaves = sp_std::collections::btree_set::BTreeSet::new();
        let mut take = 0u32;
        for (segment, _) in queue.iter().take(max_entries as usize) {
            let leaf = segment.0 / LIVE_SET_LEAF_BITS;
            let new_leaf = !leaves.contains(&leaf);
            if new_leaf && leaves.len() as u32 >= max_leaves {
                break;
            }
            let batch =
                live_set_changes_weight::<T>(leaves.len() as u32 + u32::from(new_leaf), take + 1);
            if take >= LIVE_SET_MIN_CHANGES_PER_BLOCK && !budget.admits(batch) {
                break;
            }
            if new_leaf {
                leaves.insert(leaf);
            }
            take += 1;
        }
        budget.consume(live_set_changes_weight::<T>(leaves.len() as u32, take));
        let take = take as usize;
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
            let listed_blob = DataSegments::<T>::mutate(segment, |maybe_info| {
                let info = maybe_info.as_mut()?;
                if !info.status.counts_for_solutions() {
                    return None;
                }
                info.first_live_version.get_or_insert(version);
                info.blob
            });
            // PoC-2 storage tickets: `v_b` of the blob (AIP-6 Section 5.4.2)
            if let Some(blob_id) = listed_blob {
                Self::note_blob_listed(blob_id, version);
            }
            added += 1;
        }
        LiveSetChanges::<T>::put(BoundedVec::truncate_from(rest));
        stats.weight::<T>().saturating_add(
            // The queue, `CurrentLiveSetVersion` (twice) and the working tree; each added segment,
            // plus `BlobTickets` of its blob (`note_blob_listed`)
            db.reads_writes(4, 2)
                .saturating_add(db.reads_writes(3, 3).saturating_mul(added)),
        )
    }

    /// Most weight of `Self::process_live_set_changes` for these budgets, whatever the tree, as
    /// it counts its storage operations (the measured worst case is the benchmark
    /// `process_live_set_changes`; [`live_set_changes_weight`] is the larger of both).
    pub fn process_live_set_changes_weight_bound(max_leaves: u32, max_entries: u32) -> Weight {
        let db = T::DbWeight::get();
        crate::live_sum_tree::UpdateStats::apply_bound(max_leaves)
            .weight::<T>()
            .saturating_add(db.reads_writes(4, 2))
            .saturating_add(db.reads_writes(3, 3).saturating_mul(u64::from(max_entries)))
    }

    // PoC-2 storage tickets: `submit_ticket` and `ticket_range` are in `crate::tickets`

    /// PoC-2 interface: the measured plotting rate `R̂` in sectors per day of 14,400 blocks (AIP-6
    /// Section 6), over the last `K_R` complete eras; `None` before the first complete era. See
    /// `crate::plotting_rate`.
    pub fn plotting_rate_estimate() -> Option<u64> {
        Self::do_plotting_rate_estimate()
    }

    /// Number of data segments ever registered: every data segment index is below it, so it
    /// bounds the indices of any live list (review: callers bound lists before building a tree).
    pub fn data_segment_count() -> u64 {
        NextDataSegmentIndex::<T>::get().0
    }

    /// Root and length of a version's live list, without reading the list.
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

/// Declared weight of `advance_live_set_version`: its worst case, measured (benchmark
/// `advance_live_set_version`): the change budget of `Pallet::do_advance_live_set_version` on
/// the deepest tree right after a seal, and the seal. The call refunds down to the work it did,
/// counted as `Pallet::process_live_set_changes` counts it.
pub fn advance_live_set_version_weight_bound<T: Config>() -> Weight {
    use crate::weights::WeightInfo;
    T::WeightInfo::advance_live_set_version(
        LIVE_SET_LEAF_UPDATES_PER_SEAL,
        LIVE_SET_CHANGES_PER_BLOCK,
    )
}

/// Most storage reads and writes of one `Pallet::do_set_data_segment_status`: the segment,
/// `CountingDataSegments`, and the live-set change queue (its length, then the append).
pub const STATUS_CHANGE_READS_WRITES: (u64, u64) = (3, 3);

/// Newest live-set versions [`Pallet::active_live_set_version_at`] checks one by one before it
/// bisects the older ones.
pub const ACTIVE_VERSION_LINEAR_LOOKBACK: u32 = 2;

/// Most live-set versions one [`Pallet::active_live_set_version_at`] reads: the linear ones, then
/// a bisection of at most `u32::MAX` versions.
pub const ACTIVE_VERSION_LOOKUP_MAX_READS: u64 = ACTIVE_VERSION_LINEAR_LOOKBACK as u64 + 32;

/// Most blobs whose `AtHeight` predicate fires in one block; the rest fire in later blocks, in
/// order of height and registration.
pub const SOFT_EXPIRY_BLOBS_PER_BLOCK: u32 = 64;

/// Heights whose `AtHeight` predicates one block visits: more than one, so that after a backlog
/// (or on a chain that starts firing late) the cursor catches up with the chain.
pub const SOFT_EXPIRY_HEIGHTS_PER_BLOCK: u32 = 8;

/// Most hard expiries in one block; an era's rate-limit budget is spent over its first blocks.
pub const HARD_EXPIRIES_PER_BLOCK: u32 = 1_024;

/// Data segments soft-expired by `AtHeight` releases in every block even when the PoC-2 budget is
/// spent, so that expiry always progresses.
pub const SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK: u32 = 1;

/// Hard expiries in every block even when the PoC-2 budget is spent (when the era's allowance and
/// the live-set change queue's room allow one).
pub const HARD_EXPIRY_MIN_PER_BLOCK: u32 = 1;

/// Share of the block (`max_block`) that PoC-2's mandatory `on_initialize` work may use: the
/// share `Normal` extrinsics leave (`NORMAL_DISPATCH_RATIO` is 75%), so that a block whose
/// extrinsics use all of theirs still fits. Each lower-priority part also does a small
/// guaranteed minimum beyond it ([`on_initialize_weight_bound`]).
pub const ON_INITIALIZE_BUDGET_SHARE: Perbill = Perbill::from_percent(25);

/// PoC-2's per-block budget: [`ON_INITIALIZE_BUDGET_SHARE`] of the runtime's `max_block`.
pub fn on_initialize_budget<T: Config>() -> Weight {
    ON_INITIALIZE_BUDGET_SHARE * <T as frame_system::Config>::BlockWeights::get().max_block
}

/// The weight budget shared by PoC-2's mandatory `on_initialize` work in one block, spent in
/// priority order: (1) ticket work (the era start, blob tests, promotions, ticket-identifier
/// pruning), (2) expiry (soft, then hard), (3) live-set changes (`B_live`) and live-set tree
/// pruning. Each part does an item only if the item's bound (its benchmarked per-item weight,
/// or its counted storage weight if larger) fits what remains, apart from its guaranteed
/// minimum, and leaves the rest in its queue or cursor for the next block. Fixed costs (cursors
/// read, the era start) are spent unconditionally.
///
/// Spent past the limit only by guaranteed minimums, so a block's PoC-2 work is at most
/// [`on_initialize_weight_bound`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnInitializeBudget {
    limit: Weight,
    consumed: Weight,
}

impl OnInitializeBudget {
    /// The budget of a block: [`on_initialize_budget`].
    pub fn for_block<T: Config>() -> Self {
        Self::with_limit(on_initialize_budget::<T>())
    }

    /// A budget of `limit`.
    pub fn with_limit(limit: Weight) -> Self {
        Self {
            limit,
            consumed: Weight::zero(),
        }
    }

    /// No budget: for calls bounded otherwise (sealing, benchmarks, tests).
    pub fn unlimited() -> Self {
        Self::with_limit(Weight::MAX)
    }

    /// Weight spent so far.
    pub fn consumed(&self) -> Weight {
        self.consumed
    }

    /// What remains.
    pub fn remaining(&self) -> Weight {
        self.limit.saturating_sub(self.consumed)
    }

    /// Whether `cost` more fits what remains.
    pub fn admits(&self, cost: Weight) -> bool {
        self.consumed.saturating_add(cost).all_lte(self.limit)
    }

    /// Spend `weight`, past the limit if a guaranteed minimum needs it.
    pub fn consume(&mut self, weight: Weight) {
        self.consumed.saturating_accrue(weight);
    }

    /// Most items of `per_item` each that fit what remains after `base`: at least `min`, at most
    /// `max`.
    pub fn affordable(&self, base: Weight, per_item: Weight, min: u32, max: u32) -> u32 {
        let fit = match self.remaining().checked_sub(&base) {
            None => 0,
            Some(left) => {
                let fit = |left: u64, per: u64| left.checked_div(per).unwrap_or(u64::MAX);
                fit(left.ref_time(), per_item.ref_time())
                    .min(fit(left.proof_size(), per_item.proof_size()))
            }
        };
        fit.min(u64::from(max)).max(u64::from(min.min(max))) as u32
    }
}

/// Storage reads and writes of soft-expiring one segment of a blob: its status read and changed
/// ([`STATUS_CHANGE_READS_WRITES`]), and the hard-expiry queue's bounds read and written and its
/// entry written. Its ticket counter is deleted besides.
const SOFT_EXPIRY_SEGMENT_READS_WRITES: (u64, u64) = (
    STATUS_CHANGE_READS_WRITES.0 + 1,
    STATUS_CHANGE_READS_WRITES.1 + 2,
);

/// Storage reads and writes of one blob's soft release besides its segments: the blob read and
/// written. Its ticket state is deleted besides (`clear_blob_tickets`).
const SOFT_RELEASE_BLOB_READS_WRITES: (u64, u64) = (1, 1);

/// Weight of soft-expiring one segment of an `AtHeight` release: its storage as counted
/// (`SOFT_EXPIRY_SEGMENT_READS_WRITES` and its ticket counter and position bitmap deleted), or
/// as measured (benchmark `process_soft_expiry`, per segment), whichever is more.
pub fn soft_expiry_segment_weight<T: Config>() -> Weight {
    let (r, w) = SOFT_EXPIRY_SEGMENT_READS_WRITES;
    let db = T::DbWeight::get();
    let measured =
        T::WeightInfo::process_soft_expiry(1).saturating_sub(T::WeightInfo::process_soft_expiry(0));
    db.reads_writes(r, w + 2).max(measured)
}

/// Weight of starting the release of a blob of `segments` data segments when its `AtHeight`
/// predicate fires (or of skipping one already released): its `SoftExpiryAt` entry read and
/// deleted, the blob read and written, its ticket state deleted, and the blob decoded, bounded by
/// the measured compute of `process_soft_expiry` per segment (the benchmark's slope less its
/// storage accesses) for each of its segments.
pub fn soft_release_start_weight<T: Config>(segments: u32) -> Weight {
    let db = T::DbWeight::get();
    let segments = u64::from(segments);
    // The benchmark's storage per segment: one read and four writes (with the ticket counter and
    // the position bitmap deleted)
    let compute = T::WeightInfo::process_soft_expiry(1)
        .saturating_sub(T::WeightInfo::process_soft_expiry(0))
        .saturating_sub(db.reads_writes(1, 4));
    db.reads_writes(2, 3)
        .saturating_add(compute.saturating_mul(segments))
}

/// Fixed weight of the soft expiry of a block, spent whatever it fires: the cursor and the release
/// in progress read and written, and per height visited its count read and deleted.
pub fn soft_expiry_overhead<T: Config>() -> Weight {
    let db = T::DbWeight::get();
    db.reads_writes(2, 2).saturating_add(
        db.reads_writes(1, 1)
            .saturating_mul(SOFT_EXPIRY_HEIGHTS_PER_BLOCK.into()),
    )
}

/// Weight of one hard expiry: its entry read and deleted and its status change as counted, or as
/// measured (benchmark `process_hard_expiry_queue`, per expiry), whichever is more.
pub fn hard_expiry_weight<T: Config>() -> Weight {
    let (r, w) = STATUS_CHANGE_READS_WRITES;
    let measured = T::WeightInfo::process_hard_expiry_queue(1)
        .saturating_sub(T::WeightInfo::process_hard_expiry_queue(0));
    T::DbWeight::get().reads_writes(1 + r, 1 + w).max(measured)
}

/// Fixed weight of the hard expiry of a block: the allowance (or `CountingDataSegments`), the
/// change queue's length, the bounds and the entry that stops the scan read; the bounds and the
/// allowance written.
pub fn hard_expiry_overhead<T: Config>() -> Weight {
    T::DbWeight::get().reads_writes(4, 2)
}

/// Weight of applying `entries` queued live-set changes on `leaves` distinct leaves: as measured
/// on the deepest tree (benchmark `process_live_set_changes`) or as counted at most
/// ([`Pallet::process_live_set_changes_weight_bound`]), whichever is more; the queue read if
/// there is none.
pub fn live_set_changes_weight<T: Config>(leaves: u32, entries: u32) -> Weight {
    if entries == 0 {
        return T::DbWeight::get().reads(1);
    }
    T::WeightInfo::process_live_set_changes(leaves, entries).max(
        Pallet::<T>::process_live_set_changes_weight_bound(leaves, entries),
    )
}

/// Fixed weight of live-set tree pruning in a block: the active version looked up (as measured,
/// or its most reads), `CurrentLiveSetVersion`, `LiveTreeKeptFrom` and `LiveTreePruneCursor`.
pub fn live_set_pruning_overhead<T: Config>() -> Weight {
    let db = T::DbWeight::get();
    T::WeightInfo::active_live_set_version_lookup()
        .max(db.reads(ACTIVE_VERSION_LOOKUP_MAX_READS))
        .saturating_add(db.reads_writes(3, 2))
}

/// `(base, per unit)` of live-set tree pruning: each unit of work (an item and its record
/// deleted, or a version found drained) as counted (a read and two deletes) or as measured
/// (benchmark `prune_live_set_trees`), whichever is more.
pub fn live_set_deletions_weight<T: Config>() -> (Weight, Weight) {
    let measured_base = T::WeightInfo::prune_live_set_trees(0);
    let measured = T::WeightInfo::prune_live_set_trees(1).saturating_sub(measured_base);
    let counted_base = T::WeightInfo::live_tree_item_hashing(0);
    (
        measured_base.max(counted_base),
        measured.max(T::DbWeight::get().reads_writes(1, 2)),
    )
}

/// Most weight of PoC-2's mandatory `on_initialize` work in one block, by part: the budget,
/// which the ticket work and everything beyond the guaranteed minimums stay within, and each
/// lower-priority part's fixed cost and guaranteed minimum, which may come on top once the
/// budget is spent. (The ticket work comes first: its fixed cost is within the budget.)
pub fn on_initialize_weight_bound<T: Config>() -> [(&'static str, Weight); 5] {
    let (prune_base, per_deletion) = live_set_deletions_weight::<T>();
    [
        ("budget", on_initialize_budget::<T>()),
        (
            "soft expiry minimum",
            soft_expiry_overhead::<T>()
                .saturating_add(soft_release_start_weight::<T>(T::MaxBlobSegments::get()))
                .saturating_add(
                    soft_expiry_segment_weight::<T>()
                        .saturating_mul(SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK.into()),
                ),
        ),
        (
            "hard expiry minimum",
            hard_expiry_overhead::<T>().saturating_add(
                hard_expiry_weight::<T>().saturating_mul(HARD_EXPIRY_MIN_PER_BLOCK.into()),
            ),
        ),
        (
            "live-set changes minimum",
            live_set_changes_weight::<T>(
                LIVE_SET_MIN_CHANGES_PER_BLOCK,
                LIVE_SET_MIN_CHANGES_PER_BLOCK,
            ),
        ),
        (
            "live-set pruning minimum",
            live_set_pruning_overhead::<T>()
                .saturating_add(prune_base)
                .saturating_add(
                    per_deletion.saturating_mul(LIVE_SET_MIN_ITEM_DELETIONS_PER_BLOCK.into()),
                ),
        ),
    ]
}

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

    /// Segments of a blob, for its calls' weights (0 if unknown).
    pub(crate) fn blob_segments(blob_id: &BlobId) -> u32 {
        Blobs::<T>::get(blob_id).map_or(0, |blob| blob.segments)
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
                // Registered at a height after this block, so never behind `SoftExpiryCursor`
                let position = SoftExpiryCount::<T>::get(height);
                SoftExpiryAt::<T>::insert(height, position, blob_id);
                SoftExpiryCount::<T>::insert(height, position.saturating_add(1));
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
                Self::soft_expire_data_segment(*index, blob_id);
            }
        }
        // PoC-2 storage tickets: count tickets from now on (AIP-6 Section 5.4)
        if !blob.released {
            Self::start_blob_tickets(blob_id, blob.segments);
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

impl<T: Config> Pallet<T> {
    /// Soft expiry of a blob whose predicate fired (AIP-3 Section 4): its counting segments
    /// become `SoftExpired` and queue for hard expiry after the grace period. Monotone: a blob
    /// released while `Pending` soft-expires as soon as it becomes `Live`.
    ///
    /// Returns its weight: the blob read and written, per segment its status read and possibly
    /// changed and the hard-expiry queue appended to ([`SOFT_EXPIRY_SEGMENT_READS_WRITES`]), and
    /// its ticket state deleted.
    pub(crate) fn soft_release_blob(blob_id: BlobId) -> Weight {
        match Blobs::<T>::get(blob_id) {
            Some(blob) => Self::soft_release_read_blob(blob_id, blob),
            None => T::DbWeight::get().reads(1),
        }
    }

    /// [`Self::soft_release_blob`] of a blob already read.
    fn soft_release_read_blob(
        blob_id: BlobId,
        mut blob: BlobInfo<T::AccountId, BlockNumberFor<T>>,
    ) -> Weight {
        let db = T::DbWeight::get();
        if blob.released {
            return db.reads(1);
        }
        let segments = blob.data_segments.len() as u64;
        blob.released = true;
        for index in &blob.data_segments {
            Self::soft_expire_data_segment(*index, blob_id);
        }
        // PoC-2 storage tickets: a released blob takes no more tickets; delete its counters
        let tickets_weight = Self::clear_blob_tickets(blob_id, &blob.data_segments);
        Blobs::<T>::insert(blob_id, blob);
        Self::deposit_event(Event::BlobReleased { blob_id });
        let (r, w) = SOFT_EXPIRY_SEGMENT_READS_WRITES;
        let (br, bw) = SOFT_RELEASE_BLOB_READS_WRITES;
        db.reads_writes(br, bw)
            .saturating_add(db.reads_writes(r, w).saturating_mul(segments))
            .saturating_add(tickets_weight)
    }

    /// Soft-expire a data segment of `blob_id` if it is `Live`, `Plotted` or `Recoverable`. It
    /// still counts until hard expiry, so no live-set change is queued.
    fn soft_expire_data_segment(index: DataSegmentIndex, blob_id: BlobId) {
        let counts = DataSegments::<T>::get(index).is_some_and(|info| {
            info.blob == Some(blob_id)
                && matches!(
                    info.status,
                    DataSegmentStatus::Live
                        | DataSegmentStatus::Plotted
                        | DataSegmentStatus::Recoverable
                )
        });
        if counts && Self::do_set_data_segment_status(index, DataSegmentStatus::SoftExpired).is_ok()
        {
            let eligible_at = frame_system::Pallet::<T>::block_number()
                .saturating_add(T::HardExpiryGracePeriod::get());
            Self::queue_hard_expiry(index, eligible_at);
        }
    }

    /// Append to the hard-expiry queue.
    pub(crate) fn queue_hard_expiry(index: DataSegmentIndex, eligible_at: BlockNumberFor<T>) {
        HardExpiryQueueBounds::<T>::mutate(|(_head, tail)| {
            HardExpiryQueue::<T>::insert(*tail, (index, eligible_at));
            *tail = tail.saturating_add(1);
        });
    }

    /// The hard-expiry queue, in order (tests).
    #[cfg(test)]
    pub(crate) fn hard_expiry_queue() -> Vec<(DataSegmentIndex, BlockNumberFor<T>)> {
        let (head, tail) = HardExpiryQueueBounds::<T>::get();
        (head..tail).filter_map(HardExpiryQueue::<T>::get).collect()
    }

    /// Blobs whose `AtHeight` predicate is still to fire at `height`, in order (tests).
    #[cfg(test)]
    pub(crate) fn soft_expiry_at(height: u64) -> Vec<BlobId> {
        (0..SoftExpiryCount::<T>::get(height))
            .filter_map(|position| SoftExpiryAt::<T>::get(height, position))
            .collect()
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

    /// Per block: fire `AtHeight` predicates; hard-expire through the rate limiter, whose budget
    /// is set at era boundaries (AIP-3 Section 4); both within what remains of `budget`.
    ///
    /// Returns the weight of what it did.
    pub(crate) fn process_data_segment_expiry(
        block_number: BlockNumberFor<T>,
        era_change: bool,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        Self::fire_soft_expiry(
            block_number,
            SOFT_EXPIRY_HEIGHTS_PER_BLOCK,
            SOFT_EXPIRY_BLOBS_PER_BLOCK,
            budget,
        )
        .saturating_add(Self::hard_expire(
            block_number,
            era_change,
            HARD_EXPIRIES_PER_BLOCK,
            budget,
        ))
    }

    /// [`Self::fire_soft_expiry`] with no budget but its per-block counts (benchmarks).
    #[cfg(feature = "runtime-benchmarks")]
    pub(crate) fn process_soft_expiry(block_number: BlockNumberFor<T>) -> Weight {
        Self::fire_soft_expiry(
            block_number,
            SOFT_EXPIRY_HEIGHTS_PER_BLOCK,
            SOFT_EXPIRY_BLOBS_PER_BLOCK,
            &mut OnInitializeBudget::unlimited(),
        )
    }

    /// Fire the `AtHeight` predicates of heights up to `block_number`, from `SoftExpiryCursor` in
    /// order of height and registration, visiting at most `max_heights` heights and starting at
    /// most `max_blobs` releases. A release soft-expires its blob's data segments in order, one
    /// at a time, while `budget` allows (at least [`SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK`] per
    /// block), and resumes in the next block from `SoftReleaseInProgress` before any other
    /// fires. The blob is `released` (and takes no more tickets) from the block its release
    /// starts; `BlobReleased` is deposited with its last segment. Returns its weight, all spent
    /// from `budget`. A release is only started if one of `B_max` segments could start within
    /// the budget, except as the block's guaranteed minimum.
    pub(crate) fn fire_soft_expiry(
        block_number: BlockNumberFor<T>,
        max_heights: u32,
        max_blobs: u32,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let now: u64 = block_number.saturated_into();
        let largest_start = soft_release_start_weight::<T>(T::MaxBlobSegments::get())
            .saturating_add(soft_expiry_segment_weight::<T>());
        // The cursor and the release in progress
        let mut weight = db.reads(2);
        let mut segments = 0u32;
        let in_progress = SoftReleaseInProgress::<T>::get();
        let mut release = in_progress;
        let start = SoftExpiryCursor::<T>::get();
        let (mut height, mut position) = start;
        let resumed = match release.as_mut() {
            Some(release) => {
                Self::continue_soft_release(release, &mut weight, budget, &mut segments)
            }
            None => true,
        };
        if resumed {
            release = None;
            let (mut heights, mut blobs) = (0u32, 0u32);
            'heights: while height <= now && heights < max_heights {
                heights += 1;
                let count = SoftExpiryCount::<T>::get(height);
                weight.saturating_accrue(db.reads(1));
                while position < count {
                    // The block's guaranteed minimum may start one release whatever the budget
                    let guaranteed = blobs == 0 && segments < SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK;
                    if blobs == max_blobs
                        || (!guaranteed && !budget.admits(weight.saturating_add(largest_start)))
                    {
                        break 'heights;
                    }
                    let blob = SoftExpiryAt::<T>::take(height, position)
                        .and_then(|blob_id| Some((blob_id, Blobs::<T>::get(blob_id)?)));
                    blobs += 1;
                    position += 1;
                    let Some((blob_id, mut blob)) = blob else {
                        weight.saturating_accrue(soft_release_start_weight::<T>(0));
                        continue;
                    };
                    weight.saturating_accrue(soft_release_start_weight::<T>(
                        blob.data_segments.len() as u32,
                    ));
                    if blob.released {
                        continue;
                    }
                    blob.released = true;
                    // Data segments of a blob are registered at contiguous indices; each is
                    // checked to belong to the blob all the same
                    let mut started = match (blob.data_segments.first(), blob.data_segments.last())
                    {
                        (Some(first), Some(last)) => {
                            (blob_id, *first, DataSegmentIndex(last.0.saturating_add(1)))
                        }
                        _ => (blob_id, DataSegmentIndex(0), DataSegmentIndex(0)),
                    };
                    Blobs::<T>::insert(blob_id, blob);
                    // PoC-2 storage tickets: a released blob takes no more tickets; its segments'
                    // counters go with them
                    BlobTickets::<T>::remove(blob_id);
                    if !Self::continue_soft_release(
                        &mut started,
                        &mut weight,
                        budget,
                        &mut segments,
                    ) {
                        release = Some(started);
                        break 'heights;
                    }
                }
                // Every predicate of this height fired
                if count > 0 {
                    SoftExpiryCount::<T>::remove(height);
                    weight.saturating_accrue(db.writes(1));
                }
                height += 1;
                position = 0;
            }
        }
        if release != in_progress {
            SoftReleaseInProgress::<T>::set(release);
            weight.saturating_accrue(db.writes(1));
        }
        if (height, position) != start {
            SoftExpiryCursor::<T>::put((height, position));
            weight.saturating_accrue(db.writes(1));
        }
        budget.consume(weight);
        weight
    }

    /// Soft-expire the data segments `next..end` of a release in order while `budget` admits
    /// them (counting `weight` spent so far), at least [`SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK`] a
    /// block (`segments` counts the block's). Deposits `BlobReleased` and returns `true` once
    /// the last one is done.
    fn continue_soft_release(
        (blob_id, next, end): &mut (BlobId, DataSegmentIndex, DataSegmentIndex),
        weight: &mut Weight,
        budget: &OnInitializeBudget,
        segments: &mut u32,
    ) -> bool {
        let segment_weight = soft_expiry_segment_weight::<T>();
        while next.0 < end.0 {
            if *segments >= SOFT_EXPIRY_MIN_SEGMENTS_PER_BLOCK
                && !budget.admits(weight.saturating_add(segment_weight))
            {
                return false;
            }
            weight.saturating_accrue(segment_weight);
            SegmentTickets::<T>::remove(*next);
            SegmentTicketPositions::<T>::remove(*next);
            Self::soft_expire_data_segment(*next, *blob_id);
            next.0 += 1;
            *segments += 1;
        }
        Self::deposit_event(Event::BlobReleased { blob_id: *blob_id });
        true
    }

    /// Hard-expire queued segments whose grace period has passed, first in, first out, at most a
    /// fraction `x` of the counting data segments per era (at least one, so that a small live set
    /// still drains). The era's budget is set at its boundary, for the segments eligible then, and
    /// spent at most [`HARD_EXPIRIES_PER_BLOCK`] per block and no more than the live-set change
    /// queue has room for; what it does not reach waits for the next era. No budget besides
    /// (benchmarks, tests). Returns the weight of what it did.
    #[cfg(any(test, feature = "runtime-benchmarks"))]
    pub(crate) fn process_hard_expiry_queue(
        block_number: BlockNumberFor<T>,
        era_change: bool,
    ) -> Weight {
        Self::hard_expire(
            block_number,
            era_change,
            HARD_EXPIRIES_PER_BLOCK,
            &mut OnInitializeBudget::unlimited(),
        )
    }

    /// [`Self::process_hard_expiry_queue`] with at most `max_per_block` expiries, within what
    /// remains of `budget` (at least [`HARD_EXPIRY_MIN_PER_BLOCK`] when the allowance and the
    /// change queue's room allow). Only the entries it expires, and the one that stops it, are
    /// read. The budget is charged [`hard_expiry_overhead`] and [`hard_expiry_weight`] per entry.
    pub(crate) fn hard_expire(
        block_number: BlockNumberFor<T>,
        era_change: bool,
        max_per_block: u32,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let (mut allowance, cutoff) = if era_change {
            let budget = (CountingDataSegments::<T>::get()
                .saturating_mul(u64::from(T::HardExpiryRatePermille::get()))
                / 1000)
                .max(1);
            (budget, block_number)
        } else {
            HardExpiryAllowance::<T>::get()
        };
        // The allowance, or `CountingDataSegments` at an era boundary
        let mut weight = db.reads(1);
        if allowance == 0 {
            budget.consume(weight);
            return weight;
        }
        let overhead = hard_expiry_overhead::<T>();
        let per_expiry = hard_expiry_weight::<T>();
        // Each hard expiry queues one live-set change
        let room = u64::from(MAX_QUEUED_LIVE_SET_CHANGES)
            .saturating_sub(LiveSetChanges::<T>::decode_len().unwrap_or(0) as u64);
        let limit = allowance.min(u64::from(max_per_block)).min(room);
        let (mut head, tail) = HardExpiryQueueBounds::<T>::get();
        let start = head;
        // The change queue's length and the bounds
        weight.saturating_accrue(db.reads(2));
        let (r, w) = STATUS_CHANGE_READS_WRITES;
        while head - start < limit && head < tail {
            if head - start >= u64::from(HARD_EXPIRY_MIN_PER_BLOCK)
                && !budget
                    .admits(overhead.saturating_add(per_expiry.saturating_mul(head - start + 1)))
            {
                break;
            }
            let entry = HardExpiryQueue::<T>::get(head);
            weight.saturating_accrue(db.reads(1));
            match entry {
                // Eligible after the boundary: the next era's
                Some((_, eligible_at)) if eligible_at > cutoff => {
                    allowance = 0;
                    break;
                }
                Some((index, _)) => {
                    let _ = Self::do_set_data_segment_status(index, DataSegmentStatus::HardExpired);
                    weight.saturating_accrue(db.reads_writes(r, w));
                }
                None => {}
            }
            HardExpiryQueue::<T>::remove(head);
            weight.saturating_accrue(db.writes(1));
            head += 1;
        }
        if head == tail {
            allowance = 0;
        }
        if head != start {
            HardExpiryQueueBounds::<T>::put((head, tail));
            weight.saturating_accrue(db.writes(1));
        }
        HardExpiryAllowance::<T>::put((allowance.saturating_sub(head - start), cutoff));
        budget.consume(overhead.saturating_add(per_expiry.saturating_mul(head - start)));
        weight.saturating_add(db.writes(1))
    }
}
