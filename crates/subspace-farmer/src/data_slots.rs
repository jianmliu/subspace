//! PoC-2 (AIP-3 Sections 5-7, AIP-6 Section 5.6): the farmer side of data slots, on top of
//! `subspace_farmer_components::data_slots`.
//!
//! [`DataSlots`] is shared by the plotters, the farms and the refill pass of one farmer process. It
//! learns `H`, `M` and the active live-set version from the node (`subspace_dataSlotsInfo`),
//! fetches each version's live list once (`subspace_liveSet`) and builds its [`LiveSetTree`]
//! locally. Every list, fetched or kept, is checked against the root and length chain state holds
//! for its version (`subspace_dataSlotsInfo` for the active one, `subspace_liveSetVersionInfo` for
//! any other), so the farmer never takes the target of a slot on trust: targets always come from
//! [`derive_data_slot`] over a list whose root it checked, and commitments and statuses of data
//! segments come from chain state (`subspace_dataSegment`). Before a tree is built from a list,
//! the list is bounded by the number of data segments on chain ([`check_live_list_bounds`]): a
//! tree's size follows its largest index, so an unbounded index would allocate without limit.
//!
//! Per plotting or refill run, [`DataSlots::context`] pins one block (`at`) and the active version:
//! [`DataSlotsContext`] is the [`DataPieceSource`] for that run. Pieces are read from a local
//! directory (`--poc2-data-pieces-dir`) laid out as `<dir>/data-segment-<index>/piece-<position>.bin`
//! (raw bytes of one [`Piece`]), on the blocking thread pool; the file only supplies bytes, the
//! segment commitment and position the piece is checked against come from chain state.
//!
//! [`DataSlots`] is also the [`DataSlotWitnessProvider`] used when proving: the witness of a data
//! slot comes from the local tree of the slot's stored version, and is withheld once the segment
//! no longer counts for solutions.
//!
//! The node keeps the trees of the active version, the one before it and newer ones only (AIP-3
//! Section 4a); older versions keep just their root and length on chain, so their lists are no
//! longer served while slots filled at them still count. Each farm therefore keeps the list of
//! every version it may have filled slots at: `<farm>/poc2-live-sets/<version>.bin`
//! ([`PersistedLiveSet`], SCALE). Lists are kept rather than per-slot proofs: one list serves the
//! targets (refill) and the witnesses of every slot at its version, and at 541,000 live segments
//! it is about 4.3 MB, whereas a proof is about 0.5 KB per slot (over 200 MB for 500,000 data
//! slots).
//!
//! A kept list is never trusted for being on disk: it is checked against the chain's root and
//! length of its version when it is loaded (or, if it cannot be checked then, on later refreshes
//! and before it is first used), and only a list that does not decode or that the chain's known
//! root and length disagree with is removed (and written again from the node while the node still
//! serves it). A version the node does not know (roots are never pruned on chain, so the node is
//! behind), a failed read, or a list that does not fit a possibly stale count of data segments
//! leaves the file on disk, unused, until it can be checked. Only lists in memory, all checked, are written to farms. Two
//! farms holding different lists for a version cannot both match the chain; the one that does is
//! kept. Writes go through a temporary file unique to the writer, synced, renamed and the
//! directory synced, on the blocking thread pool; stray temporary files are removed when a farm
//! is added, and failed writes are retried on the next refresh. The refill pass prunes kept lists
//! no data slot of the farm uses any more.
//!
//! PoC-2 limit: in cluster mode the controller forwards these calls to the node over NATS; a whole
//! live list (4.3 MB at 541,000 segments) does not fit one NATS message (2 MiB `max_payload`), so
//! it is transferred in chunks (`ClusterControllerDataSlotsRequest::LiveSetChunk`). Cluster mode
//! has no pieces directory, so its data slots stay empty.

use crate::node_client::NodeClient;
use async_lock::Mutex as AsyncMutex;
use parity_scale_codec::{Decode, Encode};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use std::{fmt, fs, io};
use subspace_core_primitives::BlockHash;
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, DataSlotTarget, LiveSetTree, derive_data_slot,
};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::{DataSlotWitness, SolutionRange};
use subspace_farmer_components::data_slots::{
    DataPiece, DataPieceSource, DataSlotWitnessProvider, DataSlotsOptions, EMPTY_DATA_SLOT_VERSION,
    is_fill_version,
};
use subspace_rpc_primitives::{DataSegmentState, DataSlotsInfo, LiveSetVersionInfo};
use tokio::sync::watch;
use tokio::task;
use tracing::{debug, info, warn};

/// How often [`DataSlots`] re-reads the active version and the status of the data segments
/// witnesses were asked for
pub const DATA_SLOTS_REFRESH_INTERVAL: Duration = Duration::from_secs(6);

/// PoC-2 storage tickets: default of [`DataSlots::max_tickets_per_slot`]. A ticket costs about as
/// much to prove as a solution (one proof-of-space table), and the runtime takes at most `T_blk`
/// (32) per block from all farmers.
pub const DEFAULT_MAX_TICKETS_PER_SLOT: usize = 4;

/// Path of the piece at `position` of data segment `segment` under `dir`:
/// `<dir>/data-segment-<index>/piece-<position>.bin`
pub fn data_piece_path(dir: &Path, segment: DataSegmentIndex, position: u16) -> PathBuf {
    dir.join(format!("data-segment-{}", segment.0))
        .join(format!("piece-{position}.bin"))
}

/// Directory under a farm's directory where the live lists of the versions its data slots were
/// filled at are kept, one file per version (see [`live_set_path`])
pub const LIVE_SETS_DIR: &str = "poc2-live-sets";

/// Path of the kept live list of `version` under a farm's `live_sets_dir`
/// (`<farm>/poc2-live-sets/<version>.bin`, a SCALE-encoded [`PersistedLiveSet`])
pub fn live_set_path(live_sets_dir: &Path, version: u32) -> PathBuf {
    live_sets_dir.join(format!("{version}.bin"))
}

/// Marker in the names of temporary files a kept list is written through
/// (`<version>.bin.tmp-<pid>-<n>`)
const TEMP_FILE_MARKER: &str = ".bin.tmp-";

/// Bytes of an encoded [`PersistedLiveSet`] besides its segments (8 bytes each): version, length,
/// root and at most 9 bytes of compact length prefix
const PERSISTED_LIVE_SET_OVERHEAD: u64 = 4 + 8 + 32 + 9;

/// A live list as kept on disk: the list, and the length and root chain state holds for the
/// version. Checked against chain state again on load.
#[derive(Debug, Encode, Decode)]
pub struct PersistedLiveSet {
    /// Live-set version
    pub version: u32,
    /// Length chain state holds for the version
    pub len: u64,
    /// Root chain state holds for the version
    pub root: Blake3Hash,
    /// Live segments in increasing order
    pub segments: Vec<DataSegmentIndex>,
}

