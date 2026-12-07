//! PoC-3 for AIP-2: the Bitcoin side of beacon challenges.
//!
//! - [`BtcHeader`]: the 80-byte Bitcoin block header, its hash, and its proof-of-work check.
//! - [`median_time_past`] and [`anchor_height`]: AIP-2 Section 3,
//!   `anchor(r) = the lowest height h with MTP(h) > T(r) − Δ`, used once it has `k` confirmations.
//! - [`check_anchor`]: the verifier's side, given the claimed anchor height.
//! - [`TimestampCommitment`]: the 72-byte `OP_RETURN` payload of AIP-2 Section 6.
//! - [`merkle_root_from_branch`] and [`Transaction`]: inclusion of a transaction in a Bitcoin
//!   block, and the reward output of a commitment transaction.
//! - [`Network`], [`check_header`] and [`retarget_bits`]: the rules a header must follow given
//!   its parent, for the runtime's header relay.
//!
//! Everything here is a pure function over header data, so the node's follower, the runtime's
//! header relay, and a light client or SNARK can share it.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

mod chain;
mod transaction;

pub use chain::{
    MAX_FUTURE_BLOCK_TIME, Network, ParentContext, RETARGET_INTERVAL, TARGET_TIMESPAN, U256,
    check_header, compact_from_target, header_work, retarget_bits, target_from_compact,
    work_from_target,
};
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sha2::{Digest, Sha256};
pub use transaction::{Transaction, TxOut};

/// AIP-2 `Δ`, the anchor lag, in seconds.
pub const ANCHOR_LAG_SECS: u64 = 4 * 3600;
/// AIP-2 `k`, the confirmations an anchor needs before a slot may use it.
pub const ANCHOR_CONFIRMATIONS: u32 = 3;
/// Number of timestamps in a median time past: the block and the 10 before it.
pub const MTP_SPAN: usize = 11;

/// Double SHA-256, as Bitcoin uses for block and transaction hashes (internal byte order).
pub fn sha256d(data: &[u8]) -> [u8; 32] {
    let first = Sha256::digest(data);
    Sha256::digest(first).into()
}

/// A Bitcoin block hash in internal byte order (the reverse of how explorers display it).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    DecodeWithMemTracking,
    MaxEncodedLen,
    TypeInfo,
)]
pub struct BlockHash(pub [u8; 32]);

impl BlockHash {
    /// The hash as explorers display it (byte-reversed).
    pub fn to_display_bytes(&self) -> [u8; 32] {
        let mut b = self.0;
        b.reverse();
        b
    }

    /// From the byte order explorers display.
    pub fn from_display_bytes(mut b: [u8; 32]) -> Self {
        b.reverse();
        Self(b)
    }
}

/// An anchor as carried in a block's pre-digest: height and hash (AIP-2 Section 5).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    MaxEncodedLen,
    TypeInfo,
)]
pub struct AnchorRef {
    /// Bitcoin height of the anchor.
    pub height: u32,
    /// Bitcoin block hash of the anchor.
    pub hash: BlockHash,
}

/// A Bitcoin block header.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    MaxEncodedLen,
    TypeInfo,
)]
pub struct BtcHeader {
    /// Block version.
    pub version: i32,
    /// Hash of the previous block.
    pub prev_blockhash: BlockHash,
    /// Merkle root of the block's transactions (internal byte order).
    pub merkle_root: [u8; 32],
    /// Block timestamp (seconds).
    pub time: u32,
    /// Compact target.
    pub bits: u32,
    /// Nonce.
    pub nonce: u32,
}

/// Errors of header and proof-of-work checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// `bits` does not encode a valid positive target, or one above the network's limit.
    InvalidBits,
    /// The hash is above the target.
    InsufficientWork,
    /// Version below the network's minimum.
    BadVersion,
    /// Bits are not what the parent and retargeting require.
    BadBits,
    /// Timestamp not above the parent's median time past.
    TimeTooOld,
    /// Timestamp more than [`MAX_FUTURE_BLOCK_TIME`] ahead of the verifier's clock.
    TimeTooNew,
}

impl BtcHeader {
    /// Size of a serialized header.
    pub const SIZE: usize = 80;

