//! # Bitcoin timestamps (AIP-2 Section 6)
//!
//! A Bitcoin header relay in the runtime, and the record of each era's Bitcoin timestamp.
//!
//! - **Header relay.** From a trusted checkpoint, anyone can submit Bitcoin headers in an
//!   unsigned extrinsic. The runtime checks each one as a Bitcoin node does: the link to its
//!   parent, proof of work, the difficulty retarget every 2,016 blocks, a timestamp above the
//!   median time past and at most two hours ahead of the chain's clock, and the minimum version.
//!   The canonical chain is the one with the most work, and reorganizations follow it.
//! - **Era ends.** At the start of block `(e + 1)·P + 1` the pallet records the hash, number and
//!   time of era `e`'s last block, and the latest archived segment header hash. `frame_system`
//!   keeps block hashes for a few hundred blocks only, while a commitment arrives hours later.
//! - **Timestamps.** Anyone can submit, in an unsigned extrinsic, a Bitcoin transaction with an
//!   AIP-2 commitment output, its Merkle branch, and the hash of a Bitcoin block on the canonical
//!   chain with at least `ConfirmationDepth` confirmations. The runtime checks that the commitment
//!   names this chain's genesis and the recorded end of an era, and records the timestamp. The era
//!   is *timely* if the block's median time past is at most the era's end plus `TimelinessSlack`.
//!   A later proof replaces an earlier one only if it is in a lower Bitcoin block.
//!
//! - **Reward.** The first timestamp of an era pays a reward through [`TimestampReward`] to the
//!   account named by the first Taproot output after the commitment in the Bitcoin transaction
//!   (its x-only key, decoded as an account), not to whoever submits the proof, so the proof
//!   cannot be front-run (AIP-2 Section 6). A later replacement by a lower Bitcoin block pays
//!   nothing.
//! - **Pruning.** Only headers within `HeadersToKeep` of the canonical tip are kept, with every
//!   branch at the pruned heights; each header submission prunes at most `MaxPrunePerSubmission`
//!   heights. Stored headers carry the median-time and retarget context they need, so pruning
//!   their ancestors loses nothing. Timestamps keep their records after their headers are gone.
//!
//! - **Reorganizations.** When the canonical chain switches branches, every timestamp recorded in
//!   a block that left the canonical chain is removed, with a `TimestampReverted` event, and the
//!   era can be timestamped again. The era's reward is not paid again: it was settled by the first
//!   record (paying twice would reward the same commitment twice when it is mined again on the new
//!   branch). Reorganizations deeper than `MaxReorgDepth` are refused, which bounds the work of a
//!   submission and makes a timestamp final once its block is that deep; `HeadersToKeep` must be
//!   larger, so that pruning never removes a block that could still be reorganized away.

#![cfg_attr(not(feature = "std"), no_std)]
// TODO: Remove once FRAME macros stop generating `.clone()` calls on `Copy` types with user spans
#![expect(clippy::clone_on_copy, reason = "Comes from Substrate")]

extern crate alloc;

#[cfg(feature = "runtime-benchmarks")]
mod benchmarking;
#[cfg(test)]
mod mock;
// The tests call `validate_unsigned`, deprecated in favour of `#[pallet::authorize]`
#[cfg(test)]
#[allow(deprecated)]
mod tests;
pub mod weights;

use frame_support::pallet_prelude::*;
use frame_support::traits::UnixTime;
use frame_system::pallet_prelude::*;
pub use pallet::*;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
pub use sp_bitcoin_anchor::{BlockHash, BtcHeader, Network, TimestampCommitment, U256};
use sp_bitcoin_anchor::{
    HeaderError, MTP_SPAN, ParentContext, RETARGET_INTERVAL, Transaction, check_header,
    header_work, median_time_past, merkle_root_from_branch,
};
use sp_runtime::traits::{One, SaturatedConversion, Saturating, Zero};
use sp_runtime::transaction_validity::{
    InvalidTransaction, TransactionSource, TransactionValidity, ValidTransaction,
};
use sp_std::vec::Vec;
pub use weights::WeightInfo;

/// A serialized Bitcoin header.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    TypeInfo,
    MaxEncodedLen,
)]
pub struct RawHeader(pub [u8; BtcHeader::SIZE]);

impl RawHeader {
    /// Parsed fields.
    pub fn header(&self) -> BtcHeader {
        BtcHeader::from_bytes(&self.0)
    }
}

