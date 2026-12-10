//! The node side of the AIP-7 fork-choice rules: the block tree read from the client, the state
//! shared by block import, the archiver and block production, the deferred check of segment
//! headers while archiving is held (approach A), and re-selection of the best block when data
//! becomes available.
//!
//! PoC limitations: the rules' state (contested blocks, guards, holds) is kept in memory and
//! starts empty after a restart; blocks imported without a body (some sync modes) are not
//! recognised as contested.

use super::{
    BlockTree, CarriedLists, DasForkChoice, DasForkChoiceParams, MarkedSegments,
    SegmentAvailability,
};
use crate::aux_schema::load_block_weight;
use parking_lot::Mutex;
use sc_client_api::backend::{Backend as BackendT, LockImportRun};
use sc_client_api::{AuxStore, BlockImportOperation};
use sp_blockchain::HeaderBackend;
use sp_consensus::SelectChain;
use sp_runtime::SaturatedConversion;
use sp_runtime::traits::{Block as BlockT, Header as HeaderT};
use std::collections::{BTreeMap, HashSet};
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::segments::{SegmentCommitment, SegmentHeader, SegmentIndex};
use tracing::{debug, info, warn};

/// How often [`run_reselection`] re-checks availability.
const RESELECTION_INTERVAL: Duration = Duration::from_secs(1);

/// The client's block tree, with the weights block import stores in aux storage.
pub struct ClientTree<'a, Block, Client> {
    client: &'a Client,
    _block: PhantomData<Block>,
}

impl<'a, Block, Client> ClientTree<'a, Block, Client> {
    /// Tree over `client`.
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            _block: PhantomData,
        }
    }
}

impl<Block, Client> BlockTree for ClientTree<'_, Block, Client>
where
    Block: BlockT,
    Client: HeaderBackend<Block> + AuxStore,
{
    type Hash = Block::Hash;

    fn number(&self, hash: &Block::Hash) -> Option<u64> {
        let header = self.client.header(*hash).ok().flatten()?;
        Some((*header.number()).saturated_into())
    }

    fn parent(&self, hash: &Block::Hash) -> Option<Block::Hash> {
        let header = self.client.header(*hash).ok().flatten()?;
        let number: u64 = (*header.number()).saturated_into();
        (number > 0).then(|| *header.parent_hash())
    }

    fn weight(&self, hash: &Block::Hash) -> Option<u128> {
        if self.number(hash)? == 0 {
            return Some(0);
        }
        load_block_weight(self.client, *hash).ok().flatten()
    }
}

/// Segment commitments recorded per segment index, with the block that carried each.
type UnverifiedSegments<Block> =
    BTreeMap<SegmentIndex, Vec<(<Block as BlockT>::Hash, SegmentCommitment)>>;

/// State of the AIP-7 fork-choice rules shared by block import, the archiver and block
/// production of one node.
pub struct DasForkChoiceLink<Block: BlockT> {
    rules: Mutex<DasForkChoice<Block::Hash>>,
    availability: Arc<dyn SegmentAvailability + Send + Sync>,
    leaves: Mutex<HashSet<Block::Hash>>,
    /// Last archived block (hash, number), set by the archiver.
    archived: Mutex<Option<(Block::Hash, u64)>>,
    /// Segment commitments taken from blocks imported while this node's archiving was held,
    /// checked when the node archives those segments.
    unverified: Mutex<UnverifiedSegments<Block>>,
    /// The whole list of segment headers each block imported while archiving was held carried,
    /// checked against the list this node expects once it has archived far enough.
    carried: Mutex<CarriedLists<Block::Hash, SegmentHeader>>,
    started: Instant,
}

impl<Block: BlockT> std::fmt::Debug for DasForkChoiceLink<Block> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DasForkChoiceLink")
            .field("archived", &*self.archived.lock())
            .finish_non_exhaustive()
    }
}