    /// Parses the 80-byte consensus serialization.
    pub fn from_bytes(b: &[u8; Self::SIZE]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut prev = [0u8; 32];
        prev.copy_from_slice(&b[4..36]);
        let mut merkle_root = [0u8; 32];
        merkle_root.copy_from_slice(&b[36..68]);
        Self {
            version: u32_at(0) as i32,
            prev_blockhash: BlockHash(prev),
            merkle_root,
            time: u32_at(68),
            bits: u32_at(72),
            nonce: u32_at(76),
        }
    }

    /// The 80-byte consensus serialization.
    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&self.version.to_le_bytes());
        b[4..36].copy_from_slice(&self.prev_blockhash.0);
        b[36..68].copy_from_slice(&self.merkle_root);
        b[68..72].copy_from_slice(&self.time.to_le_bytes());
        b[72..76].copy_from_slice(&self.bits.to_le_bytes());
        b[76..80].copy_from_slice(&self.nonce.to_le_bytes());
        b
    }

    /// The block hash.
    pub fn block_hash(&self) -> BlockHash {
        BlockHash(sha256d(&self.to_bytes()))
    }

    /// Checks that the hash is at or below the target encoded in `bits`. It does not check that
    /// `bits` is the right difficulty for the height; that needs the retarget history.
    pub fn check_pow(&self) -> Result<(), HeaderError> {
        let target = target_from_bits(self.bits).ok_or(HeaderError::InvalidBits)?;
        // Compare as big-endian numbers: the hash in internal order is little-endian.
        let hash = self.block_hash().to_display_bytes();
        if hash <= target {
            Ok(())
        } else {
            Err(HeaderError::InsufficientWork)
        }
    }
}

/// The 256-bit target encoded by compact `bits`, as big-endian bytes. `None` if negative, zero,
/// or overflowing. [`target_from_compact`] is the same as a number.
pub fn target_from_bits(bits: u32) -> Option<[u8; 32]> {
    let exponent = (bits >> 24) as usize;
    let mantissa = bits & 0x007f_ffff;
    if bits & 0x0080_0000 != 0 || mantissa == 0 {
        return None;
    }
    let mut target = [0u8; 32];
    let m = mantissa.to_be_bytes(); // m[0] == 0
    for (i, byte) in m[1..].iter().enumerate() {
        // byte i of the 3-byte mantissa sits at position exponent - 1 - i from the right
        let pos_from_right = exponent as isize - 1 - i as isize;
        if pos_from_right < 0 {
            continue;
        }
        if pos_from_right >= 32 {
            if *byte != 0 {
                return None;
            }
            continue;
        }
        target[31 - pos_from_right as usize] = *byte;
    }
    if target == [0u8; 32] {
        None
    } else {
        Some(target)
    }
}

/// Median of exactly [`MTP_SPAN`] timestamps (Bitcoin's median time past, the median of a
/// block's timestamp and the 10 before it).
pub fn median_time_past(times: &[u32; MTP_SPAN]) -> u32 {
    let mut t = *times;
    t.sort_unstable();
    t[MTP_SPAN / 2]
}

/// Median times past for `times[i]` with `i ≥ 10`: element `j` of the result is the MTP of the
/// header at index `j + 10`.
pub fn median_times_past(times: &[u32]) -> impl Iterator<Item = u32> + '_ {
    times.windows(MTP_SPAN).map(|w| {
        let mut a = [0u32; MTP_SPAN];
        a.copy_from_slice(w);
        median_time_past(&a)
    })
}

/// A contiguous run of the best Bitcoin chain's median times past, starting at `first_height`.
#[derive(Debug, Clone, Copy)]
pub struct MtpWindow<'a> {
    /// Height of `mtps[0]`.
    pub first_height: u32,
    /// MTP of each height from `first_height` on. Must be non-decreasing, which Bitcoin's
    /// consensus rules guarantee (a block's time must exceed its parent's MTP).
    pub mtps: &'a [u32],
}