impl serde::Serialize for RawHeader {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> serde::Deserialize<'de> for RawHeader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = <alloc::string::String as serde::Deserialize>::deserialize(deserializer)?;
        let bytes = hex::decode(s.trim_start_matches("0x")).map_err(serde::de::Error::custom)?;
        Ok(Self(bytes.try_into().map_err(|_| {
            serde::de::Error::custom("a header is 80 bytes")
        })?))
    }
}

/// Trusted starting point of the relay.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    TypeInfo,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct Checkpoint {
    /// Bitcoin rules
    pub network: Network,
    /// Height of the first header
    pub height: u32,
    /// At least 11 consecutive headers, oldest first; the last one is the relay's base, the others
    /// give its median time past
    pub headers: Vec<RawHeader>,
    /// Timestamp of the first block of the base's retarget period. Needed unless one of the
    /// headers is that block.
    pub epoch_start_time: Option<u32>,
}

/// What the pallet keeps of a relayed header.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct StoredHeader {
    /// Fields
    pub header: BtcHeader,
    /// Height
    pub height: u32,
    /// Work of this header and its ancestors since the checkpoint's base
    pub chain_work: U256,
    /// Timestamp of the first block of its retarget period
    pub epoch_start_time: u32,
    /// Timestamps of this block and the ten before it, oldest first
    pub recent_times: [u32; MTP_SPAN],
}

impl StoredHeader {
    /// Median time past of this block.
    pub fn median_time_past(&self) -> u32 {
        median_time_past(&self.recent_times)
    }

    fn parent_context(&self) -> ParentContext {
        ParentContext {
            height: self.height,
            bits: self.header.bits,
            epoch_start_time: self.epoch_start_time,
            recent_times: self.recent_times,
        }
    }

    fn child(&self, header: BtcHeader) -> Self {
        let height = self.height + 1;
        let mut recent_times = [0; MTP_SPAN];
        recent_times[..MTP_SPAN - 1].copy_from_slice(&self.recent_times[1..]);
        recent_times[MTP_SPAN - 1] = header.time;
        Self {
            header,
            height,
            chain_work: self.chain_work.saturating_add(header_work(&header)),
            epoch_start_time: if height.is_multiple_of(RETARGET_INTERVAL) {
                header.time
            } else {
                self.epoch_start_time
            },
            recent_times,
        }
    }
}

/// The end of an era, recorded at the start of the next block.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct EraEnd<BlockNumber, Hash> {
    /// Number of the era's last block
    pub block_number: BlockNumber,
    /// Its hash
    pub block_hash: Hash,
    /// Its timestamp, seconds since the Unix epoch
    pub time: u64,
    /// Hash of the latest archived segment header at that block
    pub segment_header_hash: Option<[u8; 32]>,
}

/// Proof that a Bitcoin block includes a transaction.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo)]
pub struct TimestampProof {
    /// Hash of the Bitcoin block
    pub block_hash: BlockHash,
    /// The transaction, serialized with or without witnesses
    pub transaction: Vec<u8>,
    /// Its index in the block
    pub index: u32,
    /// Merkle branch from the transaction to the block's Merkle root, siblings from the leaf up
    pub merkle_branch: Vec<[u8; 32]>,
}

/// An era's recorded Bitcoin timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct TimestampRecord {
    /// Bitcoin block that includes the commitment
    pub bitcoin_block_hash: BlockHash,
    /// Its height
    pub bitcoin_height: u32,
    /// Its median time past
    pub median_time_past: u32,
    /// The transaction that carries the commitment
    pub txid: [u8; 32],
    /// Whether the median time past is at most the era's end plus the slack
    pub timely: bool,
    /// The reward recipient's key named by the transaction, if any
    pub reward_key: Option<[u8; 32]>,
}

/// A header submission checked against the stored chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedHeaders {
    /// The headers not yet stored, in order, with what to store
    pub new: Vec<(BlockHash, StoredHeader)>,
    /// Whether the last one becomes the canonical tip
    pub becomes_best: bool,
    /// If it does: the height of its last ancestor on the canonical chain
    pub fork_height: u32,
    /// Height of the canonical tip before the submission
    pub old_best_height: u32,
}

impl CheckedHeaders {
    /// Canonical heights the submission replaces or removes.
    pub fn reorg_depth(&self) -> u32 {
        if self.becomes_best {
            self.old_best_height - self.fork_height
        } else {
            0
        }
    }
}

/// Source of the latest archived segment header hash, which the commitment includes.
pub trait ArchivedHistory {
    /// Hash of the latest archived segment header, if any.
    fn latest_segment_header_hash() -> Option<[u8; 32]>;
}