/// Bound a live list of `version` by `data_segment_count`, the number of data segments ever
/// registered on chain (`DataSlotsInfo::data_segment_count`): every entry of a real list is
/// below it, and so is its length. Checked before a tree is built from any list, since a tree's
/// size follows its largest index.
pub fn check_live_list_bounds(
    version: u32,
    segments: &[DataSegmentIndex],
    data_segment_count: u64,
) -> anyhow::Result<()> {
    if segments.len() as u64 > data_segment_count {
        return Err(anyhow::anyhow!(
            "Live list of version {version} has {} entries, more than the {data_segment_count} data \
            segments on chain",
            segments.len()
        ));
    }
    if let Some(max) = segments.iter().max()
        && max.0 >= data_segment_count
    {
        return Err(anyhow::anyhow!(
            "Live list of version {version} names data segment {}, chain has {data_segment_count}",
            max.0
        ));
    }
    Ok(())
}

/// Hard ceiling on the number of data segments on chain (`DataSlotsInfo::data_segment_count`)
/// the farmer accepts from the node: a larger count is a bad reply and is rejected, so that one
/// reply cannot lift the bounds of [`check_live_list_bounds`] and of kept files.
///
/// It also bounds what a lying node can make the farmer allocate: a live-set tree has one 32-byte
/// word per 256 indices up to the largest index, so `2^30` caps it at `2^22` words, 128 MiB. The
/// 100x projection of the index space is about 86 million segments (about `2^27`), well below.
/// (`2^40`, the earlier ceiling, allowed 128 GiB.)
pub const MAX_DATA_SEGMENT_COUNT: u64 = 1 << 30;

/// `data_segment_count` as reported by the node, if at most [`MAX_DATA_SEGMENT_COUNT`]
pub fn checked_data_segment_count(data_segment_count: u64) -> anyhow::Result<u64> {
    if data_segment_count > MAX_DATA_SEGMENT_COUNT {
        return Err(anyhow::anyhow!(
            "Node reports {data_segment_count} data segments on chain, more than the ceiling of \
            {MAX_DATA_SEGMENT_COUNT}"
        ));
    }
    Ok(data_segment_count)
}

/// Why a kept list was not loaded ([`LiveSet::read`])
#[derive(Debug)]
pub enum KeptListError {
    /// The file could not be read now (e.g. a transient I/O error): left on disk, tried again
    /// later
    Io(io::Error),
    /// The list does not fit the number of data segments on chain as last reported, which may be
    /// stale (or the chain's length for the version is larger than that count): left on disk, not
    /// used, tried again later
    OutOfBounds(anyhow::Error),
    /// The file does not decode, or does not match the root and length chain state holds for its
    /// version: removed
    Mismatch(anyhow::Error),
}

impl KeptListError {
    /// Whether the file is known to be wrong (and is removed), rather than not usable now
    pub fn is_mismatch(&self) -> bool {
        matches!(self, Self::Mismatch(_))
    }
}

impl fmt::Display for KeptListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::OutOfBounds(error) => write!(f, "out of bounds: {error}"),
            Self::Mismatch(error) => write!(f, "mismatch: {error}"),
        }
    }
}

impl std::error::Error for KeptListError {}

/// Live list of one live-set version with its sum tree (AIP-3 Section 4a), built locally.
/// `live_v[i]` is the `i`-th live segment in increasing order, whatever order the list came in.
pub struct LiveSet {
    version: u32,
    tree: LiveSetTree,
    root: Blake3Hash,
}

