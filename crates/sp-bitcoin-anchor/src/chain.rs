//! Header-chain rules: network parameters, targets and work, difficulty retargeting, and the
//! checks a Bitcoin node applies to a header given its parent.

use crate::{BtcHeader, HeaderError, MTP_SPAN, median_time_past};
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
pub use primitive_types::U256;
use scale_info::TypeInfo;

/// Blocks between difficulty adjustments.
pub const RETARGET_INTERVAL: u32 = 2_016;

/// Intended duration of [`RETARGET_INTERVAL`] blocks, in seconds.
pub const TARGET_TIMESPAN: u32 = 14 * 24 * 60 * 60;

/// How far ahead of the verifier's clock a header's timestamp may be, in seconds.
pub const MAX_FUTURE_BLOCK_TIME: u32 = 2 * 60 * 60;

/// Which Bitcoin rules headers follow.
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Network {
    /// Bitcoin mainnet
    Mainnet,
    /// Regression test: highest allowed target and no retargeting, for tests that mine their own
    /// headers
    Regtest,
}

impl Network {
    /// Highest target a header may have.
    pub fn pow_limit(self) -> U256 {
        match self {
            // 0x00000000ffff...ff
            Network::Mainnet => U256::MAX >> 32,
            // 0x7fffff00...00
            Network::Regtest => U256::from(0x7f_ffffu32) << 232,
        }
    }

    /// Whether the target is recomputed every [`RETARGET_INTERVAL`] blocks.
    pub fn retargets(self) -> bool {
        matches!(self, Network::Mainnet)
    }

    /// Lowest version a header may have. Every mainnet header since BIP 65 (height 388,381) has
    /// version 4 or more, and a relay's checkpoint is far above that.
    pub fn min_version(self) -> i32 {
        match self {
            Network::Mainnet => 4,
            Network::Regtest => 1,
        }
    }

    /// Whether the header's hash is at most its target, and its target at most this network's
    /// limit.
    pub fn check_pow(self, header: &BtcHeader) -> Result<(), HeaderError> {
        let target = target_from_compact(header.bits).ok_or(HeaderError::InvalidBits)?;
        if target > self.pow_limit() {
            return Err(HeaderError::InvalidBits);
        }
        if U256::from_little_endian(&header.block_hash().0) <= target {
            Ok(())
        } else {
            Err(HeaderError::InsufficientWork)
        }
    }
}

/// Target encoded by `bits`, as Bitcoin Core's `SetCompact`. `None` for negative, overflowing or
/// zero targets, which no valid header has.
pub fn target_from_compact(bits: u32) -> Option<U256> {
    let size = bits >> 24;
    let word = bits & 0x007f_ffff;
    if word == 0 || bits & 0x0080_0000 != 0 {
        return None;
    }
    if size > 34 || (word > 0xff && size > 33) || (word > 0xffff && size > 32) {
        return None;
    }
    let target = if size <= 3 {
        U256::from(word >> (8 * (3 - size)))
    } else {
        U256::from(word) << (8 * (size - 3))
    };
    (!target.is_zero()).then_some(target)
}

/// Compact form of `target`, as Bitcoin Core's `GetCompact`.
pub fn compact_from_target(target: U256) -> u32 {
    let mut size = target.bits().div_ceil(8) as u32;
    let mut compact = if size <= 3 {
        (target.low_u64() << (8 * (3 - size))) as u32
    } else {
        (target >> (8 * (size - 3))).low_u32()
    };
    // The sign bit would be set: use one more byte of size
    if compact & 0x0080_0000 != 0 {
        compact >>= 8;
        size += 1;
    }
    compact | (size << 24)
}

/// Expected number of hashes to find a block at a non-zero `target`: `2^256 / (target + 1)`.
pub fn work_from_target(target: U256) -> U256 {
    (!target / (target + U256::one())) + U256::one()
}

/// Work of a header: [`work_from_target`] of its target, zero if its bits are invalid.
pub fn header_work(header: &BtcHeader) -> U256 {
    target_from_compact(header.bits)
        .map(work_from_target)
        .unwrap_or_default()
}