/// Pays the reward for an era's first Bitcoin timestamp (AIP-2 Section 6).
pub trait TimestampReward<AccountId> {
    /// Pays `recipient` for `era`; returns whether it was paid.
    fn reward(era: u32, recipient: &AccountId) -> bool;
}

impl<AccountId> TimestampReward<AccountId> for () {
    fn reward(_era: u32, _recipient: &AccountId) -> bool {
        false
    }
}

impl ArchivedHistory for () {
    fn latest_segment_header_hash() -> Option<[u8; 32]> {
        None
    }
}

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    #[pallet::config]
    pub trait Config: frame_system::Config<RuntimeEvent: From<Event<Self>>> {
        /// The chain's clock, for the future-time rule and era end times.
        type UnixTime: UnixTime;

        /// Blocks per era: one timestamp per era (AIP-2 Section 8).
        #[pallet::constant]
        type TimestampPeriod: Get<BlockNumberFor<Self>>;

        /// `S`: seconds after an era's end by which the median time past of the Bitcoin block
        /// including its commitment must be, for the era to be timely (AIP-2 Section 6).
        #[pallet::constant]
        type TimelinessSlack: Get<u32>;

        /// Confirmations a Bitcoin block needs, counting itself, before a timestamp in it counts.
        #[pallet::constant]
        type ConfirmationDepth: Get<u32>;

        /// Headers per `submit_headers` call.
        #[pallet::constant]
        type MaxHeadersPerSubmission: Get<u32>;

        /// Largest transaction a timestamp proof may carry, in bytes.
        #[pallet::constant]
        type MaxTransactionSize: Get<u32>;

        /// Latest archived segment header.
        type ArchivedHistory: ArchivedHistory;

        /// Pays the reward for an era's first timestamp.
        type Reward: TimestampReward<Self::AccountId>;

        /// Headers kept below the canonical tip; older heights are pruned.
        #[pallet::constant]
        type HeadersToKeep: Get<u32>;

        /// Heights pruned at most per header submission.
        #[pallet::constant]
        type MaxPrunePerSubmission: Get<u32>;

        /// Deepest reorganization followed, in canonical blocks replaced; a block this deep is
        /// final. Below `HeadersToKeep`.
        #[pallet::constant]
        type MaxReorgDepth: Get<u32>;

        /// Timestamps recorded at most in one Bitcoin block.
        #[pallet::constant]
        type MaxTimestampsPerBitcoinBlock: Get<u32>;

        /// Weights of the calls and the era-end hook.
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    /// Bitcoin rules, once initialized.
    #[pallet::storage]
    pub type BitcoinNetwork<T> = StorageValue<_, Network>;

    /// Height of the oldest stored header: the checkpoint's base, then the pruning point.
    #[pallet::storage]
    pub type CheckpointHeight<T> = StorageValue<_, u32>;

    /// Every stored header by height, canonical or not, for pruning.
    #[pallet::storage]
    pub type HashesAtHeight<T> = StorageDoubleMap<_, Twox64Concat, u32, Identity, BlockHash, ()>;

    /// Every relayed header, by hash.
    #[pallet::storage]
    pub type Headers<T> = StorageMap<_, Identity, BlockHash, StoredHeader>;

    /// Tip of the canonical chain: the stored header with the most work.
    #[pallet::storage]
    pub type BestHeader<T> = StorageValue<_, BlockHash>;

    /// Canonical chain by height.
    #[pallet::storage]
    pub type CanonicalChain<T> = StorageMap<_, Twox64Concat, u32, BlockHash>;

    /// Recorded ends of eras.
    #[pallet::storage]
    pub type EraEnds<T: Config> =
        StorageMap<_, Twox64Concat, u32, EraEnd<BlockNumberFor<T>, T::Hash>>;

    /// Recorded Bitcoin timestamps, by era.
    #[pallet::storage]
    pub type Timestamps<T> = StorageMap<_, Twox64Concat, u32, TimestampRecord>;

    /// Eras with a timestamp recorded, by the height of the Bitcoin block, for reverting them when
    /// the block leaves the canonical chain. Pruned with the headers.
    #[pallet::storage]
    pub type TimestampsAtHeight<T: Config> =
        StorageMap<_, Twox64Concat, u32, BoundedVec<u32, T::MaxTimestampsPerBitcoinBlock>>;

    /// Eras whose reward is settled: by their first recorded timestamp, even if it was reverted.
    #[pallet::storage]
    pub type RewardedEras<T> = StorageMap<_, Twox64Concat, u32, ()>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        /// The relay starts at this header.
        Initialized {
            network: Network,
            height: u32,
            hash: BlockHash,
        },
        /// Headers were stored; `best` is the canonical tip after them.
        HeadersStored {
            count: u32,
            best: BlockHash,
            best_height: u32,
        },
        /// The canonical chain switched to another branch, replacing blocks above `fork_height`.
        Reorganized {
            fork_height: u32,
            new_best: BlockHash,
        },
        /// The end of an era was recorded.
        EraEnded {
            era: u32,
            block_number: BlockNumberFor<T>,
            block_hash: T::Hash,
        },
        /// The reward for an era's first timestamp went to `recipient` (`paid` false if the
        /// reward source could not pay).
        TimestampRewarded {
            era: u32,
            recipient: T::AccountId,
            paid: bool,
        },
        /// Headers below `oldest_height` were pruned.
        HeadersPruned { oldest_height: u32 },
        /// An era's Bitcoin timestamp was removed: its block left the canonical chain.
        TimestampReverted {
            era: u32,
            bitcoin_block_hash: BlockHash,
        },
        /// An era's Bitcoin timestamp was recorded.
        Timestamped {
            era: u32,
            bitcoin_block_hash: BlockHash,
            bitcoin_height: u32,
            median_time_past: u32,
            timely: bool,
        },
    }

    #[pallet::error]
    pub enum Error<T> {
        /// The relay is already initialized
        AlreadyInitialized,
        /// The relay is not initialized
        NotInitialized,
        /// A checkpoint needs at least 11 consecutive headers
        CheckpointTooShort,
        /// The checkpoint's headers are not consecutive
        CheckpointNotLinked,
        /// The checkpoint does not include the first block of its last header's retarget period,
        /// and no time for it was given
        MissingEpochStartTime,
        /// No headers, or more than `MaxHeadersPerSubmission`
        BadHeaderCount,
        /// The first header's parent is not stored
        UnknownParent,
        /// A header does not follow the one before it in the submission
        HeadersNotLinked,
        /// Every submitted header is already stored
        NothingNew,
        /// A header's version is below the network's minimum
        BadVersion,
        /// A header's bits are not what its parent and retargeting require
        BadBits,
        /// A header's hash is above its target
        InsufficientWork,
        /// A header's timestamp is not above its parent's median time past
        TimeTooOld,
        /// A header's timestamp is more than two hours ahead of the chain's clock
        TimeTooNew,
        /// The Bitcoin block is not stored
        UnknownBitcoinBlock,
        /// The Bitcoin block is not on the canonical chain
        NotCanonical,
        /// The Bitcoin block has fewer than `ConfirmationDepth` confirmations
        NotConfirmed,
        /// The transaction is too large or does not parse
        BadTransaction,
        /// The transaction is 64 bytes without witnesses, so it could be an inner Merkle node
        AmbiguousTransaction,
        /// The Merkle branch does not lead to the block's Merkle root
        BadMerkleProof,
        /// The transaction has no AIP-2 commitment output
        NoCommitment,
        /// The commitment is for another chain
        WrongGenesis,
        /// The commitment does not name the last block of a recorded era
        UnknownEra,
        /// The commitment's block hash or segment header is not this chain's
        CommitmentMismatch,
        /// The era already has a timestamp in this Bitcoin block or a lower one
        AlreadyTimestamped,
        /// The headers would replace more than `MaxReorgDepth` canonical blocks
        ReorgTooDeep,
        /// The Bitcoin block already has `MaxTimestampsPerBitcoinBlock` timestamps
        TooManyTimestampsInBlock,
    }

    impl<T> From<HeaderError> for Error<T> {
        fn from(error: HeaderError) -> Self {
            match error {
                HeaderError::BadVersion => Error::BadVersion,
                HeaderError::InvalidBits | HeaderError::BadBits => Error::BadBits,
                HeaderError::InsufficientWork => Error::InsufficientWork,
                HeaderError::TimeTooOld => Error::TimeTooOld,
                HeaderError::TimeTooNew => Error::TimeTooNew,
            }
        }
    }

    #[pallet::genesis_config]
    #[derive(frame_support::DefaultNoBound)]
    pub struct GenesisConfig<T: Config> {
        /// Where the relay starts; `None` leaves it to the root call `initialize`
        pub checkpoint: Option<Checkpoint>,
        #[serde(skip)]
        pub _phantom: PhantomData<T>,
    }

    #[pallet::genesis_build]
    impl<T: Config> BuildGenesisConfig for GenesisConfig<T> {
        fn build(&self) {
            if let Some(checkpoint) = &self.checkpoint {
                Pallet::<T>::do_initialize(checkpoint).expect("valid Bitcoin checkpoint");
            }
        }
    }

    #[pallet::hooks]
    impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
        fn integrity_test() {
            assert!(
                T::MaxReorgDepth::get() < T::HeadersToKeep::get(),
                "pruning must not remove a block that could still be reorganized away"
            );
            assert!(T::MaxTimestampsPerBitcoinBlock::get() > 0);
        }

        fn on_initialize(block_number: BlockNumberFor<T>) -> Weight {
            let period = T::TimestampPeriod::get();
            let last = block_number.saturating_sub(One::one());
            if period.is_zero() || last.is_zero() || !(last % period).is_zero() {
                return Weight::zero();
            }
            // The parent is the last block of an era; the clock still has its time
            let era = (last / period).saturated_into::<u32>() - 1;
            let block_hash = frame_system::Pallet::<T>::parent_hash();
            EraEnds::<T>::insert(
                era,
                EraEnd {
                    block_number: last,
                    block_hash,
                    time: T::UnixTime::now().as_secs(),
                    segment_header_hash: T::ArchivedHistory::latest_segment_header_hash(),
                },
            );
            Self::deposit_event(Event::EraEnded {
                era,
                block_number: last,
                block_hash,
            });
            T::WeightInfo::record_era_end()
        }
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Start the relay at a trusted checkpoint.
        #[pallet::call_index(0)]
        #[pallet::weight(T::WeightInfo::initialize(checkpoint.headers.len() as u32))]
        pub fn initialize(origin: OriginFor<T>, checkpoint: Checkpoint) -> DispatchResult {
            ensure_root(origin)?;
            Self::do_initialize(&checkpoint)
        }

        /// Relay consecutive Bitcoin headers whose first parent is stored.
        #[pallet::call_index(1)]
        #[pallet::weight(submit_headers_weight::<T>(
            headers.len() as u32,
            T::MaxReorgDepth::get(),
            T::MaxPrunePerSubmission::get(),
        ))]
        pub fn submit_headers(
            origin: OriginFor<T>,
            headers: Vec<RawHeader>,
        ) -> DispatchResultWithPostInfo {
            ensure_none(origin)?;
            Self::do_submit_headers(&headers)
        }

        /// Record an era's Bitcoin timestamp.
        #[pallet::call_index(2)]
        #[pallet::weight(T::WeightInfo::submit_timestamp(
            proof.transaction.len() as u32,
            proof.merkle_branch.len() as u32,
        ))]
        pub fn submit_timestamp(origin: OriginFor<T>, proof: TimestampProof) -> DispatchResult {
            ensure_none(origin)?;
            Self::do_submit_timestamp(&proof)
        }
    }

    // Same form as pallet-subspace: frame-support-procedural keys on it to suppress its
    // deprecation shim.
    #[allow(deprecated)]
    #[pallet::validate_unsigned]
    impl<T: Config> ValidateUnsigned for Pallet<T> {
        type Call = Call<T>;

        fn validate_unsigned(_source: TransactionSource, call: &Self::Call) -> TransactionValidity {
            let (tag, priority): (Vec<u8>, u64) = match call {
                Call::submit_headers { headers } => {
                    let checked =
                        Self::check_headers(headers).map_err(|_| InvalidTransaction::Custom(1))?;
                    let (tip, _) = checked.new.last().expect("at least one new header; qed");
                    (("bitcoin-headers", tip).encode(), checked.new.len() as u64)
                }
                Call::submit_timestamp { proof } => {
                    let (era, _) =
                        Self::check_timestamp(proof).map_err(|_| InvalidTransaction::Custom(2))?;
                    // One timestamp per era in the pool; a lower Bitcoin block can still replace
                    // a recorded one in a later block
                    (("bitcoin-timestamp", era).encode(), 1_000)
                }
                _ => return InvalidTransaction::Call.into(),
            };
            ValidTransaction::with_tag_prefix("BitcoinTimestamps")
                .priority(priority)
                .and_provides(tag)
                .longevity(64)
                .propagate(true)
                .build()
        }
    }
}

