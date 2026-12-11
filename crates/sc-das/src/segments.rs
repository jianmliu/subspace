//! The mock chain feed (steps 1–4 of PoC-4 use no chain) and the per-node manifest cache.

use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_das::custody::Era;
use subspace_das::{CheckedManifest, DasSetup, DataIndex, ManifestError, SegmentManifest};

/// A data segment that has become `Pending`, as the chain announces it: its index, the
/// commitments from its header (`segment_root` and `y_digest`), and its segment manifest (the
/// 256 record roots and `y_1, y_2`, 16 KiB; AIP-6 Section 2), which the DSN would serve.
#[derive(Debug, Clone)]
pub struct SegmentAnnouncement {
    /// Data segment index
    pub data_index: DataIndex,
    /// Segment root from the data segment header
    pub segment_root: Blake3Hash,
    /// `y_digest` from the data segment header
    pub y_digest: Blake3Hash,
    /// The segment manifest
    pub manifest: Arc<SegmentManifest>,
}

/// Era parameters that the runtime would provide: the era number and `S_e`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EraParams {
    /// Era
    pub era: Era,
    /// `S_e`, a power of two
    pub strata: u64,
}

impl Default for EraParams {
    fn default() -> Self {
        Self { era: 0, strata: 1 }
    }
}

#[derive(Debug, Default)]
struct FeedInner {
    era: EraParams,
    segments: BTreeMap<DataIndex, SegmentAnnouncement>,
    /// Segments whose blob a block marked `Live` (`mark_live`), and when this feed saw it
    live: BTreeMap<DataIndex, Instant>,
}

/// The `PendingFeed` of the design (Section 3), a mock shared by all nodes of a test network:
/// the current era parameters and the `Pending` segments.
#[derive(Debug, Default)]
pub struct PendingFeed {
    inner: RwLock<FeedInner>,
}

impl PendingFeed {
    /// A feed at the given era.
    pub fn new(era: EraParams) -> Self {
        Self {
            inner: RwLock::new(FeedInner {
                era,
                segments: BTreeMap::new(),
                live: BTreeMap::new(),
            }),
        }
    }

    /// Current era parameters.
    pub fn era(&self) -> EraParams {
        self.inner.read().era
    }

    /// Move to another era.
    pub fn set_era(&self, era: EraParams) {
        self.inner.write().era = era;
    }

    /// Announce a `Pending` segment.
    pub fn announce(&self, segment: SegmentAnnouncement) {
        self.inner
            .write()
            .segments
            .insert(segment.data_index, segment);
    }

    /// The segment is no longer `Pending`.
    pub fn remove(&self, data_index: DataIndex) {
        let mut inner = self.inner.write();
        inner.segments.remove(&data_index);
        inner.live.remove(&data_index);
    }

    /// A block marks the segment's blob `Live` (`mark_live`, AIP-7 Section 4). The segment stays
    /// in the feed: nodes that have not found it available keep sampling it (the block is
    /// pending validity for them), and reconstructors use the mark as their trigger. A mark for a
    /// segment not in the feed is ignored.
    pub fn mark_live(&self, data_index: DataIndex) {
        let mut inner = self.inner.write();
        if inner.segments.contains_key(&data_index) {
            inner.live.entry(data_index).or_insert_with(Instant::now);
        }
    }

    /// When the segment was marked `Live`, if it was.
    pub fn live_since(&self, data_index: DataIndex) -> Option<Instant> {
        self.inner.read().live.get(&data_index).copied()
    }

    /// A pending segment.
    pub fn get(&self, data_index: DataIndex) -> Option<SegmentAnnouncement> {
        self.inner.read().segments.get(&data_index).cloned()
    }

    /// All pending segments.
    pub fn pending(&self) -> Vec<SegmentAnnouncement> {
        self.inner.read().segments.values().cloned().collect()
    }
}

/// A node's checked manifests: each segment's manifest is checked once against `segment_root`
/// and `y_digest` and kept, with what the record check needs precomputed.
pub struct ManifestCache {
    setup: Arc<DasSetup>,
    checked: Mutex<HashMap<DataIndex, Arc<CheckedManifest>>>,
}

impl ManifestCache {
    /// An empty cache.
    pub fn new(setup: Arc<DasSetup>) -> Self {
        Self {
            setup,
            checked: Mutex::default(),
        }
    }

    /// The checked manifest of a segment, checking it if not yet done; also returns the time
    /// spent checking (zero if cached).
    pub async fn get(
        &self,
        segment: &SegmentAnnouncement,
    ) -> Result<(Arc<CheckedManifest>, Duration), ManifestError> {
        if let Some(m) = self.checked.lock().get(&segment.data_index) {
            return Ok((Arc::clone(m), Duration::ZERO));
        }
        let setup = Arc::clone(&self.setup);
        let source = Arc::clone(&segment.manifest);
        let (root, digest) = (segment.segment_root, segment.y_digest);
        let (manifest, elapsed) = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let manifest = source.check(&setup.erasure_coding, &root, &digest);
            (manifest, start.elapsed())
        })
        .await
        .expect("manifest check does not panic");
        let manifest = Arc::new(manifest?);
        self.checked
            .lock()
            .insert(segment.data_index, Arc::clone(&manifest));
        Ok((manifest, elapsed))
    }

    /// Forget all checked manifests (for repeated measurements).
    pub fn clear(&self) {
        self.checked.lock().clear();
    }
}