/// Bits a header at a retarget height must have, as Bitcoin Core's
/// `CalculateNextWorkRequired`: the previous target scaled by how long the previous
/// [`RETARGET_INTERVAL`] blocks took, by at most a factor of 4 either way.
pub fn retarget_bits(
    network: Network,
    parent_bits: u32,
    parent_time: u32,
    epoch_start_time: u32,
) -> u32 {
    if !network.retargets() {
        return parent_bits;
    }
    let timespan = (i64::from(parent_time) - i64::from(epoch_start_time)).clamp(
        i64::from(TARGET_TIMESPAN / 4),
        i64::from(TARGET_TIMESPAN) * 4,
    ) as u64;
    let pow_limit = network.pow_limit();
    let Some(target) = target_from_compact(parent_bits) else {
        return compact_from_target(pow_limit);
    };
    // The target is at most 2^224 and the factor below 2^23: no overflow
    let new = target * U256::from(timespan) / U256::from(TARGET_TIMESPAN);
    compact_from_target(new.min(pow_limit))
}

/// What a verifier keeps of a header to check its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParentContext {
    /// Height of the parent
    pub height: u32,
    /// The parent's bits
    pub bits: u32,
    /// Timestamp of the first block of the parent's retarget period
    pub epoch_start_time: u32,
    /// Timestamps of the parent and the ten blocks before it, oldest first
    pub recent_times: [u32; MTP_SPAN],
}

/// Check `header` as the child of `parent`, against the verifier's clock `now` (seconds): the
/// version, the bits retargeting requires, proof of work, a timestamp above the parent's median
/// time past and at most [`MAX_FUTURE_BLOCK_TIME`] ahead of `now`. The caller checks that
/// `header.prev_blockhash` is the parent's hash.
pub fn check_header(
    network: Network,
    header: &BtcHeader,
    parent: &ParentContext,
    now: u32,
) -> Result<(), HeaderError> {
    if header.version < network.min_version() {
        return Err(HeaderError::BadVersion);
    }
    let height = parent.height + 1;
    let parent_time = parent.recent_times[MTP_SPAN - 1];
    let expected_bits = if height.is_multiple_of(RETARGET_INTERVAL) {
        retarget_bits(network, parent.bits, parent_time, parent.epoch_start_time)
    } else {
        parent.bits
    };
    if header.bits != expected_bits {
        return Err(HeaderError::BadBits);
    }
    network.check_pow(header)?;
    if header.time <= median_time_past(&parent.recent_times) {
        return Err(HeaderError::TimeTooOld);
    }
    if header.time > now.saturating_add(MAX_FUTURE_BLOCK_TIME) {
        return Err(HeaderError::TimeTooNew);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_round_trip() {
        for bits in [0x1d00ffff, 0x1703a30c, 0x207fffff, 0x0312_3456, 0x0500_8000] {
            let target = target_from_compact(bits).unwrap();
            assert_eq!(compact_from_target(target), bits, "{bits:#x}");
        }
        assert_eq!(target_from_compact(0x0480_0000), None);
        assert_eq!(target_from_compact(0x0100_3456), None);
        assert_eq!(target_from_compact(0xff12_3456), None);
        assert_eq!(
            target_from_compact(0x1d00ffff).unwrap().to_big_endian(),
            crate::target_from_bits(0x1d00ffff).unwrap()
        );
    }

    #[test]
    fn work() {
        // Difficulty 1: 2^256 / (0xffff·2^208 + 1) = 0x100010001
        let target = target_from_compact(0x1d00ffff).unwrap();
        assert_eq!(work_from_target(target), U256::from(0x1_0001_0001u64));
    }

    #[test]
    fn retarget_clamps() {
        let n = Network::Mainnet;
        // Exactly on schedule: unchanged
        assert_eq!(retarget_bits(n, 0x1d00ffff, TARGET_TIMESPAN, 0), 0x1d00ffff);
        // Four times too slow, at the limit already: stays at the limit
        assert_eq!(
            retarget_bits(n, 0x1d00ffff, 10 * TARGET_TIMESPAN, 0),
            0x1d00ffff
        );
        // Far too fast: a quarter of the target
        assert_eq!(retarget_bits(n, 0x1d00ffff, 1, 0), 0x1c3fffc0);
        // Regtest never retargets
        assert_eq!(
            retarget_bits(Network::Regtest, 0x207fffff, 1, 0),
            0x207fffff
        );
    }
}