/// Weight of `submit_headers` with `headers` headers, a reorganization replacing `reorg_depth`
/// canonical blocks, and `pruned` heights pruned. Each benchmark includes a one-header
/// submission, so the sum overestimates slightly.
fn submit_headers_weight<T: Config>(headers: u32, reorg_depth: u32, pruned: u32) -> Weight {
    let mut weight = T::WeightInfo::submit_headers(headers);
    if reorg_depth > 0 {
        weight = weight.saturating_add(T::WeightInfo::reorganize(reorg_depth));
    }
    if pruned > 0 {
        weight = weight.saturating_add(T::WeightInfo::prune(pruned));
    }
    weight
}

impl<T: Config> Pallet<T> {
    fn now_secs() -> u32 {
        T::UnixTime::now().as_secs().saturated_into()
    }

    pub(crate) fn do_initialize(checkpoint: &Checkpoint) -> DispatchResult {
        ensure!(
            BitcoinNetwork::<T>::get().is_none(),
            Error::<T>::AlreadyInitialized
        );
        let headers: Vec<BtcHeader> = checkpoint.headers.iter().map(RawHeader::header).collect();
        ensure!(headers.len() >= MTP_SPAN, Error::<T>::CheckpointTooShort);
        for pair in headers.windows(2) {
            ensure!(
                pair[1].prev_blockhash == pair[0].block_hash(),
                Error::<T>::CheckpointNotLinked
            );
        }
        for header in &headers {
            checkpoint
                .network
                .check_pow(header)
                .map_err(Error::<T>::from)?;
        }
        let base = headers.last().expect("at least 11; qed");
        let base_height = checkpoint.height + headers.len() as u32 - 1;
        let epoch_start_height = base_height - base_height % RETARGET_INTERVAL;
        let epoch_start_time = if epoch_start_height >= checkpoint.height {
            headers[(epoch_start_height - checkpoint.height) as usize].time
        } else {
            checkpoint
                .epoch_start_time
                .ok_or(Error::<T>::MissingEpochStartTime)?
        };
        let mut recent_times = [0; MTP_SPAN];
        for (slot, header) in recent_times
            .iter_mut()
            .zip(&headers[headers.len() - MTP_SPAN..])
        {
            *slot = header.time;
        }
        let hash = base.block_hash();
        Headers::<T>::insert(
            hash,
            StoredHeader {
                header: *base,
                height: base_height,
                chain_work: header_work(base),
                epoch_start_time,
                recent_times,
            },
        );
        CanonicalChain::<T>::insert(base_height, hash);
        HashesAtHeight::<T>::insert(base_height, hash, ());
        BestHeader::<T>::put(hash);
        CheckpointHeight::<T>::put(base_height);
        BitcoinNetwork::<T>::put(checkpoint.network);
        Self::deposit_event(Event::Initialized {
            network: checkpoint.network,
            height: base_height,
            hash,
        });
        Ok(())
    }