impl fmt::Debug for LiveSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveSet")
            .field("version", &self.version)
            .field("len", &self.len())
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl LiveSet {
    /// Build the tree of `segments`, the live list of `version`, once the list is bounded by
    /// `data_segment_count` ([`check_live_list_bounds`]). Not checked against a root: see
    /// [`Self::new_checked`].
    pub fn new(
        version: u32,
        segments: &[DataSegmentIndex],
        data_segment_count: u64,
    ) -> anyhow::Result<Self> {
        // Bounds checked first for a precise error; the bounded constructor checks the indexes
        // again before it allocates
        check_live_list_bounds(version, segments, data_segment_count)?;
        let tree = LiveSetTree::new_bounded(segments, data_segment_count).ok_or_else(|| {
            anyhow::anyhow!("Live list of version {version} is out of the data segment range")
        })?;
        let root = tree.root();
        Ok(Self {
            version,
            tree,
            root,
        })
    }

    /// [`Self::new`], checked against the version, length and root chain state holds
    /// (`expected`). A list that does not match is rejected: the farmer never derives targets
    /// from it.
    pub fn new_checked(
        segments: &[DataSegmentIndex],
        data_segment_count: u64,
        expected: &LiveSetVersionInfo,
    ) -> anyhow::Result<Self> {
        let live_set = Self::new(expected.version, segments, data_segment_count)?;
        live_set.check(expected)?;
        Ok(live_set)
    }

    fn check(&self, expected: &LiveSetVersionInfo) -> anyhow::Result<()> {
        if self.version != expected.version {
            return Err(anyhow::anyhow!(
                "Live list of version {} checked against version {}",
                self.version,
                expected.version
            ));
        }
        if self.len() != expected.len {
            return Err(anyhow::anyhow!(
                "Live list of version {} has {} segments, chain says {}",
                self.version,
                self.len(),
                expected.len
            ));
        }
        if self.root != expected.root {
            return Err(anyhow::anyhow!(
                "Live list of version {} does not match the live-set root on chain",
                self.version
            ));
        }
        Ok(())
    }

    /// Read the list kept at `path` and check it against `expected`, the version, length and root
    /// chain state holds. A file larger than a list of `expected.len` segments could be, one that
    /// does not decode, names another version, records another root or length, or whose list does
    /// not match is a [`KeptListError::Mismatch`]. A list that does not fit `data_segment_count`
    /// (as last reported, possibly stale) is [`KeptListError::OutOfBounds`], and a failed read
    /// [`KeptListError::Io`]: neither says the file is wrong.
    ///
    /// Blocking: reads the file.
    pub fn read(
        path: &Path,
        expected: &LiveSetVersionInfo,
        data_segment_count: u64,
    ) -> Result<Self, KeptListError> {
        if expected.len > data_segment_count {
            return Err(KeptListError::OutOfBounds(anyhow::anyhow!(
                "Chain length {} of version {} exceeds the {data_segment_count} data segments \
                last reported on chain",
                expected.len,
                expected.version
            )));
        }
        // A list of the chain's length is at most this large; bounded by the count above
        let max_size = PERSISTED_LIVE_SET_OVERHEAD.saturating_add(expected.len.saturating_mul(8));
        let size = fs::metadata(path).map_err(KeptListError::Io)?.len();
        if size > max_size {
            return Err(KeptListError::Mismatch(anyhow::anyhow!(
                "{} is {size} bytes, more than a list of the chain's {} segments",
                path.display(),
                expected.len
            )));
        }
        let bytes = fs::read(path).map_err(KeptListError::Io)?;
        let mismatch = |error: anyhow::Error| KeptListError::Mismatch(error);
        let persisted = PersistedLiveSet::decode(&mut bytes.as_slice()).map_err(|error| {
            mismatch(anyhow::anyhow!(
                "Failed to decode {}: {error}",
                path.display()
            ))
        })?;
        if persisted.version != expected.version {
            return Err(mismatch(anyhow::anyhow!(
                "{} holds version {} instead of {}",
                path.display(),
                persisted.version,
                expected.version
            )));
        }
        if persisted.len != expected.len
            || persisted.root != expected.root
            || persisted.segments.len() as u64 != expected.len
        {
            return Err(mismatch(anyhow::anyhow!(
                "{} records a root or length other than the chain's",
                path.display()
            )));
        }
        let live_set = Self::new(expected.version, &persisted.segments, data_segment_count)
            .map_err(KeptListError::OutOfBounds)?;
        live_set.check(expected).map_err(mismatch)?;
        Ok(live_set)
    }

    /// Write the list to `path` through a temporary file unique to this writer, synced and renamed,
    /// then sync the directory: a crash never leaves a partial file under the final name, and
    /// concurrent writers of one version never share a temporary file.
    ///
    /// Blocking: writes the file.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

        let persisted = PersistedLiveSet {
            version: self.version,
            len: self.len(),
            root: self.root,
            segments: self.tree.segments().to_vec(),
        };
        let file_name = path
            .file_name()
            .ok_or_else(|| io::Error::other(format!("{} has no file name", path.display())))?;
        let mut tmp_name = file_name.to_os_string();
        tmp_name.push(format!(
            ".tmp-{}-{}",
            std::process::id(),
            TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = path.with_file_name(tmp_name);

        let result = (|| {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&persisted.encode())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
        // Persist the rename (not supported for directories on every platform)
        #[cfg(unix)]
        if let Some(dir) = path.parent() {
            fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    /// Live-set version
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Number of data segments in the list
    pub fn len(&self) -> u64 {
        self.tree.len()
    }

    /// Whether the list is empty
    pub fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// Live-set root of the list
    pub fn root(&self) -> &Blake3Hash {
        &self.root
    }

    /// Live segments in increasing order
    pub fn segments(&self) -> &[DataSegmentIndex] {
        self.tree.segments()
    }

    /// Whether `segment` is in the list
    pub fn contains(&self, segment: DataSegmentIndex) -> bool {
        self.tree.segments().binary_search(&segment).is_ok()
    }

    /// Target of data slot `piece_offset` of `sector_id` at this version, with the data segment at
    /// its live index. `None` for an empty list.
    pub fn target(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
    ) -> Option<(DataSlotTarget, DataSegmentIndex)> {
        let target = derive_data_slot(sector_id, piece_offset, self.version, self.len())?;
        let segment = self.tree.segment(target.live_index)?;
        Some((target, segment))
    }

    /// Witness of data slot `piece_offset` of `sector_id` filled at this version, from the local
    /// tree (no status check)
    pub fn witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
    ) -> Option<DataSlotWitness> {
        let (target, data_segment) = self.target(sector_id, piece_offset)?;
        let live_set_proof = self.tree.proof(target.live_index)?;
        Some(DataSlotWitness {
            version: self.version,
            live_set_len: self.len(),
            live_set_proof,
            data_segment,
        })
    }
}

#[derive(Debug, Default)]
struct State {
    /// Active version's list
    active: Option<Arc<LiveSet>>,
    /// Lists of every version seen so far or loaded from a farm, each checked against the root
    /// and length chain state holds for its version (a version's list never changes). Only these
    /// are written to farms.
    live_sets: HashMap<u32, Arc<LiveSet>>,
    /// `<farm>/poc2-live-sets` of every farm, where lists are kept (see
    /// [`DataSlots::add_farm_directory`])
    live_sets_dirs: Vec<PathBuf>,
    /// Lists whose write to a farm failed, retried on the next refresh
    pending_writes: HashSet<(PathBuf, u32)>,
    /// Number of data segments on chain as of the last accepted `subspace_dataSlotsInfo` (not the
    /// largest ever seen: a bad reply must not lift the bound for good), for callers without a
    /// reply of their own (adding a farm). Runs bound lists by the count of their own reply.
    data_segment_count: u64,
    /// Versions kept by a farm that could not be checked against the chain yet (the node does not
    /// know the version yet, could not be asked, the file could not be read, or the list does not
    /// fit the count last reported): left on disk, not used, tried again on every refresh
    unchecked_kept: HashSet<u32>,
    /// Versions slots were filled at that are neither kept nor served by the node, logged once
    missing_versions: HashSet<u32>,
    /// Status of data segments witnesses were asked for, as of the last refresh (`None`: not on
    /// chain)
    segment_statuses: HashMap<DataSegmentIndex, Option<DataSegmentStatus>>,
    /// PoC-2 storage tickets: the ticket range `r_t` as of the last `subspace_dataSlotsInfo`
    ticket_range: Option<SolutionRange>,
    /// Versions witnesses were asked for that are not known yet
    wanted_versions: HashSet<u32>,
    /// Data segments witnesses were asked for whose status is not known yet
    wanted_segments: HashSet<DataSegmentIndex>,
}

/// PoC-2: data slots of one farmer process, see the [module docs](self)
pub struct DataSlots {
    node_client: Arc<dyn NodeClient>,
    pieces_dir: Option<PathBuf>,
    max_pieces_in_sector: u16,
    history_slots: u16,
    refill_interval: Duration,
    state: RwLock<State>,
    active_version: watch::Sender<Option<u32>>,
    /// Storage tickets each farm proves and submits per block slot at most, 0 for none
    max_tickets_per_slot: AtomicUsize,
}

impl fmt::Debug for DataSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataSlots")
            .field("pieces_dir", &self.pieces_dir)
            .field("max_pieces_in_sector", &self.max_pieces_in_sector)
            .field("history_slots", &self.history_slots)
            .finish_non_exhaustive()
    }
}

impl DataSlots {
    /// Read `H`, `M` and the active version from the node, fetch and check the active version's
    /// list, and start refreshing in the background (every [`DATA_SLOTS_REFRESH_INTERVAL`], for
    /// as long as the returned instance lives).
    ///
    /// `pieces_dir`: where data-slot pieces are read from; without it data slots are left empty.
    /// `refill_interval`: how often farms look for dead or empty data slots to refill, besides
    /// every time the active version changes.
    pub async fn new(
        node_client: Arc<dyn NodeClient>,
        pieces_dir: Option<PathBuf>,
        refill_interval: Duration,
    ) -> anyhow::Result<Arc<Self>> {
        let info = node_client
            .data_slots_info(None)
            .await
            .map_err(|error| anyhow::anyhow!("Failed to get data slots info: {error}"))?;
        if info.history_slots > info.max_pieces_in_sector {
            return Err(anyhow::anyhow!(
                "History slots {} exceed max pieces in sector {}",
                info.history_slots,
                info.max_pieces_in_sector
            ));
        }
        let (active_version, _) = watch::channel(None);
        let data_slots = Arc::new(Self {
            node_client,
            pieces_dir,
            max_pieces_in_sector: info.max_pieces_in_sector,
            history_slots: info.history_slots,
            refill_interval,
            state: RwLock::default(),
            active_version,
            max_tickets_per_slot: AtomicUsize::new(DEFAULT_MAX_TICKETS_PER_SLOT),
        });
        let data_segment_count = data_slots.accept_data_segment_count(&info)?;
        data_slots.update_active(&info, data_segment_count).await?;

        info!(
            max_pieces_in_sector = %info.max_pieces_in_sector,
            history_slots = %info.history_slots,
            active_live_set_version = ?info.active_live_set_version,
            active_live_set_len = ?info.active_live_set_len,
            data_segment_count = %info.data_segment_count,
            pieces_dir = ?data_slots.pieces_dir,
            "PoC-2: data slots"
        );
        if data_slots.has_data_slots() && data_slots.pieces_dir.is_none() {
            info!("PoC-2: no `--poc2-data-pieces-dir`, data slots will be left empty");
        }

        tokio::spawn(Self::refresher(Arc::downgrade(&data_slots)));

        Ok(data_slots)
    }

    /// `M`, pieces per sector
    pub fn max_pieces_in_sector(&self) -> u16 {
        self.max_pieces_in_sector
    }

    /// `H`: offsets below are history slots, from it up data slots
    pub fn history_slots(&self) -> u16 {
        self.history_slots
    }

    /// Whether sectors have data slots on this chain (`H < M`)
    pub fn has_data_slots(&self) -> bool {
        self.history_slots < self.max_pieces_in_sector
    }

    /// Whether data slots can be filled (and refilled) by this farmer: the chain has data slots
    /// and a pieces directory was given
    pub fn can_fill(&self) -> bool {
        self.has_data_slots() && self.pieces_dir.is_some()
    }

    /// How often farms look for data slots to refill
    pub fn refill_interval(&self) -> Duration {
        self.refill_interval
    }

    /// Notified with the active live-set version every time it changes
    pub fn subscribe_active_version(&self) -> watch::Receiver<Option<u32>> {
        self.active_version.subscribe()
    }

    /// PoC-2 storage tickets (AIP-6 Section 5.4.1): the current era's ticket range `r_t` as of the
    /// last `subspace_dataSlotsInfo` (refreshed every [`DATA_SLOTS_REFRESH_INTERVAL`]), `None`
    /// while the chain has none: no tickets then.
    pub fn ticket_range(&self) -> Option<SolutionRange> {
        self.state.read().ticket_range
    }

    /// PoC-2 storage tickets: whether data segment `segment` takes tickets (its blob is `Live` or
    /// `Plotted`, not yet `Recoverable`) as of the last refresh. A segment whose status is not
    /// known yet does not, and the next refresh asks for it.
    pub fn segment_takes_tickets(&self, segment: DataSegmentIndex) -> bool {
        let state = self.state.read();
        match state.segment_statuses.get(&segment) {
            Some(status) => status.is_some_and(DataSegmentStatus::takes_tickets),
            None => {
                drop(state);
                self.state.write().wanted_segments.insert(segment);
                false
            }
        }
    }

    /// PoC-2 storage tickets each farm proves and submits per block slot at most, 0 for none
    pub fn max_tickets_per_slot(&self) -> usize {
        self.max_tickets_per_slot.load(Ordering::Relaxed)
    }

    /// Set [`Self::max_tickets_per_slot`] (default [`DEFAULT_MAX_TICKETS_PER_SLOT`])
    pub fn set_max_tickets_per_slot(&self, max_tickets_per_slot: usize) {
        self.max_tickets_per_slot
            .store(max_tickets_per_slot, Ordering::Relaxed);
    }

    /// Active version's list, if any
    pub fn active_live_set(&self) -> Option<Arc<LiveSet>> {
        self.state.read().active.clone()
    }

    /// Data-slot context for one plotting or refill run: one `subspace_dataSlotsInfo` call pins
    /// the block and the active version for everything the run reads.
    pub async fn context(&self) -> anyhow::Result<DataSlotsContext> {
        let info = self.info().await?;
        let data_segment_count = self.accept_data_segment_count(&info)?;
        let active = self.update_active(&info, data_segment_count).await?;
        let (version, live_set) = match (active, &self.pieces_dir) {
            (Some(live_set), Some(_)) if self.has_data_slots() => {
                (live_set.version, Some(live_set))
            }
            // No active version, no data slots on chain, or nowhere to read pieces from: every
            // data slot of a new sector is left empty
            _ => (EMPTY_DATA_SLOT_VERSION, None),
        };
        Ok(DataSlotsContext {
            history_slots: self.history_slots,
            version,
            at: Some(info.at),
            data_segment_count,
            live_set,
            pieces_dir: self.pieces_dir.clone(),
            node_client: Some(Arc::clone(&self.node_client)),
            segments: AsyncMutex::default(),
        })
    }

    /// Whether data slot `piece_offset` of `sector_id`, filled at `version`, no longer counts at
    /// the context's block: its version's list is unknown, or the segment it targets no longer
    /// counts for solutions (AIP-3 Section 6). Errors are RPC failures; do not refill on them.
    pub async fn is_slot_dead(
        &self,
        context: &DataSlotsContext,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> anyhow::Result<bool> {
        let Some(live_set) = self
            .live_set(version, context.at, context.data_segment_count)
            .await?
        else {
            return Ok(true);
        };
        let Some((_target, segment)) = live_set.target(sector_id, piece_offset) else {
            return Ok(true);
        };
        let status = context
            .try_data_segment(segment)
            .await?
            .map(|state| state.status);
        self.state.write().segment_statuses.insert(segment, status);
        Ok(!status.is_some_and(DataSegmentStatus::counts_for_solutions))
    }

    async fn info(&self) -> anyhow::Result<DataSlotsInfo> {
        let info = self.node_client.data_slots_info(None).await?;
        if info.history_slots != self.history_slots
            || info.max_pieces_in_sector != self.max_pieces_in_sector
        {
            return Err(anyhow::anyhow!(
                "Data slot split changed on chain (H {} -> {}, M {} -> {}), restart the farmer",
                self.history_slots,
                info.history_slots,
                self.max_pieces_in_sector,
                info.max_pieces_in_sector
            ));
        }
        Ok(info)
    }

    /// Number of data segments on chain as of the last accepted `subspace_dataSlotsInfo`
    fn data_segment_count(&self) -> u64 {
        self.state.read().data_segment_count
    }

    /// The number of data segments on chain of `info`, the reply the caller is processing, if
    /// below [`MAX_DATA_SEGMENT_COUNT`] (a larger one is logged and rejected); remembered as the
    /// last accepted count. Not latched: a later, smaller reply bounds later lists again.
    fn accept_data_segment_count(&self, info: &DataSlotsInfo) -> anyhow::Result<u64> {
        let data_segment_count = checked_data_segment_count(info.data_segment_count)
            .inspect_err(|error| warn!(%error, "PoC-2: data slots info rejected"))?;
        self.state.write().data_segment_count = data_segment_count;
        Ok(data_segment_count)
    }

    /// Make `info`'s active version current, fetching and checking its list if needed; lists are
    /// bounded by `data_segment_count`, the checked count of `info`
    async fn update_active(
        &self,
        info: &DataSlotsInfo,
        data_segment_count: u64,
    ) -> anyhow::Result<Option<Arc<LiveSet>>> {
        let active = match (
            info.active_live_set_version,
            info.active_live_set_len,
            info.active_live_set_root,
        ) {
            (Some(version), Some(len), Some(root)) => {
                let expected = LiveSetVersionInfo { version, root, len };
                // Lists in memory were checked against the chain when they were loaded or
                // fetched; check again against the active root (cheap), and fetch again if they
                // do not match
                let cached =
                    self.state
                        .read()
                        .live_sets
                        .get(&version)
                        .cloned()
                        .filter(|live_set| match live_set.check(&expected) {
                            Ok(()) => true,
                            Err(error) => {
                                warn!(%error, "PoC-2: cached live list replaced from the node");
                                false
                            }
                        });
                let live_set = match cached {
                    Some(live_set) => live_set,
                    None => {
                        let segments = self
                            .node_client
                            .live_set(version, Some(info.at))
                            .await?
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "Node has no live list for active version {version}"
                                )
                            })?;
                        Arc::new(LiveSet::new_checked(
                            &segments,
                            data_segment_count,
                            &expected,
                        )?)
                    }
                };
                Some(live_set)
            }
            (None, _, _) => None,
            _ => {
                return Err(anyhow::anyhow!(
                    "Active live-set version without length or root: {info:?}"
                ));
            }
        };

        let (previous, to_keep) = {
            let mut state = self.state.write();
            let mut to_keep = None;
            if let Some(live_set) = &active {
                let previous = state
                    .live_sets
                    .insert(live_set.version, Arc::clone(live_set));
                state.missing_versions.remove(&live_set.version);
                // New in memory (fetched now): keep it in every farm while the node still serves
                // it, replacing what a farm may hold under that version without having been
                // checked
                if previous.is_none_or(|previous| !Arc::ptr_eq(&previous, live_set)) {
                    to_keep = Some((Arc::clone(live_set), state.live_sets_dirs.clone()));
                }
            }
            let previous = state.active.as_ref().map(|live_set| live_set.version);
            state.active.clone_from(&active);
            state.ticket_range = info.ticket_range;
            (previous, to_keep)
        };

        // Once the version falls out of the node's kept window only its root is on chain, and
        // slots filled at it still need witnesses for as long as their segment counts
        if let Some((live_set, live_sets_dirs)) = to_keep {
            self.keep_live_set(live_set, live_sets_dirs, true).await;
        }

        let current = active.as_ref().map(|live_set| live_set.version);
        if previous != current {
            info!(
                previous = ?previous,
                current = ?current,
                len = ?active.as_ref().map(|live_set| live_set.len()),
                "PoC-2: active live-set version changed"
            );
            self.active_version.send_replace(current);
        }
        Ok(active)
    }

    /// List of `version`, checked against the root and length chain state holds for it at `at`
    /// and bounded by `data_segment_count` (the checked count of the caller's reply): from memory,
    /// else kept by a farm, else fetched from the node at `at`. `None` if the version is unknown
    /// on chain, or neither kept (usable now) nor served.
    async fn live_set(
        &self,
        version: u32,
        at: Option<BlockHash>,
        data_segment_count: u64,
    ) -> anyhow::Result<Option<Arc<LiveSet>>> {
        if let Some(live_set) = self.state.read().live_sets.get(&version) {
            return Ok(Some(Arc::clone(live_set)));
        }
        let Some(expected) = self.node_client.live_set_version_info(version, at).await? else {
            return Ok(None);
        };
        if expected.version != version {
            return Err(anyhow::anyhow!(
                "Node answered version {} for version {version}",
                expected.version
            ));
        }
        let live_sets_dirs = self.state.read().live_sets_dirs.clone();

        // Kept by a farm but not loaded yet (e.g. the chain could not be asked on start)
        let kept = {
            let expected = expected.clone();
            task::spawn_blocking(move || {
                load_kept_live_set(&live_sets_dirs, &expected, data_segment_count)
            })
            .await?
        };
        let (live_set, fetched) = match kept {
            Some(live_set) => (Arc::new(live_set), false),
            None => {
                let Some(segments) = self.node_client.live_set(version, at).await? else {
                    return Ok(None);
                };
                debug!(%version, len = %segments.len(), "PoC-2: fetched live list of an inactive version");
                (
                    Arc::new(LiveSet::new_checked(
                        &segments,
                        data_segment_count,
                        &expected,
                    )?),
                    true,
                )
            }
        };

        let (live_set, inserted, live_sets_dirs) = {
            let mut state = self.state.write();
            state.unchecked_kept.remove(&version);
            let inserted = !state.live_sets.contains_key(&version);
            let live_set = Arc::clone(state.live_sets.entry(version).or_insert(live_set));
            (live_set, inserted, state.live_sets_dirs.clone())
        };
        if fetched
            && inserted
            && self
                .keep_from()
                .is_some_and(|keep_from| version >= keep_from)
        {
            self.keep_live_set(Arc::clone(&live_set), live_sets_dirs, true)
                .await;
        }
        Ok(Some(live_set))
    }

    /// Write `live_set` to every directory of `live_sets_dirs` (replacing a file already there if
    /// `replace`), on the blocking thread pool. Failed writes are retried on the next refresh.
    async fn keep_live_set(
        &self,
        live_set: Arc<LiveSet>,
        live_sets_dirs: Vec<PathBuf>,
        replace: bool,
    ) {
        if live_sets_dirs.is_empty() {
            return;
        }
        let version = live_set.version;
        let failed = task::spawn_blocking({
            let live_sets_dirs = live_sets_dirs.clone();
            move || {
                live_sets_dirs
                    .into_iter()
                    .filter(|live_sets_dir| !write_kept_live_set(live_sets_dir, &live_set, replace))
                    .collect::<Vec<_>>()
            }
        })
        .await
        .unwrap_or_else(|error| {
            warn!(%error, %version, "PoC-2: live list write task failed");
            live_sets_dirs
        });
        if !failed.is_empty() {
            self.state.write().pending_writes.extend(
                failed
                    .into_iter()
                    .map(|live_sets_dir| (live_sets_dir, version)),
            );
        }
    }

    /// Retry the writes of kept lists that failed, for farms and versions still kept
    async fn retry_pending_writes(&self) {
        let pending = {
            let mut state = self.state.write();
            std::mem::take(&mut state.pending_writes)
                .into_iter()
                .filter(|(live_sets_dir, _version)| state.live_sets_dirs.contains(live_sets_dir))
                .filter_map(|(live_sets_dir, version)| {
                    Some((live_sets_dir, Arc::clone(state.live_sets.get(&version)?)))
                })
                .collect::<Vec<_>>()
        };
        for (live_sets_dir, live_set) in pending {
            self.keep_live_set(live_set, vec![live_sets_dir], true)
                .await;
        }
    }

    /// Try again to check against the chain (and load) the kept lists that could not be checked
    /// yet; a version stays to be checked while a farm still keeps a file for it
    async fn retry_unchecked_kept(&self, at: Option<BlockHash>, data_segment_count: u64) {
        let unchecked = std::mem::take(&mut self.state.write().unchecked_kept);
        let mut still_unchecked = Vec::new();
        for version in unchecked {
            match self.live_set(version, at, data_segment_count).await {
                Ok(Some(_live_set)) => {
                    debug!(%version, "PoC-2: kept live list checked against the chain");
                }
                Ok(None) => still_unchecked.push(version),
                Err(error) => {
                    debug!(%version, %error, "PoC-2: kept live list not checked yet, retrying later");
                    still_unchecked.push(version);
                }
            }
        }
        if still_unchecked.is_empty() {
            return;
        }
        // Not for files removed meanwhile (a mismatch, or pruned)
        let live_sets_dirs = self.state.read().live_sets_dirs.clone();
        let still_kept = task::spawn_blocking({
            let still_unchecked = still_unchecked.clone();
            move || {
                still_unchecked
                    .into_iter()
                    .filter(|&version| {
                        live_sets_dirs
                            .iter()
                            .any(|live_sets_dir| live_set_path(live_sets_dir, version).exists())
                    })
                    .collect::<Vec<_>>()
            }
        })
        .await
        .unwrap_or(still_unchecked);
        self.state.write().unchecked_kept.extend(still_kept);
    }

    /// Re-read the active version, fetch versions witnesses were asked for, check kept lists that
    /// could not be checked yet, retry failed writes of kept lists, and refresh the status of every data segment witnesses were asked for
    pub async fn refresh(&self) -> anyhow::Result<()> {
        let info = self.info().await?;
        let at = Some(info.at);
        let data_segment_count = self.accept_data_segment_count(&info)?;
        self.update_active(&info, data_segment_count).await?;

        let wanted_versions = std::mem::take(&mut self.state.write().wanted_versions);
        for version in wanted_versions {
            match self.live_set(version, at, data_segment_count).await {
                Ok(Some(_live_set)) => {
                    self.state.write().missing_versions.remove(&version);
                }
                Ok(None) => {
                    if self.state.write().missing_versions.insert(version) {
                        warn!(
                            %version,
                            "PoC-2: live list of a version stored in the plot is neither kept by a \
                            farm nor served by the node, its data slots get no witness until \
                            refilled"
                        );
                    }
                }
                Err(error) => {
                    warn!(%version, %error, "PoC-2: failed to get live list, retrying later");
                    self.state.write().wanted_versions.insert(version);
                }
            }
        }

        self.retry_unchecked_kept(at, data_segment_count).await;
        self.retry_pending_writes().await;

        let segments = {
            let mut state = self.state.write();
            let wanted_segments = std::mem::take(&mut state.wanted_segments);
            state
                .segment_statuses
                .keys()
                .copied()
                .chain(wanted_segments)
                .collect::<HashSet<_>>()
        };
        let mut segment_statuses = HashMap::with_capacity(segments.len());
        for segment in segments {
            let status = self
                .node_client
                .data_segment(segment, at)
                .await?
                .map(|state| state.status);
            segment_statuses.insert(segment, status);
        }
        self.state.write().segment_statuses.extend(segment_statuses);

        Ok(())
    }

    /// Oldest version that is never pruned from farms: the version before the active one, as on
    /// the node (slots may still be filled at it by a run pinned before the version changed).
    /// `None` while no version is active: nothing is pruned.
    pub fn keep_from(&self) -> Option<u32> {
        self.state
            .read()
            .active
            .as_ref()
            .map(|active| active.version.saturating_sub(1))
    }

    /// Keep live lists in the farm at `farm_dir` (`<farm_dir>/poc2-live-sets`): remove stray
    /// temporary files, load the lists kept there, each checked against the root and length chain
    /// state holds for its version (only a file that does not decode or that the chain's known
    /// root and length disagree with is removed; one that cannot be checked now, e.g. of a version
    /// the node does not know yet, or that cannot be read, is left on disk, not used, and checked
    /// again on refresh or when first used), write the lists of the versions from the one before
    /// the active one up, and
    /// from now on write every newly active version's list there too.
    pub async fn add_farm_directory(&self, farm_dir: &Path) -> anyhow::Result<()> {
        let live_sets_dir = farm_dir.join(LIVE_SETS_DIR);
        let kept_versions = {
            let live_sets_dir = live_sets_dir.clone();
            task::spawn_blocking(move || prepare_live_sets_dir(&live_sets_dir)).await??
        };

        let data_segment_count = self.data_segment_count();
        let mut rejected = Vec::new();
        for version in kept_versions {
            let path = live_set_path(&live_sets_dir, version);
            // Roots and lengths are never pruned on chain, so a version the node does not know is
            // one it has not synced yet (or a node that is resyncing), not a wrong file: the file
            // is left on disk, not used, and checked again on refresh
            let expected = match self.node_client.live_set_version_info(version, None).await {
                Ok(Some(expected)) if expected.version == version => expected,
                Ok(Some(expected)) => {
                    warn!(
                        path = %path.display(),
                        answered = %expected.version,
                        "PoC-2: node answered another version, kept live list checked later"
                    );
                    self.state.write().unchecked_kept.insert(version);
                    continue;
                }
                Ok(None) => {
                    warn!(
                        path = %path.display(),
                        "PoC-2: kept live list of a version the node does not know (yet), checked \
                        later"
                    );
                    self.state.write().unchecked_kept.insert(version);
                    continue;
                }
                Err(error) => {
                    warn!(
                        path = %path.display(),
                        %error,
                        "PoC-2: kept live list not checked against the chain now, checked later"
                    );
                    self.state.write().unchecked_kept.insert(version);
                    continue;
                }
            };
            let result = {
                let path = path.clone();
                task::spawn_blocking(move || LiveSet::read(&path, &expected, data_segment_count))
                    .await?
            };
            match result {
                Ok(live_set) => {
                    debug!(%version, len = %live_set.len(), "PoC-2: loaded kept live list");
                    let mut state = self.state.write();
                    state.missing_versions.remove(&version);
                    // Lists that match the same root and length are the same set: whichever was
                    // loaded first is used
                    state
                        .live_sets
                        .entry(version)
                        .or_insert_with(|| Arc::new(live_set));
                }
                Err(error) if error.is_mismatch() => {
                    // Written again below if another farm or the node gave a checked list
                    warn!(
                        path = %path.display(),
                        %error,
                        "PoC-2: kept live list rejected and removed"
                    );
                    remove_kept_live_set(path).await;
                    rejected.push(version);
                }
                Err(error) => {
                    warn!(
                        path = %path.display(),
                        %error,
                        "PoC-2: kept live list not usable now, checked later"
                    );
                    self.state.write().unchecked_kept.insert(version);
                }
            }
        }

        let keep_from = self.keep_from();
        let to_write = {
            let mut state = self.state.write();
            let to_write = state
                .live_sets
                .iter()
                .filter(|&(version, _live_set)| {
                    rejected.contains(version)
                        || keep_from.is_some_and(|keep_from| *version >= keep_from)
                })
                .map(|(_version, live_set)| Arc::clone(live_set))
                .collect::<Vec<_>>();
            if !state.live_sets_dirs.contains(&live_sets_dir) {
                state.live_sets_dirs.push(live_sets_dir.clone());
            }
            to_write
        };

        for live_set in to_write {
            self.keep_live_set(live_set, vec![live_sets_dir.clone()], false)
                .await;
        }
        Ok(())
    }

    /// Remove from the farm at `farm_dir` the kept lists of versions none of its data slots use
    /// any more (`versions_in_use`: every version stored in its data slots, of every sector),
    /// except versions from `keep_from` up ([`Self::keep_from`], taken when `versions_in_use` was
    /// known to be complete). Lists no farm keeps any more are dropped from memory too.
    ///
    /// Blocking: reads and removes files; call it without holding async locks.
    pub fn prune_live_sets(&self, farm_dir: &Path, keep_from: u32, versions_in_use: &HashSet<u32>) {
        let live_sets_dir = farm_dir.join(LIVE_SETS_DIR);
        let entries = match fs::read_dir(&live_sets_dir) {
            Ok(entries) => entries,
            Err(error) => {
                warn!(dir = %live_sets_dir.display(), %error, "PoC-2: failed to read kept live lists");
                return;
            }
        };
        let mut pruned = Vec::new();
        for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
            let Some(version) = kept_version(&path) else {
                continue;
            };
            if version >= keep_from || versions_in_use.contains(&version) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => pruned.push(version),
                Err(error) => {
                    warn!(path = %path.display(), %error, "PoC-2: failed to remove kept live list");
                }
            }
        }
        if pruned.is_empty() {
            return;
        }
        info!(?pruned, dir = %live_sets_dir.display(), "PoC-2: pruned kept live lists no data slot uses");

        let mut state = self.state.write();
        let live_sets_dirs = state.live_sets_dirs.clone();
        for version in pruned {
            state
                .pending_writes
                .remove(&(live_sets_dir.clone(), version));
            let kept_elsewhere = live_sets_dirs
                .iter()
                .any(|dir| live_set_path(dir, version).exists());
            if !kept_elsewhere {
                state.live_sets.remove(&version);
            }
        }
    }

    async fn refresher(data_slots: Weak<Self>) {
        loop {
            tokio::time::sleep(DATA_SLOTS_REFRESH_INTERVAL).await;
            let Some(data_slots) = data_slots.upgrade() else {
                return;
            };
            if let Err(error) = data_slots.refresh().await {
                warn!(%error, "PoC-2: failed to refresh data slots");
            }
        }
    }
}