impl<Block: BlockT> DasForkChoiceLink<Block> {
    /// New link with no state, reading availability from `availability`.
    pub fn new(
        params: DasForkChoiceParams,
        availability: Arc<dyn SegmentAvailability + Send + Sync>,
    ) -> Self {
        Self {
            rules: Mutex::new(DasForkChoice::new(params)),
            availability,
            leaves: Mutex::new(HashSet::new()),
            archived: Mutex::new(None),
            unverified: Mutex::new(BTreeMap::new()),
            carried: Mutex::new(CarriedLists::default()),
            started: Instant::now(),
        }
    }

    /// Parameters of the rules.
    pub fn params(&self) -> DasForkChoiceParams {
        *self.rules.lock().params()
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// Called by block import before the block is imported, with the data segments of the blobs
    /// the block marks `Live` (`None` if it marks none). Returns whether the block may count in
    /// fork choice: it is not contested without data and its ancestors are acceptable.
    pub fn note_block<Client>(
        &self,
        client: &Client,
        hash: Block::Hash,
        parent: Block::Hash,
        number: u64,
        contested_segments: Option<MarkedSegments>,
    ) -> bool
    where
        Client: HeaderBackend<Block> + AuxStore,
    {
        let tree = ClientTree::<Block, _>::new(client);
        let mut rules = self.rules.lock();
        if let Some(segments) = contested_segments {
            let accepted = match segments {
                MarkedSegments::Known(segments) => {
                    rules.note_contested(hash, parent, number, segments, &*self.availability)
                }
                MarkedSegments::AfterExecution => {
                    rules.note_unresolved(hash, parent, number);
                    false
                }
            };
            info!(
                ?hash,
                number, accepted, "AIP-7: block marks a blob Live (contested)"
            );
        }
        !rules.is_unaccepted(&hash) && rules.is_acceptable(&tree, parent)
    }

    /// Records a block noted with [`Self::note_block`] as imported: it is now a leaf.
    ///
    /// Leaves are taken only once the block is in the client, whose headers the rules read.
    pub fn note_imported(&self, hash: Block::Hash, parent: Block::Hash) {
        let mut leaves = self.leaves.lock();
        leaves.remove(&parent);
        leaves.insert(hash);
    }

    /// Gives the data segments, read from the block's own state once imported, of a block noted
    /// with [`MarkedSegments::AfterExecution`]. The re-selection task accepts it once they are
    /// available.
    pub fn resolve_segments(&self, hash: Block::Hash, segments: Vec<u64>) {
        self.rules.lock().resolve_segments(&hash, segments);
    }

    /// Whether a contested block on `parent` is not accepted.
    pub fn has_pending_child(&self, parent: Block::Hash) -> bool {
        self.rules.lock().has_pending_child(&parent)
    }

    /// Forgets a block noted with [`Self::note_block`] whose import failed.
    pub fn forget(&self, hash: Block::Hash) {
        self.rules.lock().forget(&hash);
    }

    /// Whether the block counts in fork choice and may be built on.
    pub fn is_acceptable<Client>(&self, client: &Client, hash: Block::Hash) -> bool
    where
        Client: HeaderBackend<Block> + AuxStore,
    {
        let tree = ClientTree::<Block, _>::new(client);
        self.rules.lock().is_acceptable(&tree, hash)
    }

    /// The best acceptable block, preferring `current_best` on a tie.
    pub fn best<Client>(&self, client: &Client, current_best: Block::Hash) -> Block::Hash
    where
        Client: HeaderBackend<Block> + AuxStore,
    {
        let tree = ClientTree::<Block, _>::new(client);
        let leaves: Vec<_> = self.leaves.lock().iter().copied().collect();
        self.rules
            .lock()
            .best(&tree, &leaves, current_best)
            .unwrap_or(current_best)
    }

    /// Re-checks availability; returns the blocks accepted now.
    pub fn refresh(&self) -> Vec<Block::Hash> {
        self.rules.lock().refresh(&*self.availability)
    }

    /// Data segments the rules wait for.
    pub fn wanted_segments(&self) -> Vec<u64> {
        self.rules.lock().wanted_segments().collect()
    }

    /// Records the last archived block (called by the archiver).
    pub fn set_archived(&self, hash: Block::Hash, number: u64) {
        *self.archived.lock() = Some((hash, number));
    }

    /// The highest block number of `best`'s chain the archiver may archive when a block at
    /// `importing_number` is imported, or `None` before the archiver has reported its archived
    /// block.
    pub fn archive_limit<Client>(
        &self,
        client: &Client,
        best: Block::Hash,
        importing_number: u64,
    ) -> Option<u64>
    where
        Client: HeaderBackend<Block> + AuxStore,
    {
        let archived = (*self.archived.lock())?;
        let tree = ClientTree::<Block, _>::new(client);
        let leaves: Vec<_> = {
            let mut leaves = self.leaves.lock();
            leaves.retain(|leaf| tree.number(leaf).is_some_and(|n| n > archived.1));
            leaves.iter().copied().collect()
        };
        let limit = self.rules.lock().archive_limit(
            &tree,
            self.now(),
            best,
            &leaves,
            archived,
            importing_number,
        );
        Some(limit)
    }

    /// Whether this node's archiving lags so far that it does not yet know the segment headers
    /// a block at `block_number` carries (its archiving is held by the guard).
    pub fn is_held_for(&self, block_number: u64) -> bool {
        let k = self.params().confirmation_depth_k;
        self.archived
            .lock()
            .is_some_and(|(_, archived)| block_number > archived + 1 + k)
    }

    /// Records a segment commitment taken from a block imported while archiving was held.
    pub fn record_unverified(
        &self,
        segment_index: SegmentIndex,
        block: Block::Hash,
        commitment: SegmentCommitment,
    ) {
        debug!(
            %segment_index,
            ?block,
            "AIP-7: segment header accepted unchecked while archiving is held"
        );
        self.unverified
            .lock()
            .entry(segment_index)
            .or_default()
            .push((block, commitment));
    }

    /// Records the whole list of segment headers (possibly empty) carried by a block imported
    /// while archiving was held, to be checked by [`Self::verify_carried_headers`].
    pub fn record_carried(
        &self,
        block_number: u64,
        block: Block::Hash,
        segment_headers: Vec<SegmentHeader>,
    ) {
        self.carried
            .lock()
            .record(block_number, block, segment_headers);
    }

    /// Once this node has archived up to `archived_number`, it knows the segment headers every
    /// block up to `archived_number + 1 + K` must carry (`expected`). Compares them with the
    /// whole lists recorded with [`Self::record_carried`], so a block that left out headers it
    /// had to carry, or carried others, or headers that differ in any field, is marked invalid.
    /// Returns those blocks.
    pub fn verify_carried_headers(
        &self,
        archived_number: u64,
        expected: impl Fn(u64) -> Vec<SegmentHeader>,
    ) -> Vec<Block::Hash> {
        let known_up_to = archived_number + 1 + self.params().confirmation_depth_k;
        let mismatched = self.carried.lock().take_mismatched(known_up_to, expected);
        let mut rules = self.rules.lock();
        mismatched
            .into_iter()
            .map(|(block, block_number)| {
                warn!(
                    ?block,
                    block_number,
                    "AIP-7: block carried segment headers that do not match this node's \
                    archiving; block marked invalid"
                );
                rules.mark_invalid(block);
                block
            })
            .collect()
    }

    /// Checks the commitments recorded for a segment this node has now archived; marks blocks
    /// that carried a different one invalid. Returns them.
    pub fn verify_archived_segment(&self, segment_header: &SegmentHeader) -> Vec<Block::Hash> {
        let Some(recorded) = self
            .unverified
            .lock()
            .remove(&segment_header.segment_index())
        else {
            return Vec::new();
        };
        let mut rules = self.rules.lock();
        let mut invalid = Vec::new();
        for (block, commitment) in recorded {
            if commitment != segment_header.segment_commitment() {
                warn!(
                    ?block,
                    segment_index = %segment_header.segment_index(),
                    "AIP-7: block carried a segment header that does not match this node's \
                    archiving; block marked invalid"
                );
                rules.mark_invalid(block);
                invalid.push(block);
            }
        }
        invalid
    }
}

/// Re-selects the best block while data arrives (re-admission) or blocks are found invalid:
/// every second, re-checks availability and moves the head to the best
/// acceptable block when it differs from the client's best.
pub async fn run_reselection<Block, Backend, Client>(
    client: Arc<Client>,
    link: Arc<DasForkChoiceLink<Block>>,
) where
    Block: BlockT,
    Backend: BackendT<Block>,
    Client: HeaderBackend<Block> + AuxStore + LockImportRun<Block, Backend>,
{
    loop {
        tokio::time::sleep(RESELECTION_INTERVAL).await;
        let readmitted = link.refresh();
        if !readmitted.is_empty() {
            info!(?readmitted, "AIP-7: data now available, blocks accepted");
        }
        let current = client.info().best_hash;
        let best = link.best(&*client, current);
        if best == current {
            continue;
        }
        let tree = ClientTree::<Block, _>::new(&*client);
        let heavier = tree.weight(&best) > tree.weight(&current);
        if !heavier && link.is_acceptable(&*client, current) {
            continue;
        }
        info!(
            ?current,
            ?best,
            "AIP-7: moving the head to the best acceptable block"
        );
        if let Err(error) = client.lock_import_and_run(|operation| {
            operation.op.mark_head(best)?;
            Ok::<_, sp_blockchain::Error>(())
        }) {
            warn!(%error, "AIP-7: failed to move the head");
        }
    }
}

/// Block production's chain selection under the rules: authors on the best acceptable block
/// rather than on the longest leaf containing the client's best (which may be pending).
pub struct DasSelectChain<Block: BlockT, Client, Inner> {
    client: Arc<Client>,
    link: Arc<DasForkChoiceLink<Block>>,
    inner: Inner,
}

impl<Block: BlockT, Client, Inner: Clone> Clone for DasSelectChain<Block, Client, Inner> {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            link: self.link.clone(),
            inner: self.inner.clone(),
        }
    }
}