/// Result of looking up an anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorLookup {
    /// The anchor exists at this height and has at least `k` confirmations.
    Usable(u32),
    /// The anchor exists at this height but has fewer than `k` confirmations: the slot waits.
    Unconfirmed(u32),
    /// No block in the window crosses `T(r) − Δ` yet: the slot waits for Bitcoin.
    NotYet,
    /// The window starts above the anchor, so the lowest crossing height is not determined.
    /// The caller needs older headers.
    WindowTooShort,
}

/// AIP-2's anchor rule: the lowest height `h` with `MTP(h) > t_round − delta`, usable once the
/// window's tip is at least `k − 1` blocks above it (`k` confirmations, counting the anchor).
///
/// `t_round` is `T(r)`, the start of the first slot that uses round `r`.
pub fn anchor_height(window: MtpWindow<'_>, t_round: u64, delta: u64, k: u32) -> AnchorLookup {
    let threshold = t_round.saturating_sub(delta);
    // first index whose MTP exceeds the threshold (MTPs are non-decreasing)
    let i = window.mtps.partition_point(|&m| u64::from(m) <= threshold);
    if i == 0 {
        return AnchorLookup::WindowTooShort;
    }
    if i == window.mtps.len() {
        return AnchorLookup::NotYet;
    }
    let height = window.first_height + i as u32;
    let tip = window.first_height + window.mtps.len() as u32 - 1;
    if tip + 1 >= height + k {
        AnchorLookup::Usable(height)
    } else {
        AnchorLookup::Unconfirmed(height)
    }
}

/// Why a claimed anchor is not the anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorError {
    /// The window does not contain the claimed height and the one below it.
    NotInWindow,
    /// `MTP(h) ≤ T − Δ`: the claimed block does not cross the threshold.
    DoesNotCross,
    /// `MTP(h − 1) > T − Δ`: a lower block already crosses, so the claim is not the lowest.
    NotLowest,
    /// Fewer than `k` confirmations in the window.
    Unconfirmed,
}

/// Verifier's check of a claimed anchor height. With `require_confirmations` false, the
/// confirmation condition is skipped, as for archived blocks (fork design, Section 7).
pub fn check_anchor(
    window: MtpWindow<'_>,
    claimed: u32,
    t_round: u64,
    delta: u64,
    k: u32,
    require_confirmations: bool,
) -> Result<(), AnchorError> {
    let threshold = t_round.saturating_sub(delta);
    if claimed <= window.first_height {
        return Err(AnchorError::NotInWindow);
    }
    let i = (claimed - window.first_height) as usize;
    if i >= window.mtps.len() {
        return Err(AnchorError::NotInWindow);
    }
    if u64::from(window.mtps[i]) <= threshold {
        return Err(AnchorError::DoesNotCross);
    }
    if u64::from(window.mtps[i - 1]) > threshold {
        return Err(AnchorError::NotLowest);
    }
    if require_confirmations && window.mtps.len() - i < k as usize {
        return Err(AnchorError::Unconfirmed);
    }
    Ok(())
}

/// Magic bytes at the start of a timestamp commitment.
pub const COMMITMENT_MAGIC: [u8; 4] = *b"AIP2";
/// `OP_RETURN`.
const OP_RETURN: u8 = 0x6a;
/// Push of the next 72 bytes (any push of 1–75 bytes is the length itself).
const OP_PUSHBYTES_72: u8 = 72;

/// AIP-2 Section 6: one era's commitment, carried in a 72-byte `OP_RETURN`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    MaxEncodedLen,
    TypeInfo,
)]
pub struct TimestampCommitment {
    /// First 4 bytes of the Autonomys genesis hash.
    pub genesis_prefix: [u8; 4],
    /// The committed block's number (the era's last block, at the archiving point).
    pub block_number: u64,
    /// The committed block's hash.
    pub block_hash: [u8; 32],
    /// First 24 bytes of the hash of the latest archived segment header at that block.
    pub segment_header_prefix: [u8; 24],
}

impl TimestampCommitment {
    /// Payload size.
    pub const SIZE: usize = 72;

    /// The 72-byte payload: magic, genesis prefix, block number (little-endian), block hash,
    /// segment header hash prefix.
    pub fn to_payload(&self) -> [u8; Self::SIZE] {
        let mut b = [0u8; Self::SIZE];
        b[0..4].copy_from_slice(&COMMITMENT_MAGIC);
        b[4..8].copy_from_slice(&self.genesis_prefix);
        b[8..16].copy_from_slice(&self.block_number.to_le_bytes());
        b[16..48].copy_from_slice(&self.block_hash);
        b[48..72].copy_from_slice(&self.segment_header_prefix);
        b
    }

