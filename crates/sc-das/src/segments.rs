//! The mock chain feed (steps 1–4 of PoC-4 use no chain) and the per-node manifest cache.

use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_das::custody::Era;
use subspace_das::manifest::ManifestError;
use subspace_das::{CheckedManifest, DasSetup, DataIndex};

/// A data segment that has become `Pending`, as the chain announces it: its index, the segment
/// commitment from its header, and its commitment manifest (the 128 source record commitments,
/// 6 KiB; AIP-6 Section 5.1a).
#[derive(Debug, Clone)]
pub struct SegmentAnnouncement {
    /// Data segment index
    pub data_index: DataIndex,
    /// Segment commitment from the data segment header
    pub segment_commitment: SegmentCommitment,
    /// The 128 source record commitments
    pub manifest: Arc<Vec<RecordCommitment>>,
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
        self.inner.write().segments.remove(&data_index);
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

/// A node's checked manifests: each segment's manifest is checked once (about 0.1 s) and its
/// 256 record commitments kept for checking samples and rows.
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
        let commitment = segment.segment_commitment;
        let (manifest, elapsed) = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let manifest = CheckedManifest::check(&setup, &source, &commitment);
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
