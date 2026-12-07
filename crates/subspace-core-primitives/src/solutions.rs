//! Solutions-related data structures and functions.

#[cfg(not(feature = "std"))]
extern crate alloc;

use crate::data_slots::{LiveSetNode, LiveSetWord};
use crate::pieces::{PieceOffset, Record, RecordCommitment, RecordWitness};
use crate::pos::{PosProof, PosSeed};
use crate::sectors::SectorIndex;
use crate::segments::{DataSegmentIndex, HistorySize, SegmentIndex};
use crate::{PublicKey, ScalarBytes};
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use core::array::TryFromSliceError;
use core::fmt;
use derive_more::{Deref, DerefMut, From, Into};
use num_traits::WrappingSub;
use parity_scale_codec::{Compact, Decode, DecodeWithMemTracking, Encode, Input, MaxEncodedLen};
use scale_info::TypeInfo;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "serde")]
use serde::{Deserializer, Serializer};
#[cfg(feature = "serde")]
use serde_big_array::BigArray;
use static_assertions::const_assert;

// TODO: Add related methods to `SolutionRange`.
/// Type of solution range.
pub type SolutionRange = u64;

/// Computes the following:
/// ```text
/// MAX * slot_probability / chunks * s_buckets / pieces
/// ```
pub const fn pieces_to_solution_range(pieces: u64, slot_probability: (u64, u64)) -> SolutionRange {
    let solution_range = SolutionRange::MAX
        // Account for slot probability
        / slot_probability.1 * slot_probability.0
        // Now take probability of hitting occupied s-bucket in a piece into account
        / Record::NUM_CHUNKS as u64
        * Record::NUM_S_BUCKETS as u64;

    // Take number of pieces into account
    solution_range / pieces
}

/// Computes the following:
/// ```text
/// MAX * slot_probability / chunks * s_buckets / solution_range
/// ```
pub const fn solution_range_to_pieces(
    solution_range: SolutionRange,
    slot_probability: (u64, u64),
) -> u64 {
    let pieces = SolutionRange::MAX
        // Account for slot probability
        / slot_probability.1 * slot_probability.0
        // Now take probability of hitting occupied s-bucket in sector into account
        / Record::NUM_CHUNKS as u64
        * Record::NUM_S_BUCKETS as u64;

    // Take solution range into account
    pieces / solution_range
}

// Quick test to ensure functions above are the inverse of each other
const_assert!(solution_range_to_pieces(pieces_to_solution_range(1, (1, 6)), (1, 6)) == 1);
const_assert!(solution_range_to_pieces(pieces_to_solution_range(3, (1, 6)), (1, 6)) == 3);
const_assert!(solution_range_to_pieces(pieces_to_solution_range(5, (1, 6)), (1, 6)) == 5);

/// A Ristretto Schnorr signature as bytes produced by `schnorrkel` crate.
#[derive(
    Copy,
    Clone,
    PartialEq,
    Eq,
    Ord,
    PartialOrd,
    Hash,
    Encode,
    Decode,
    TypeInfo,
    Deref,
    From,
    Into,
    DecodeWithMemTracking,
)]
pub struct RewardSignature([u8; RewardSignature::SIZE]);

impl fmt::Debug for RewardSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", hex::encode(self.0))
    }
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct RewardSignatureBinary(#[serde(with = "BigArray")] [u8; RewardSignature::SIZE]);

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct RewardSignatureHex(#[serde(with = "hex")] [u8; RewardSignature::SIZE]);

#[cfg(feature = "serde")]
impl Serialize for RewardSignature {
    #[inline]
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if serializer.is_human_readable() {
            RewardSignatureHex(self.0).serialize(serializer)
        } else {
            RewardSignatureBinary(self.0).serialize(serializer)
        }
    }
}

#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for RewardSignature {
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Self(if deserializer.is_human_readable() {
            RewardSignatureHex::deserialize(deserializer)?.0
        } else {
            RewardSignatureBinary::deserialize(deserializer)?.0
        }))
    }
}

impl AsRef<[u8]> for RewardSignature {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl RewardSignature {
    /// Reward signature size in bytes
    pub const SIZE: usize = 64;
}

/// Witness for chunk contained within a record.
#[derive(
    Copy,
    Clone,
    Eq,
    PartialEq,
    Hash,
    Deref,
    DerefMut,
    From,
    Into,
    Encode,
    Decode,
    TypeInfo,
    MaxEncodedLen,
    DecodeWithMemTracking,
)]
#[repr(transparent)]
pub struct ChunkWitness([u8; ChunkWitness::SIZE]);

