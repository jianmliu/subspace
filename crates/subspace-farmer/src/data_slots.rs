//! PoC-2 (AIP-3 Sections 5-7, AIP-6 Section 5.6): the farmer side of data slots, on top of
//! `subspace_farmer_components::data_slots`.
//!
//! [`DataSlots`] is shared by the plotters, the farms and the refill pass of one farmer process. It
//! learns `H`, `M` and the active live-set version from the node (`subspace_dataSlotsInfo`),
//! fetches each version's live list once (`subspace_liveSet`) and builds its [`LiveSetTree`]
//! locally. The active version's list is checked against the root the node reports for it, so the
//! farmer never takes the target of a slot on trust: targets always come from
//! [`derive_data_slot`] over a list whose root it checked, and commitments and statuses of data
//! segments come from chain state (`subspace_dataSegment`).
//!
//! Per plotting or refill run, [`DataSlots::context`] pins one block (`at`) and the active version:
//! [`DataSlotsContext`] is the [`DataPieceSource`] for that run. Pieces are read from a local
//! directory (`--poc2-data-pieces-dir`) laid out as `<dir>/data-segment-<index>/piece-<position>.bin`
//! (raw bytes of one [`Piece`]); the file only supplies bytes, the segment commitment and position
//! the piece is checked against come from chain state.
//!
//! [`DataSlots`] is also the [`DataSlotWitnessProvider`] used when proving: the witness of a data
//! slot comes from the local tree of the slot's stored version, and is withheld once the segment
//! no longer counts for solutions.
//!
//! The node keeps the trees of the active version, the one before it and newer ones only (AIP-3
//! Section 4a); older versions keep just their root and length on chain, so their lists are no
//! longer served while slots filled at them still count. Each farm therefore keeps the list of
//! every version it may have filled slots at, written when this process sees the version active
//! and its list checked against the root: `<farm>/poc2-live-sets/<version>.bin`
//! ([`PersistedLiveSet`], SCALE). Lists are kept rather than per-slot proofs: one list serves the
//! targets (refill) and the witnesses of every slot at its version, and at 541,000 live segments
//! it is about 4.3 MB, whereas a proof is about 0.5 KB per slot (over 200 MB for 500,000 data
//! slots). Kept lists are loaded on start, checked against the root and length recorded with
//! them, and pruned by the refill pass once no data slot of the farm uses them.

use crate::node_client::NodeClient;
use async_lock::Mutex as AsyncMutex;
use parity_scale_codec::{Decode, Encode};
use parking_lot::RwLock;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use std::{fmt, fs, io};
use subspace_core_primitives::BlockHash;
use subspace_core_primitives::data_slots::{DataSlotTarget, LiveSetTree, derive_data_slot};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::DataSlotWitness;
use subspace_farmer_components::data_slots::{
    DataPiece, DataPieceSource, DataSlotWitnessProvider, DataSlotsOptions, EMPTY_DATA_SLOT_VERSION,
    is_fill_version,
};
use subspace_rpc_primitives::{DataSegmentState, DataSlotsInfo};
use tokio::sync::watch;
use tracing::{debug, info, warn};

/// How often [`DataSlots`] re-reads the active version and the status of the data segments
/// witnesses were asked for
pub const DATA_SLOTS_REFRESH_INTERVAL: Duration = Duration::from_secs(6);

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