/// Version of a kept list file (`<version>.bin`), `None` for other files
fn kept_version(path: &Path) -> Option<u32> {
    if path.extension()? != "bin" {
        return None;
    }
    path.file_stem()?.to_str()?.parse().ok()
}

/// Create `live_sets_dir` if needed, remove stray temporary files left by an interrupted write, and
/// return the versions of the lists kept there.
///
/// Blocking: reads and removes files.
fn prepare_live_sets_dir(live_sets_dir: &Path) -> io::Result<Vec<u32>> {
    fs::create_dir_all(live_sets_dir)?;
    let mut versions = Vec::new();
    for entry in fs::read_dir(live_sets_dir)? {
        let path = entry?.path();
        let is_temp = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(TEMP_FILE_MARKER));
        if is_temp {
            match fs::remove_file(&path) {
                Ok(()) => debug!(path = %path.display(), "PoC-2: removed stray temporary file"),
                Err(error) => {
                    warn!(path = %path.display(), %error, "PoC-2: failed to remove temporary file");
                }
            }
        } else if let Some(version) = kept_version(&path) {
            versions.push(version);
        }
    }
    versions.sort_unstable();
    Ok(versions)
}

/// The list of `expected.version` kept in one of `live_sets_dirs` that matches the chain
/// (`expected`); kept files the chain disagrees with ([`KeptListError::Mismatch`]) are removed,
/// files that cannot be read or checked now are left on disk.
///
/// Blocking: reads and removes files.
fn load_kept_live_set(
    live_sets_dirs: &[PathBuf],
    expected: &LiveSetVersionInfo,
    data_segment_count: u64,
) -> Option<LiveSet> {
    for live_sets_dir in live_sets_dirs {
        let path = live_set_path(live_sets_dir, expected.version);
        if !path.exists() {
            continue;
        }
        match LiveSet::read(&path, expected, data_segment_count) {
            Ok(live_set) => {
                debug!(path = %path.display(), "PoC-2: loaded kept live list");
                return Some(live_set);
            }
            Err(error) if error.is_mismatch() => {
                warn!(path = %path.display(), %error, "PoC-2: kept live list rejected and removed");
                if let Err(error) = fs::remove_file(&path) {
                    warn!(path = %path.display(), %error, "PoC-2: failed to remove kept live list");
                }
            }
            Err(error) => {
                warn!(path = %path.display(), %error, "PoC-2: kept live list not usable now, left on disk");
            }
        }
    }
    None
}