impl fmt::Debug for ChunkWitness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", hex::encode(self.0))
    }
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct ChunkWitnessBinary(#[serde(with = "BigArray")] [u8; ChunkWitness::SIZE]);

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct ChunkWitnessHex(#[serde(with = "hex")] [u8; ChunkWitness::SIZE]);

#[cfg(feature = "serde")]
impl Serialize for ChunkWitness {
    #[inline]
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if serializer.is_human_readable() {
            ChunkWitnessHex(self.0).serialize(serializer)
        } else {
            ChunkWitnessBinary(self.0).serialize(serializer)
        }
    }
}

#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for ChunkWitness {
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Self(if deserializer.is_human_readable() {
            ChunkWitnessHex::deserialize(deserializer)?.0
        } else {
            ChunkWitnessBinary::deserialize(deserializer)?.0
        }))
    }
}

impl Default for ChunkWitness {
    #[inline]
    fn default() -> Self {
        Self([0; Self::SIZE])
    }
}

impl TryFrom<&[u8]> for ChunkWitness {
    type Error = TryFromSliceError;

    #[inline]
    fn try_from(slice: &[u8]) -> Result<Self, Self::Error> {
        <[u8; Self::SIZE]>::try_from(slice).map(Self)
    }
}

impl AsRef<[u8]> for ChunkWitness {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl AsMut<[u8]> for ChunkWitness {
    #[inline]
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl ChunkWitness {
    /// Size of chunk witness in bytes.
    pub const SIZE: usize = 48;
}

/// Proof-of-time verifier trait, used in abundance backports.
pub trait SolutionPotVerifier {
    /// Check whether proof created earlier is valid
    fn is_proof_valid(seed: &PosSeed, challenge_index: u32, proof: &PosProof) -> bool;
}

/// PoC-2: most sibling nodes in a live-set proof: four per band, at most
/// [`crate::data_slots::MAX_LIVE_SET_BANDS`] bands (60). Equal to the most that
/// [`crate::data_slots::verify_live_set_membership`] accepts, so decoding rejects exactly the
/// proofs that could never verify by their depth.
pub const MAX_LIVE_SET_PROOF_DEPTH: usize =
    crate::data_slots::MAX_LIVE_SET_BANDS * crate::data_slots::LIVE_SET_LEVELS_PER_BAND;

/// PoC-2: proof that a data segment is the `i`-th live segment of a live-set version (AIP-3
/// Sections 4a and 7): the leaf word holding the segment's bit, and the sibling of every node on
/// the path to the root, bottom-up, with their counts. Decoding rejects more than
/// [`MAX_LIVE_SET_PROOF_DEPTH`] siblings before reading them, so a consensus type never allocates
/// for an unbounded proof.
#[derive(Clone, Debug, Default, Eq, PartialEq, Encode, TypeInfo)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct LiveSetProof {
    /// Leaf word holding the segment's bit
    pub word: LiveSetWord,
    /// Sibling nodes, bottom-up
    pub siblings: Vec<LiveSetNode>,
}

impl LiveSetProof {
    /// Proof from its parts, at most [`MAX_LIVE_SET_PROOF_DEPTH`] siblings
    pub fn new(word: LiveSetWord, siblings: Vec<LiveSetNode>) -> Result<Self, &'static str> {
        if siblings.len() > MAX_LIVE_SET_PROOF_DEPTH {
            return Err("Live-set proof is deeper than MAX_LIVE_SET_PROOF_DEPTH");
        }
        Ok(Self { word, siblings })
    }
}

impl Decode for LiveSetProof {
    fn decode<I: Input>(input: &mut I) -> Result<Self, parity_scale_codec::Error> {
        let word = LiveSetWord::decode(input)?;
        let len = Compact::<u32>::decode(input)?.0 as usize;
        if len > MAX_LIVE_SET_PROOF_DEPTH {
            return Err("Live-set proof is deeper than MAX_LIVE_SET_PROOF_DEPTH".into());
        }
        let mut siblings = Vec::with_capacity(len);
        for _ in 0..len {
            siblings.push(LiveSetNode::decode(input)?);
        }
        Ok(Self { word, siblings })
    }
}