    /// Check a submission without writing: the new headers, in order, with what to store, and the
    /// reorganization they cause.
    pub fn check_headers(headers: &[RawHeader]) -> Result<CheckedHeaders, Error<T>> {
        let network = BitcoinNetwork::<T>::get().ok_or(Error::<T>::NotInitialized)?;
        ensure!(
            !headers.is_empty() && headers.len() as u32 <= T::MaxHeadersPerSubmission::get(),
            Error::<T>::BadHeaderCount
        );
        let now = Self::now_secs();
        let first = headers[0].header();
        let mut parent =
            Headers::<T>::get(first.prev_blockhash).ok_or(Error::<T>::UnknownParent)?;
        let mut parent_hash = first.prev_blockhash;
        let mut new = Vec::new();
        for raw in headers {
            let header = raw.header();
            ensure!(
                header.prev_blockhash == parent_hash,
                Error::<T>::HeadersNotLinked
            );
            let hash = header.block_hash();
            let stored = if let Some(known) = Headers::<T>::get(hash) {
                known
            } else {
                check_header(network, &header, &parent.parent_context(), now)
                    .map_err(Error::<T>::from)?;
                let stored = parent.child(header);
                new.push((hash, stored.clone()));
                stored
            };
            parent = stored;
            parent_hash = hash;
        }
        ensure!(!new.is_empty(), Error::<T>::NothingNew);

        let best = BestHeader::<T>::get()
            .and_then(Headers::<T>::get)
            .ok_or(Error::<T>::NotInitialized)?;
        let (_, tip) = new.last().expect("not empty; qed");
        let becomes_best = tip.chain_work > best.chain_work;
        let mut fork_height = best.height;
        if becomes_best {
            // Walk down from the first new header's parent to the canonical chain
            let max_depth = T::MaxReorgDepth::get();
            let (_, first_new) = &new[0];
            let (mut hash, mut height) = (first_new.header.prev_blockhash, first_new.height - 1);
            let mut steps = 0;
            while CanonicalChain::<T>::get(height) != Some(hash) {
                ensure!(steps < max_depth, Error::<T>::ReorgTooDeep);
                // A missing header was pruned: the fork is below every block kept
                hash = Headers::<T>::get(hash)
                    .ok_or(Error::<T>::ReorgTooDeep)?
                    .header
                    .prev_blockhash;
                height -= 1;
                steps += 1;
            }
            ensure!(
                best.height.saturating_sub(height) <= max_depth,
                Error::<T>::ReorgTooDeep
            );
            fork_height = height;
        }
        Ok(CheckedHeaders {
            new,
            becomes_best,
            fork_height,
            old_best_height: best.height,
        })
    }