/// Remove a kept list file, on the blocking thread pool; failures are logged
async fn remove_kept_live_set(path: PathBuf) {
    let result = task::spawn_blocking({
        let path = path.clone();
        move || fs::remove_file(path)
    })
    .await
    .unwrap_or_else(|error| Err(io::Error::other(error)));
    if let Err(error) = result {
        warn!(path = %path.display(), %error, "PoC-2: failed to remove kept live list");
    }
}

/// Write `live_set` to `live_sets_dir` unless it is already there (or replacing it); `false` if
/// the write failed (logged).
///
/// Blocking: writes the file.
fn write_kept_live_set(live_sets_dir: &Path, live_set: &LiveSet, replace: bool) -> bool {
    let path = live_set_path(live_sets_dir, live_set.version);
    if !replace && path.exists() {
        return true;
    }
    match live_set.write(&path) {
        Ok(()) => {
            debug!(path = %path.display(), len = %live_set.len(), "PoC-2: kept live list");
            true
        }
        Err(error) => {
            warn!(path = %path.display(), %error, "PoC-2: failed to keep live list, retrying later");
            false
        }
    }
}

impl DataSlotWitnessProvider for DataSlots {
    fn data_slot_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness> {
        let state = self.state.read();
        let Some(live_set) = state.live_sets.get(&version).cloned() else {
            drop(state);
            debug!(%version, %piece_offset, "PoC-2: live list of slot's version not known yet");
            self.state.write().wanted_versions.insert(version);
            return None;
        };
        let witness = live_set.witness(sector_id, piece_offset)?;
        let counts = match state.segment_statuses.get(&witness.data_segment) {
            Some(&status) => status.is_some_and(DataSegmentStatus::counts_for_solutions),
            None => {
                // Not checked yet: a segment in the active list counted when that version was
                // formed. Ask the next refresh for its status.
                let counts = state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.contains(witness.data_segment));
                drop(state);
                self.state
                    .write()
                    .wanted_segments
                    .insert(witness.data_segment);
                counts
            }
        };
        if !counts {
            debug!(
                %version,
                %piece_offset,
                data_segment = %witness.data_segment.0,
                "PoC-2: data segment no longer counts, no witness"
            );
        }
        counts.then_some(witness)
    }
}