impl DecodeWithMemTracking for LiveSetProof {}

impl MaxEncodedLen for LiveSetProof {
    fn max_encoded_len() -> usize {
        LiveSetWord::max_encoded_len()
            + Compact::<u32>::max_encoded_len()
            + MAX_LIVE_SET_PROOF_DEPTH * LiveSetNode::max_encoded_len()
    }
}

#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for LiveSetProof {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Parts {
            word: LiveSetWord,
            siblings: Vec<LiveSetNode>,
        }
        let parts = Parts::deserialize(deserializer)?;
        Self::new(parts.word, parts.siblings).map_err(serde::de::Error::custom)
    }
}

/// PoC-2: what a solution from a data slot carries in addition to the history-slot fields
/// (AIP-3 Section 7).
///
/// History-slot solutions carry none. The verifier derives the proof-of-space seed from
/// `version` and the solution's record commitment, checks that the slot's target in live-set
/// version `version` is `data_segment` (by `live_set_proof` against that version's commitment), and that
/// the segment still counts for solutions.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct DataSlotWitness {
    /// Live-set version the slot was filled at
    pub version: u32,
    /// Length of the live list of that version
    pub live_set_len: u64,
    /// Proof that the data segment is the slot's target in that live set
    pub live_set_proof: LiveSetProof,
    /// The data segment the piece belongs to
    pub data_segment: DataSegmentIndex,
}

/// Farmer solution for slot challenge.
#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Solution<RewardAddress> {
    /// Public key of the farmer that created the solution
    pub public_key: PublicKey,
    /// Address for receiving block reward
    pub reward_address: RewardAddress,
    /// Index of the sector where solution was found
    pub sector_index: SectorIndex,
    /// Size of the blockchain history at time of sector creation
    pub history_size: HistorySize,
    /// Pieces offset within sector
    pub piece_offset: PieceOffset,
    /// Record commitment that can use used to verify that piece was included in blockchain history
    pub record_commitment: RecordCommitment,
    /// Witness for above record commitment
    pub record_witness: RecordWitness,
    /// Chunk at above offset
    pub chunk: ScalarBytes,
    /// Witness for above chunk
    pub chunk_witness: ChunkWitness,
    /// Proof of space for piece offset
    pub proof_of_space: PosProof,
    /// PoC-2: present if and only if the solution comes from a data slot (AIP-3 Section 7)
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub data_slot: Option<DataSlotWitness>,
}

impl<RewardAddressA> Solution<RewardAddressA> {
    /// Transform solution with one reward address type into solution with another compatible
    /// reward address type.
    pub fn into_reward_address_format<T, RewardAddressB>(self) -> Solution<RewardAddressB>
    where
        RewardAddressA: Into<T>,
        T: Into<RewardAddressB>,
    {
        let Solution {
            public_key,
            reward_address,
            sector_index,
            history_size,
            piece_offset,
            record_commitment,
            record_witness,
            chunk,
            chunk_witness,
            proof_of_space,
            data_slot,
        } = self;
        Solution {
            public_key,
            reward_address: Into::<T>::into(reward_address).into(),
            sector_index,
            history_size,
            piece_offset,
            record_commitment,
            record_witness,
            chunk,
            chunk_witness,
            proof_of_space,
            data_slot,
        }
    }
}

impl<RewardAddress> Solution<RewardAddress> {
    /// Dummy solution for the genesis block
    pub fn genesis_solution(public_key: PublicKey, reward_address: RewardAddress) -> Self {
        Self {
            public_key,
            reward_address,
            sector_index: 0,
            history_size: HistorySize::from(SegmentIndex::ZERO),
            piece_offset: PieceOffset::default(),
            record_commitment: RecordCommitment::default(),
            record_witness: RecordWitness::default(),
            chunk: ScalarBytes::default(),
            chunk_witness: ChunkWitness::default(),
            proof_of_space: PosProof::default(),
            data_slot: None,
        }
    }
}

/// Bidirectional distance metric implemented on top of subtraction
#[inline(always)]
pub fn bidirectional_distance<T: WrappingSub + Ord>(a: &T, b: &T) -> T {
    let diff = a.wrapping_sub(b);
    let diff2 = b.wrapping_sub(a);
    // Find smaller diff between 2 directions.
    diff.min(diff2)
}