    pub(crate) fn do_submit_headers(headers: &[RawHeader]) -> DispatchResultWithPostInfo {
        let checked = Self::check_headers(headers)?;
        for (hash, stored) in &checked.new {
            Headers::<T>::insert(hash, stored);
            HashesAtHeight::<T>::insert(stored.height, hash, ());
        }
        if checked.becomes_best {
            let (tip_hash, tip) = checked.new.last().expect("at least one; qed");
            Self::set_best(*tip_hash, tip, checked.fork_height, checked.old_best_height);
        }
        let (best, best_height) = Self::best().expect("initialized; qed");
        let pruned = Self::prune(best_height);
        Self::deposit_event(Event::HeadersStored {
            count: checked.new.len() as u32,
            best,
            best_height,
        });
        Ok(Some(submit_headers_weight::<T>(
            headers.len() as u32,
            checked.reorg_depth(),
            pruned,
        ))
        .into())
    }

    /// Removes every header, canonical or not, at heights below `best_height − HeadersToKeep`,
    /// at most `MaxPrunePerSubmission` heights at a time; returns how many. The timestamps
    /// recorded at those heights stay: their blocks are final.
    fn prune(best_height: u32) -> u32 {
        let target = best_height.saturating_sub(T::HeadersToKeep::get());
        let Some(mut height) = CheckpointHeight::<T>::get() else {
            return 0;
        };
        let start = height;
        let mut budget = T::MaxPrunePerSubmission::get();
        while height < target && budget > 0 {
            for (hash, ()) in HashesAtHeight::<T>::drain_prefix(height) {
                Headers::<T>::remove(hash);
            }
            CanonicalChain::<T>::remove(height);
            TimestampsAtHeight::<T>::remove(height);
            height += 1;
            budget -= 1;
        }
        if height != start {
            CheckpointHeight::<T>::put(height);
            Self::deposit_event(Event::HeadersPruned {
                oldest_height: height,
            });
        }
        height - start
    }