/// PoC-2: data slots for one plotting or refill run, pinned to one block; the
/// [`DataPieceSource`] of that run
pub struct DataSlotsContext {
    history_slots: u16,
    version: u32,
    at: Option<BlockHash>,
    /// Checked number of data segments on chain at `at`: bounds lists read for this run
    data_segment_count: u64,
    live_set: Option<Arc<LiveSet>>,
    pieces_dir: Option<PathBuf>,
    node_client: Option<Arc<dyn NodeClient>>,
    /// Data segment states read at `at`
    segments: AsyncMutex<HashMap<DataSegmentIndex, Option<DataSegmentState>>>,
}

impl fmt::Debug for DataSlotsContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataSlotsContext")
            .field("history_slots", &self.history_slots)
            .field("version", &self.version)
            .field("at", &self.at)
            .field("data_segment_count", &self.data_segment_count)
            .field("live_set", &self.live_set)
            .field("pieces_dir", &self.pieces_dir)
            .finish_non_exhaustive()
    }
}

impl DataSlotsContext {
    /// No data slots: `H = max_pieces_in_sector`, as before PoC-2
    pub fn without_data_slots(max_pieces_in_sector: u16) -> Self {
        Self {
            history_slots: max_pieces_in_sector,
            version: EMPTY_DATA_SLOT_VERSION,
            at: None,
            data_segment_count: 0,
            live_set: None,
            pieces_dir: None,
            node_client: None,
            segments: AsyncMutex::default(),
        }
    }