    /// Parses a payload; `None` without the magic.
    pub fn from_payload(b: &[u8; Self::SIZE]) -> Option<Self> {
        if b[0..4] != COMMITMENT_MAGIC {
            return None;
        }
        let mut genesis_prefix = [0u8; 4];
        genesis_prefix.copy_from_slice(&b[4..8]);
        let mut number = [0u8; 8];
        number.copy_from_slice(&b[8..16]);
        let mut block_hash = [0u8; 32];
        block_hash.copy_from_slice(&b[16..48]);
        let mut segment_header_prefix = [0u8; 24];
        segment_header_prefix.copy_from_slice(&b[48..72]);
        Some(Self {
            genesis_prefix,
            block_number: u64::from_le_bytes(number),
            block_hash,
            segment_header_prefix,
        })
    }

    /// The output script: `OP_RETURN <72 bytes>` (74 bytes).
    pub fn to_script(&self) -> [u8; Self::SIZE + 2] {
        let mut s = [0u8; Self::SIZE + 2];
        s[0] = OP_RETURN;
        s[1] = OP_PUSHBYTES_72;
        s[2..].copy_from_slice(&self.to_payload());
        s
    }

    /// Parses an output script; `None` unless it is exactly `OP_RETURN <72-byte commitment>`.
    pub fn from_script(script: &[u8]) -> Option<Self> {
        if script.len() != Self::SIZE + 2 || script[0] != OP_RETURN || script[1] != OP_PUSHBYTES_72
        {
            return None;
        }
        let mut p = [0u8; Self::SIZE];
        p.copy_from_slice(&script[2..]);
        Self::from_payload(&p)
    }
}

/// Longest Merkle branch accepted: enough for 2^32 transactions.
pub const MAX_MERKLE_DEPTH: usize = 32;