    /// Make `tip` the canonical tip: drop canonical entries above it, rewrite them from it down to
    /// `fork_height`, its last ancestor on the old canonical chain, and revert the timestamps
    /// recorded in the blocks replaced or removed.
    fn set_best(tip_hash: BlockHash, tip: &StoredHeader, fork_height: u32, old_best_height: u32) {
        for height in tip.height + 1..=old_best_height {
            CanonicalChain::<T>::remove(height);
        }
        let mut hash = tip_hash;
        for height in (fork_height + 1..=tip.height).rev() {
            CanonicalChain::<T>::insert(height, hash);
            hash = Headers::<T>::get(hash)
                .expect("checked: the branch down to the fork is stored; qed")
                .header
                .prev_blockhash;
        }
        for height in fork_height + 1..=old_best_height {
            for era in TimestampsAtHeight::<T>::take(height).unwrap_or_default() {
                if let Some(record) = Timestamps::<T>::take(era) {
                    Self::deposit_event(Event::TimestampReverted {
                        era,
                        bitcoin_block_hash: record.bitcoin_block_hash,
                    });
                }
            }
        }
        BestHeader::<T>::put(tip_hash);
        if fork_height < old_best_height {
            Self::deposit_event(Event::Reorganized {
                fork_height,
                new_best: tip_hash,
            });
        }
    }