    /// `H`
    pub fn history_slots(&self) -> u16 {
        self.history_slots
    }

    /// Version new data slots are filled at, or `EMPTY_DATA_SLOT_VERSION` (no active version, no
    /// pieces directory, or no data slots)
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Whether data slots can be filled in this run
    pub fn can_fill(&self) -> bool {
        is_fill_version(self.version)
    }

    /// Options for `download_sector_with_data_slots` / `plot_sector_with_data_slots`
    pub fn options(&self) -> DataSlotsOptions<'_, Self> {
        DataSlotsOptions {
            history_slots: self.history_slots,
            version: self.version,
            data_piece_source: self,
        }
    }

    /// State of `segment` at the context's block, cached for the run
    async fn try_data_segment(
        &self,
        segment: DataSegmentIndex,
    ) -> anyhow::Result<Option<DataSegmentState>> {
        if let Some(state) = self.segments.lock().await.get(&segment) {
            return Ok(state.clone());
        }
        let Some(node_client) = &self.node_client else {
            return Ok(None);
        };
        let state = node_client.data_segment(segment, self.at).await?;
        self.segments.lock().await.insert(segment, state.clone());
        Ok(state)
    }
}

/// Read one data piece file; `None` if it is missing, unreadable or not one piece (logged).
///
/// Blocking: reads the file.
fn read_piece(path: &Path) -> Option<Piece> {
    match fs::read(path) {
        Ok(bytes) => match Piece::try_from(bytes) {
            Ok(piece) => Some(piece),
            Err(_) => {
                warn!(path = %path.display(), "PoC-2: data piece file is not one piece");
                None
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            debug!(path = %path.display(), "PoC-2: no data piece file, slot left empty");
            None
        }
        Err(error) => {
            warn!(path = %path.display(), %error, "PoC-2: failed to read data piece file");
            None
        }
    }
}

impl DataPieceSource for DataSlotsContext {
    async fn data_piece(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataPiece> {
        // Only the version this run was pinned to; targets at another version are not known here
        if version != self.version {
            return None;
        }
        let live_set = self.live_set.as_ref()?;
        let pieces_dir = self.pieces_dir.as_ref()?;
        // Target from the locally built, root-checked list, never from the piece's source
        let (target, segment) = live_set.target(sector_id, piece_offset)?;
        let state = match self.try_data_segment(segment).await {
            Ok(state) => state?,
            Err(error) => {
                warn!(%error, data_segment = %segment.0, "PoC-2: failed to get data segment");
                return None;
            }
        };
        if !state.status.counts_for_solutions() {
            debug!(
                data_segment = %segment.0,
                status = ?state.status,
                "PoC-2: data segment does not count, slot left empty"
            );
            return None;
        }
        // On the blocking thread pool: callers run on the async executor
        let path = data_piece_path(pieces_dir, segment, target.position);
        let piece = match task::spawn_blocking(move || read_piece(&path)).await {
            Ok(piece) => piece?,
            Err(error) => {
                warn!(%error, data_segment = %segment.0, "PoC-2: data piece read task failed");
                return None;
            }
        };
        Some(DataPiece {
            piece,
            segment_commitment: state.commitment,
            position: target.position,
        })
    }

    fn invalid_data_piece(&self, sector_id: &SectorId, piece_offset: PieceOffset, version: u32) {
        if let Some((target, segment)) = self
            .live_set
            .as_ref()
            .and_then(|live_set| live_set.target(sector_id, piece_offset))
        {
            warn!(
                %piece_offset,
                %version,
                data_segment = %segment.0,
                position = %target.position,
                "PoC-2: data piece file does not match the data segment commitment"
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