impl<Block: BlockT, Client, Inner> DasSelectChain<Block, Client, Inner> {
    /// Wraps `inner`, used for everything but the choice of the best block.
    pub fn new(client: Arc<Client>, link: Arc<DasForkChoiceLink<Block>>, inner: Inner) -> Self {
        Self {
            client,
            link,
            inner,
        }
    }
}

#[async_trait::async_trait]
impl<Block, Client, Inner> SelectChain<Block> for DasSelectChain<Block, Client, Inner>
where
    Block: BlockT,
    Client: HeaderBackend<Block> + AuxStore + Send + Sync,
    Inner: SelectChain<Block>,
{
    async fn leaves(&self) -> Result<Vec<Block::Hash>, sp_consensus::Error> {
        self.inner.leaves().await
    }

    async fn best_chain(&self) -> Result<Block::Header, sp_consensus::Error> {
        let current = self.client.info().best_hash;
        let best = self.link.best(&*self.client, current);
        self.client
            .header(best)
            .ok()
            .flatten()
            .ok_or_else(|| sp_consensus::Error::ChainLookup(format!("missing header {best:?}")))
    }

    async fn finality_target(
        &self,
        base_hash: Block::Hash,
        maybe_max_number: Option<sp_runtime::traits::NumberFor<Block>>,
    ) -> Result<Block::Hash, sp_consensus::Error> {
        self.inner
            .finality_target(base_hash, maybe_max_number)
            .await
    }
}