    /// Check a timestamp proof without writing: the era and the record to store.
    pub fn check_timestamp(proof: &TimestampProof) -> Result<(u32, TimestampRecord), Error<T>> {
        let header = Headers::<T>::get(proof.block_hash).ok_or(Error::<T>::UnknownBitcoinBlock)?;
        ensure!(
            CanonicalChain::<T>::get(header.height) == Some(proof.block_hash),
            Error::<T>::NotCanonical
        );
        let best = BestHeader::<T>::get()
            .and_then(Headers::<T>::get)
            .ok_or(Error::<T>::NotInitialized)?;
        ensure!(
            best.height - header.height + 1 >= T::ConfirmationDepth::get(),
            Error::<T>::NotConfirmed
        );

        ensure!(
            proof.transaction.len() as u32 <= T::MaxTransactionSize::get(),
            Error::<T>::BadTransaction
        );
        let transaction =
            Transaction::parse(&proof.transaction).ok_or(Error::<T>::BadTransaction)?;
        // 64 bytes is the size of an inner Merkle node: such a "transaction" could be one
        ensure!(
            !transaction.is_ambiguous(),
            Error::<T>::AmbiguousTransaction
        );
        let root = merkle_root_from_branch(transaction.txid, proof.index, &proof.merkle_branch)
            .ok_or(Error::<T>::BadMerkleProof)?;
        ensure!(
            root == header.header.merkle_root,
            Error::<T>::BadMerkleProof
        );

        let (commitment_index, commitment) =
            transaction.commitment().ok_or(Error::<T>::NoCommitment)?;
        let genesis = frame_system::Pallet::<T>::block_hash(BlockNumberFor::<T>::zero());
        ensure!(
            genesis.as_ref()[..4] == commitment.genesis_prefix[..],
            Error::<T>::WrongGenesis
        );
        let period: u64 = T::TimestampPeriod::get().saturated_into();
        ensure!(
            period != 0
                && commitment.block_number >= period
                && commitment.block_number % period == 0,
            Error::<T>::UnknownEra
        );
        let era = u32::try_from(commitment.block_number / period - 1)
            .map_err(|_| Error::<T>::UnknownEra)?;
        let era_end = EraEnds::<T>::get(era).ok_or(Error::<T>::UnknownEra)?;
        let segment_header_prefix = era_end
            .segment_header_hash
            .map(|hash| {
                let mut prefix = [0; 24];
                prefix.copy_from_slice(&hash[..24]);
                prefix
            })
            .unwrap_or_default();
        ensure!(
            era_end.block_hash.as_ref() == &commitment.block_hash[..]
                && segment_header_prefix == commitment.segment_header_prefix,
            Error::<T>::CommitmentMismatch
        );
        if let Some(existing) = Timestamps::<T>::get(era) {
            ensure!(
                header.height < existing.bitcoin_height,
                Error::<T>::AlreadyTimestamped
            );
        }
        ensure!(
            TimestampsAtHeight::<T>::decode_len(header.height).unwrap_or(0)
                < T::MaxTimestampsPerBitcoinBlock::get() as usize,
            Error::<T>::TooManyTimestampsInBlock
        );

        let median_time_past = header.median_time_past();
        let deadline = era_end
            .time
            .saturating_add(u64::from(T::TimelinessSlack::get()));
        Ok((
            era,
            TimestampRecord {
                bitcoin_block_hash: proof.block_hash,
                bitcoin_height: header.height,
                median_time_past,
                txid: transaction.txid,
                timely: u64::from(median_time_past) <= deadline,
                reward_key: transaction.reward_key(commitment_index),
            },
        ))
    }

    pub(crate) fn do_submit_timestamp(proof: &TimestampProof) -> DispatchResult {
        let (era, record) = Self::check_timestamp(proof)?;
        let first = !RewardedEras::<T>::contains_key(era);
        Self::deposit_event(Event::Timestamped {
            era,
            bitcoin_block_hash: record.bitcoin_block_hash,
            bitcoin_height: record.bitcoin_height,
            median_time_past: record.median_time_past,
            timely: record.timely,
        });
        // One reward per era, to the first proof's named recipient
        if first
            && let Some(recipient) = record
                .reward_key
                .and_then(|key| T::AccountId::decode(&mut &key[..]).ok())
        {
            let paid = T::Reward::reward(era, &recipient);
            Self::deposit_event(Event::TimestampRewarded {
                era,
                recipient,
                paid,
            });
        }
        if first {
            RewardedEras::<T>::insert(era, ());
        }
        if let Some(existing) = Timestamps::<T>::get(era) {
            TimestampsAtHeight::<T>::mutate_exists(existing.bitcoin_height, |eras| {
                if let Some(list) = eras {
                    list.retain(|e| *e != era);
                    if list.is_empty() {
                        *eras = None;
                    }
                }
            });
        }
        TimestampsAtHeight::<T>::try_append(record.bitcoin_height, era)
            .map_err(|()| Error::<T>::TooManyTimestampsInBlock)?;
        Timestamps::<T>::insert(era, record);
        Ok(())
    }

    /// Canonical tip: hash and height.
    pub fn best() -> Option<(BlockHash, u32)> {
        let hash = BestHeader::<T>::get()?;
        Some((hash, Headers::<T>::get(hash)?.height))
    }

    /// Whether `era` has a timely Bitcoin timestamp.
    pub fn is_timely(era: u32) -> bool {
        Timestamps::<T>::get(era).is_some_and(|record| record.timely)
    }
}