/// A live list as kept on disk: the list, and the length and root chain state reported for the
/// version when the list was checked (while the version was active). Checked again on load.
#[derive(Debug, Encode, Decode)]
pub struct PersistedLiveSet {
    /// Live-set version
    pub version: u32,
    /// Length chain state reported for the version
    pub len: u64,
    /// Root chain state reported for the version
    pub root: Blake3Hash,
    /// Live segments in increasing order
    pub segments: Vec<DataSegmentIndex>,
}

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
    /// Build the tree of `segments`, the live list of `version`
    pub fn new(version: u32, segments: &[DataSegmentIndex]) -> Self {
        let tree = LiveSetTree::new(segments);
        let root = tree.root();
        Self {
            version,
            tree,
            root,
        }
    }

    /// [`Self::new`], checked against the length and root chain state reports for `version`.
    /// A list that does not match is rejected: the farmer never derives targets from it.
    pub fn new_checked(
        version: u32,
        segments: &[DataSegmentIndex],
        expected_len: u64,
        expected_root: &Blake3Hash,
    ) -> anyhow::Result<Self> {
        let live_set = Self::new(version, segments);
        live_set.check(expected_len, expected_root)?;
        Ok(live_set)
    }

    fn check(&self, expected_len: u64, expected_root: &Blake3Hash) -> anyhow::Result<()> {
        if self.len() != expected_len {
            return Err(anyhow::anyhow!(
                "Live list of version {} has {} segments, chain says {expected_len}",
                self.version,
                self.len()
            ));
        }
        if &self.root != expected_root {
            return Err(anyhow::anyhow!(
                "Live list of version {} does not match the live-set root on chain",
                self.version
            ));
        }
        Ok(())
    }

    /// Read the list of `version` kept at `path` and check it against the length and root
    /// recorded with it. A file that does not decode, names another version or does not match
    /// its root and length is rejected.
    pub fn read(path: &Path, version: u32) -> anyhow::Result<Self> {
        let bytes = fs::read(path)?;
        let persisted = PersistedLiveSet::decode(&mut bytes.as_slice())
            .map_err(|error| anyhow::anyhow!("Failed to decode {}: {error}", path.display()))?;
        if persisted.version != version {
            return Err(anyhow::anyhow!(
                "{} holds version {} instead of {version}",
                path.display(),
                persisted.version
            ));
        }
        Self::new_checked(version, &persisted.segments, persisted.len, &persisted.root)
    }

    /// Write the list to `path` (through a temporary file and a rename, so a crash never leaves
    /// a partial file under the final name)
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let persisted = PersistedLiveSet {
            version: self.version,
            len: self.len(),
            root: self.root,
            segments: self.tree.segments().to_vec(),
        };
        let tmp = path.with_extension("bin.tmp");
        fs::write(&tmp, persisted.encode())?;
        fs::rename(&tmp, path)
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
    /// Active version's list, checked against its root
    active: Option<Arc<LiveSet>>,
    /// Lists of every version seen so far or loaded from a farm (a version's list never
    /// changes)
    live_sets: HashMap<u32, Arc<LiveSet>>,
    /// Versions in `live_sets` whose list was checked against a root: seen active by this
    /// process, or loaded from a farm's kept lists. Only these are written to farms.
    checked: HashSet<u32>,
    /// `<farm>/poc2-live-sets` of every farm, where checked lists are kept (see
    /// [`DataSlots::add_farm_directory`])
    live_sets_dirs: Vec<PathBuf>,
    /// Versions slots were filled at that are neither kept nor served by the node, logged once
    missing_versions: HashSet<u32>,
    /// Whether data segments count for solutions, as of the last refresh
    segment_counts: HashMap<DataSegmentIndex, bool>,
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
        });
        data_slots.update_active(&info).await?;

        info!(
            max_pieces_in_sector = %info.max_pieces_in_sector,
            history_slots = %info.history_slots,
            active_live_set_version = ?info.active_live_set_version,
            active_live_set_len = ?info.active_live_set_len,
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

    /// Active version's list, if any
    pub fn active_live_set(&self) -> Option<Arc<LiveSet>> {
        self.state.read().active.clone()
    }

    /// Data-slot context for one plotting or refill run: one `subspace_dataSlotsInfo` call pins
    /// the block and the active version for everything the run reads.
    pub async fn context(&self) -> anyhow::Result<DataSlotsContext> {
        let info = self.info().await?;
        let active = self.update_active(&info).await?;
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
        let Some(live_set) = self.live_set(version, context.at).await? else {
            return Ok(true);
        };
        let Some((_target, segment)) = live_set.target(sector_id, piece_offset) else {
            return Ok(true);
        };
        let counts = context
            .try_data_segment(segment)
            .await?
            .is_some_and(|state| state.status.counts_for_solutions());
        self.state.write().segment_counts.insert(segment, counts);
        Ok(!counts)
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

    /// Make `info`'s active version current, fetching and checking its list if needed
    async fn update_active(&self, info: &DataSlotsInfo) -> anyhow::Result<Option<Arc<LiveSet>>> {
        let mut replaced = false;
        let active = match (
            info.active_live_set_version,
            info.active_live_set_len,
            info.active_live_set_root,
        ) {
            (Some(version), Some(len), Some(root)) => {
                // Cached lists may have been fetched while not active (unchecked) or kept by a farm
                // for another chain: check now, and fetch again if they do not match
                let cached =
                    self.state
                        .read()
                        .live_sets
                        .get(&version)
                        .cloned()
                        .filter(|live_set| match live_set.check(len, &root) {
                            Ok(()) => true,
                            Err(error) => {
                                warn!(%error, "PoC-2: cached live list replaced from the node");
                                replaced = true;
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
                        Arc::new(LiveSet::new_checked(version, &segments, len, &root)?)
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

        let mut state = self.state.write();
        let mut newly_checked = None;
        if let Some(live_set) = &active {
            state
                .live_sets
                .insert(live_set.version, Arc::clone(live_set));
            state.missing_versions.remove(&live_set.version);
            if state.checked.insert(live_set.version) || replaced {
                newly_checked = Some((Arc::clone(live_set), state.live_sets_dirs.clone()));
            }
        }
        let previous = state.active.as_ref().map(|live_set| live_set.version);
        state.active.clone_from(&active);
        drop(state);

        // Keep the list in every farm while the node still serves it: once the version falls out
        // of the node's kept window only its root is on chain, and slots filled at it still need
        // witnesses for as long as their segment counts
        if let Some((live_set, live_sets_dirs)) = newly_checked {
            for live_sets_dir in &live_sets_dirs {
                keep_live_set(live_sets_dir, &live_set, replaced);
            }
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

    /// List of `version`: seen active by this process, kept by a farm, or else fetched at `at`.
    /// Lists fetched for a version other than the active one cannot be checked against a root
    /// (the node reports only the active root), so they are used but never kept in farms.
    async fn live_set(
        &self,
        version: u32,
        at: Option<BlockHash>,
    ) -> anyhow::Result<Option<Arc<LiveSet>>> {
        if let Some(live_set) = self.state.read().live_sets.get(&version) {
            return Ok(Some(Arc::clone(live_set)));
        }
        let Some(segments) = self.node_client.live_set(version, at).await? else {
            return Ok(None);
        };
        debug!(%version, len = %segments.len(), "PoC-2: fetched live list of an inactive version");
        let live_set = Arc::new(LiveSet::new(version, &segments));
        Ok(Some(Arc::clone(
            self.state
                .write()
                .live_sets
                .entry(version)
                .or_insert(live_set),
        )))
    }

    /// Re-read the active version, fetch versions witnesses were asked for, and refresh the status
    /// of every data segment witnesses were asked for
    pub async fn refresh(&self) -> anyhow::Result<()> {
        let info = self.info().await?;
        let at = Some(info.at);
        self.update_active(&info).await?;

        let wanted_versions = std::mem::take(&mut self.state.write().wanted_versions);
        for version in wanted_versions {
            if self.live_set(version, at).await?.is_some() {
                self.state.write().missing_versions.remove(&version);
            } else if self.state.write().missing_versions.insert(version) {
                warn!(
                    %version,
                    "PoC-2: live list of a version stored in the plot is neither kept by a farm \
                    nor served by the node, its data slots get no witness until refilled"
                );
            }
        }

        let segments = {
            let mut state = self.state.write();
            let wanted_segments = std::mem::take(&mut state.wanted_segments);
            state
                .segment_counts
                .keys()
                .copied()
                .chain(wanted_segments)
                .collect::<HashSet<_>>()
        };
        let mut segment_counts = HashMap::with_capacity(segments.len());
        for segment in segments {
            let counts = self
                .node_client
                .data_segment(segment, at)
                .await?
                .is_some_and(|state| state.status.counts_for_solutions());
            segment_counts.insert(segment, counts);
        }
        self.state.write().segment_counts.extend(segment_counts);

        Ok(())
    }

    /// Oldest version that is never pruned from farms: the version before the active one, as on
    /// the node (slots may still be filled at it by a run pinned before the version changed).
    /// `None` while no version is active: nothing is pruned.
    fn keep_from(&self) -> Option<u32> {
        self.state
            .read()
            .active
            .as_ref()
            .map(|active| active.version.saturating_sub(1))
    }

    /// Keep live lists in the farm at `farm_dir` (`<farm_dir>/poc2-live-sets`): load the lists
    /// kept there (each checked against the root and length recorded with it; files that fail are
    /// skipped with a warning), write the checked lists of the versions from the one before the
    /// active one up, and from now on write every newly active version's list there too.
    ///
    /// Blocking: reads and writes files.
    pub fn add_farm_directory(&self, farm_dir: &Path) -> anyhow::Result<()> {
        let live_sets_dir = farm_dir.join(LIVE_SETS_DIR);
        fs::create_dir_all(&live_sets_dir)?;

        let mut loaded = Vec::new();
        for entry in fs::read_dir(&live_sets_dir)? {
            let path = entry?.path();
            let Some(version) = kept_version(&path) else {
                continue;
            };
            let result = LiveSet::read(&path, version).and_then(|live_set| {
                // Two farms keeping different lists for one version: keep the first one loaded
                // (both were checked against the root seen when they were written)
                let state = self.state.read();
                let conflicts = state.checked.contains(&version)
                    && state
                        .live_sets
                        .get(&version)
                        .is_some_and(|known| known.root() != live_set.root());
                if conflicts {
                    Err(anyhow::anyhow!(
                        "another farm keeps a different list for it"
                    ))
                } else {
                    Ok(live_set)
                }
            });
            match result {
                Ok(live_set) => loaded.push(Arc::new(live_set)),
                Err(error) => {
                    // Rewritten from the node if the version is still kept there and active
                    warn!(
                        path = %path.display(),
                        %error,
                        "PoC-2: kept live list rejected and removed"
                    );
                    if let Err(error) = fs::remove_file(&path) {
                        warn!(path = %path.display(), %error, "PoC-2: failed to remove kept live list");
                    }
                }
            }
        }

        let keep_from = self.keep_from();
        let mut state = self.state.write();
        for live_set in loaded {
            debug!(version = %live_set.version, len = %live_set.len(), "PoC-2: loaded kept live list");
            state.missing_versions.remove(&live_set.version);
            if state.checked.insert(live_set.version) {
                // A list fetched unchecked from the node is replaced by the checked one
                state.live_sets.insert(live_set.version, live_set);
            }
        }
        let to_write = state
            .checked
            .iter()
            .filter(|&&version| keep_from.is_some_and(|keep_from| version >= keep_from))
            .filter_map(|version| state.live_sets.get(version).cloned())
            .collect::<Vec<_>>();
        if !state.live_sets_dirs.contains(&live_sets_dir) {
            state.live_sets_dirs.push(live_sets_dir.clone());
        }
        drop(state);

        for live_set in to_write {
            keep_live_set(&live_sets_dir, &live_set, false);
        }
        Ok(())
    }

    /// Remove from the farm at `farm_dir` the kept lists of versions none of its data slots use
    /// any more (`versions_in_use`: every version stored in its data slots), except the active
    /// version, the one before it and newer ones. Lists no farm keeps any more are dropped from
    /// memory too.
    ///
    /// Blocking: reads and removes files.
    pub fn prune_live_sets(&self, farm_dir: &Path, versions_in_use: &HashSet<u32>) {
        let Some(keep_from) = self.keep_from() else {
            return;
        };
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
            let kept_elsewhere = live_sets_dirs
                .iter()
                .any(|dir| live_set_path(dir, version).exists());
            if !kept_elsewhere {
                state.live_sets.remove(&version);
                state.checked.remove(&version);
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

/// Write `live_set` to `live_sets_dir` unless it is already there (or replacing it); failures are
/// logged
fn keep_live_set(live_sets_dir: &Path, live_set: &LiveSet, replace: bool) {
    let path = live_set_path(live_sets_dir, live_set.version);
    if !replace && path.exists() {
        return;
    }
    match live_set.write(&path) {
        Ok(()) => {
            debug!(path = %path.display(), len = %live_set.len(), "PoC-2: kept live list");
        }
        Err(error) => {
            warn!(path = %path.display(), %error, "PoC-2: failed to keep live list");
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
        let counts = match state.segment_counts.get(&witness.data_segment) {
            Some(&counts) => counts,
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

    fn read_piece(&self, path: &Path) -> Option<Piece> {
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
        let piece = self.read_piece(&data_piece_path(pieces_dir, segment, target.position))?;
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
mod tests;