/// The Merkle root implied by a transaction id (internal byte order), its index in the block,
/// and the sibling hashes from the leaf up, as Bitcoin computes it. `None` if the branch is
/// longer than [`MAX_MERKLE_DEPTH`] or does not use every bit of `index`.
///
/// Callers must also check that the leaf is not a 64-byte transaction, which could be an inner
/// node ([`Transaction::is_ambiguous`], CVE-2017-12842).
pub fn merkle_root_from_branch(
    txid: [u8; 32],
    mut index: u32,
    branch: &[[u8; 32]],
) -> Option<[u8; 32]> {
    if branch.len() > MAX_MERKLE_DEPTH {
        return None;
    }
    let mut h = txid;
    let mut buf = [0u8; 64];
    for sibling in branch {
        if index & 1 == 0 {
            buf[..32].copy_from_slice(&h);
            buf[32..].copy_from_slice(sibling);
        } else {
            buf[..32].copy_from_slice(sibling);
            buf[32..].copy_from_slice(&h);
        }
        h = sha256d(&buf);
        index >>= 1;
    }
    (index == 0).then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_decoding() {
        // Genesis difficulty: 0x1d00ffff = 0x00000000ffff0000...
        let t = target_from_bits(0x1d00ffff).unwrap();
        assert_eq!(&t[..6], &[0, 0, 0, 0, 0xff, 0xff]);
        assert!(t[6..].iter().all(|&b| b == 0));
        assert_eq!(target_from_bits(0x0480_0000), None); // negative
        assert_eq!(target_from_bits(0x0300_0000), None); // zero
        assert_eq!(target_from_bits(0xff12_3456), None); // overflow
        // Small exponent drops low bytes: 0x01003456 -> 0x00
        assert_eq!(target_from_bits(0x0100_3456), None);
        let t = target_from_bits(0x0112_3456).unwrap();
        assert_eq!(t[31], 0x12);
    }

    #[test]
    fn anchor_rule_basics() {
        // heights 100..=109 with MTPs 10, 20, ..., 100
        let mtps: [u32; 10] = core::array::from_fn(|i| 10 * (i as u32 + 1));
        let w = MtpWindow {
            first_height: 100,
            mtps: &mtps,
        };
        // T − Δ = 35: lowest MTP > 35 is 40 at height 103; tip 109 gives 7 confirmations
        assert_eq!(anchor_height(w, 35 + 5, 5, 3), AnchorLookup::Usable(103));
        // T − Δ = 85: crossing at 108 (MTP 90), tip 109: 2 confirmations
        assert_eq!(anchor_height(w, 85, 0, 3), AnchorLookup::Unconfirmed(108));
        assert_eq!(anchor_height(w, 85, 0, 2), AnchorLookup::Usable(108));
        // T − Δ = 100: nothing crosses yet
        assert_eq!(anchor_height(w, 100, 0, 3), AnchorLookup::NotYet);
        // T − Δ = 5: already crossed at the window's first height
        assert_eq!(anchor_height(w, 5, 0, 3), AnchorLookup::WindowTooShort);
        // equal MTPs: the lowest crossing height is chosen
        let mtps = [10, 20, 20, 20, 30, 40];
        let w = MtpWindow {
            first_height: 0,
            mtps: &mtps,
        };
        assert_eq!(anchor_height(w, 15, 0, 1), AnchorLookup::Usable(1));
        assert_eq!(check_anchor(w, 1, 15, 0, 1, true), Ok(()));
        assert_eq!(
            check_anchor(w, 2, 15, 0, 1, true),
            Err(AnchorError::NotLowest)
        );
        assert_eq!(
            check_anchor(w, 4, 25, 0, 3, true),
            Err(AnchorError::Unconfirmed)
        );
        assert_eq!(check_anchor(w, 4, 25, 0, 3, false), Ok(()));
        assert_eq!(
            check_anchor(w, 4, 35, 0, 1, true),
            Err(AnchorError::DoesNotCross)
        );
        assert_eq!(
            check_anchor(w, 0, 5, 0, 1, true),
            Err(AnchorError::NotInWindow)
        );
    }

    #[test]
    fn commitment_round_trip() {
        let c = TimestampCommitment {
            genesis_prefix: [1, 2, 3, 4],
            block_number: 10_708_888,
            block_hash: [7u8; 32],
            segment_header_prefix: [9u8; 24],
        };
        let s = c.to_script();
        assert_eq!(s.len(), 74);
        assert_eq!(&s[..6], &[0x6a, 72, b'A', b'I', b'P', b'2']);
        assert_eq!(TimestampCommitment::from_script(&s), Some(c));
        let mut bad = s;
        bad[2] = b'X';
        assert_eq!(TimestampCommitment::from_script(&bad), None);
        assert_eq!(TimestampCommitment::from_script(&s[..73]), None);
    }

    #[test]
    fn merkle_branch() {
        // Four leaves; check every index against a directly computed root.
        let leaves: [[u8; 32]; 4] = core::array::from_fn(|i| [i as u8 + 1; 32]);
        let pair = |a: &[u8; 32], b: &[u8; 32]| {
            let mut buf = [0u8; 64];
            buf[..32].copy_from_slice(a);
            buf[32..].copy_from_slice(b);
            sha256d(&buf)
        };
        let n01 = pair(&leaves[0], &leaves[1]);
        let n23 = pair(&leaves[2], &leaves[3]);
        let root = pair(&n01, &n23);
        assert_eq!(
            merkle_root_from_branch(leaves[0], 0, &[leaves[1], n23]),
            Some(root)
        );
        assert_eq!(
            merkle_root_from_branch(leaves[1], 1, &[leaves[0], n23]),
            Some(root)
        );
        assert_eq!(
            merkle_root_from_branch(leaves[2], 2, &[leaves[3], n01]),
            Some(root)
        );
        assert_eq!(
            merkle_root_from_branch(leaves[3], 3, &[leaves[2], n01]),
            Some(root)
        );
        assert_ne!(
            merkle_root_from_branch(leaves[3], 2, &[leaves[2], n01]),
            Some(root)
        );
        // Index bits beyond the branch
        assert_eq!(
            merkle_root_from_branch(leaves[3], 7, &[leaves[2], n01]),
            None
        );
    }
}
