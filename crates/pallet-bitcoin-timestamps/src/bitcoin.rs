//! Bitcoin consensus pieces the pallet needs: headers, proof of work and its retargeting, median
//! time past, transactions, Merkle branches, and the AIP-2 commitment output.
//!
//! Hashes are in Bitcoin's internal byte order (as they are hashed), not the reversed order block
//! explorers display.

use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use serde::{Deserialize, Serialize};
use sp_core::U256;
use sp_std::vec::Vec;

/// A double SHA-256 hash, internal byte order.
pub type Hash256 = [u8; 32];

/// Size of a serialized header.
pub const HEADER_SIZE: usize = 80;

/// Blocks between difficulty adjustments.
pub const RETARGET_INTERVAL: u32 = 2_016;

/// Intended duration of `RETARGET_INTERVAL` blocks, in seconds.
pub const TARGET_TIMESPAN: u32 = 14 * 24 * 60 * 60;

/// Blocks whose timestamps give the median time past: a block and the ten before it.
pub const MEDIAN_TIME_SPAN: usize = 11;

/// How far ahead of the verifier's clock a header's timestamp may be, in seconds.
pub const MAX_FUTURE_BLOCK_TIME: u32 = 2 * 60 * 60;

/// Size of the AIP-2 commitment (AIP-2 Section 6).
pub const COMMITMENT_SIZE: usize = 72;

/// First bytes of the AIP-2 commitment.
pub const COMMITMENT_MAGIC: [u8; 4] = *b"AIP2";

/// Largest Merkle branch accepted: enough for 2^32 transactions.
pub const MAX_MERKLE_DEPTH: usize = 32;

/// Double SHA-256.
pub fn sha256d(data: &[u8]) -> Hash256 {
    sp_io::hashing::sha2_256(&sp_io::hashing::sha2_256(data))
}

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
    Serialize,
    Deserialize,
)]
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

    fn retargets(self) -> bool {
        matches!(self, Network::Mainnet)
    }

    /// Lowest version a header may have. Every mainnet header since BIP 65 (height 388,381) has
    /// version 4 or more, and checkpoints are far above that.
    fn min_version(self) -> i32 {
        match self {
            Network::Mainnet => 4,
            Network::Regtest => 1,
        }
    }
}

/// The fields of a block header.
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
pub struct BlockHeader {
    /// Version
    pub version: i32,
    /// Hash of the previous block
    pub prev_block_hash: Hash256,
    /// Merkle root of the transactions
    pub merkle_root: Hash256,
    /// Timestamp, seconds since the Unix epoch
    pub time: u32,
    /// Target in compact form
    pub bits: u32,
    /// Nonce
    pub nonce: u32,
}

impl BlockHeader {
    /// Parse the 80-byte serialization.
    pub fn decode_raw(raw: &[u8; HEADER_SIZE]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().expect("4 bytes; qed"));
        let hash_at = |i: usize| -> Hash256 { raw[i..i + 32].try_into().expect("32 bytes; qed") };
        Self {
            version: u32_at(0) as i32,
            prev_block_hash: hash_at(4),
            merkle_root: hash_at(36),
            time: u32_at(68),
            bits: u32_at(72),
            nonce: u32_at(76),
        }
    }

    /// The 80-byte serialization.
    pub fn encode_raw(&self) -> [u8; HEADER_SIZE] {
        let mut raw = [0u8; HEADER_SIZE];
        raw[0..4].copy_from_slice(&self.version.to_le_bytes());
        raw[4..36].copy_from_slice(&self.prev_block_hash);
        raw[36..68].copy_from_slice(&self.merkle_root);
        raw[68..72].copy_from_slice(&self.time.to_le_bytes());
        raw[72..76].copy_from_slice(&self.bits.to_le_bytes());
        raw[76..80].copy_from_slice(&self.nonce.to_le_bytes());
        raw
    }

    /// Block hash.
    pub fn hash(&self) -> Hash256 {
        sha256d(&self.encode_raw())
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
    Some(if size <= 3 {
        U256::from(word >> (8 * (3 - size)))
    } else {
        U256::from(word) << (8 * (size - 3))
    })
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

/// Expected number of hashes to find a block at `target`: `2^256 / (target + 1)`.
pub fn work_from_target(target: U256) -> U256 {
    (!target / (target + U256::one())) + U256::one()
}

/// Bits a header at a retarget height must have, as Bitcoin Core's
/// `CalculateNextWorkRequired`: the previous target scaled by how long the previous
/// `RETARGET_INTERVAL` blocks took, by at most a factor of 4 either way.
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

/// Median of the timestamps of a block and the ten before it (fewer only near a checkpoint,
/// which the pallet never allows).
pub fn median_time_past(times: &[u32; MEDIAN_TIME_SPAN]) -> u32 {
    let mut sorted = *times;
    sorted.sort_unstable();
    sorted[MEDIAN_TIME_SPAN / 2]
}

/// Why a header does not follow its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// Version below the network's minimum
    BadVersion,
    /// Bits are not what the parent and retargeting require
    BadBits,
    /// The hash is above the target
    InsufficientWork,
    /// Timestamp not above the parent's median time past
    TimeTooOld,
    /// Timestamp more than two hours ahead of the verifier's clock
    TimeTooNew,
}

/// What the pallet keeps of a header to validate its children.
pub struct ParentContext {
    /// Height of the parent
    pub height: u32,
    /// The parent's bits
    pub bits: u32,
    /// Timestamp of the first block of the parent's retarget period
    pub epoch_start_time: u32,
    /// Timestamps of the parent and the ten blocks before it, oldest first
    pub recent_times: [u32; MEDIAN_TIME_SPAN],
}

/// Check `header` as the child of `parent`, against the verifier's clock `now` (seconds). The
/// caller checks that `header.prev_block_hash` is the parent's hash.
pub fn check_header(
    network: Network,
    header: &BlockHeader,
    parent: &ParentContext,
    now: u32,
) -> Result<(), HeaderError> {
    if header.version < network.min_version() {
        return Err(HeaderError::BadVersion);
    }
    let height = parent.height + 1;
    let parent_time = parent.recent_times[MEDIAN_TIME_SPAN - 1];
    let expected_bits = if height.is_multiple_of(RETARGET_INTERVAL) {
        retarget_bits(network, parent.bits, parent_time, parent.epoch_start_time)
    } else {
        parent.bits
    };
    if header.bits != expected_bits {
        return Err(HeaderError::BadBits);
    }
    if !has_proof_of_work(network, header) {
        return Err(HeaderError::InsufficientWork);
    }
    if header.time <= median_time_past(&parent.recent_times) {
        return Err(HeaderError::TimeTooOld);
    }
    if header.time > now.saturating_add(MAX_FUTURE_BLOCK_TIME) {
        return Err(HeaderError::TimeTooNew);
    }
    Ok(())
}

/// Whether the header's hash is at most its target, and its target at most the network's limit.
pub fn has_proof_of_work(network: Network, header: &BlockHeader) -> bool {
    target_from_compact(header.bits).is_some_and(|target| {
        target <= network.pow_limit() && U256::from_little_endian(&header.hash()) <= target
    })
}

/// A transaction output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxOut {
    /// Value in satoshis
    pub value: u64,
    /// Locking script
    pub script_pubkey: Vec<u8>,
}

/// A parsed transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    /// Hash of the serialization without witnesses: what the block's Merkle tree commits to
    pub txid: Hash256,
    /// Size of the serialization without witnesses
    pub stripped_size: usize,
    /// Outputs
    pub outputs: Vec<TxOut>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// Bitcoin's `CompactSize`, minimally encoded, bounded by what is left to read.
    fn compact_size(&mut self) -> Option<usize> {
        let value = match self.u8()? {
            n @ 0..=0xfc => u64::from(n),
            0xfd => {
                let v = u64::from(u16::from_le_bytes(self.take(2)?.try_into().ok()?));
                (v >= 0xfd).then_some(v)?
            }
            0xfe => {
                let v = u64::from(u32::from_le_bytes(self.take(4)?.try_into().ok()?));
                (v > 0xffff).then_some(v)?
            }
            0xff => {
                let v = self.u64()?;
                (v > 0xffff_ffff).then_some(v)?
            }
        };
        // No count or length can exceed the bytes left
        (value <= (self.data.len() - self.pos) as u64).then_some(value as usize)
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.compact_size()?;
        self.take(len)
    }
}

/// Parse a serialized transaction, with or without witnesses (BIP 144).
pub fn parse_transaction(raw: &[u8]) -> Option<Transaction> {
    let mut r = Reader { data: raw, pos: 0 };
    r.take(4)?;
    let segwit = raw.get(4..6) == Some(&[0x00, 0x01]);
    if segwit {
        r.take(2)?;
    }
    let body_start = r.pos;
    let inputs = r.compact_size()?;
    if inputs == 0 {
        return None;
    }
    for _ in 0..inputs {
        r.take(36)?;
        r.bytes()?;
        r.take(4)?;
    }
    let output_count = r.compact_size()?;
    let mut outputs = Vec::with_capacity(output_count.min(raw.len() / 9));
    for _ in 0..output_count {
        let value = r.u64()?;
        let script_pubkey = r.bytes()?.to_vec();
        outputs.push(TxOut {
            value,
            script_pubkey,
        });
    }
    let body_end = r.pos;
    if segwit {
        let mut any_witness = false;
        for _ in 0..inputs {
            let items = r.compact_size()?;
            any_witness |= items > 0;
            for _ in 0..items {
                r.bytes()?;
            }
        }
        // BIP 144: the extended form is only for transactions with witnesses
        if !any_witness {
            return None;
        }
    }
    let lock_time = r.take(4)?;
    if r.pos != raw.len() {
        return None;
    }
    let mut stripped = Vec::with_capacity(4 + (body_end - body_start) + 4);
    stripped.extend_from_slice(&raw[..4]);
    stripped.extend_from_slice(&raw[body_start..body_end]);
    stripped.extend_from_slice(lock_time);
    Some(Transaction {
        txid: sha256d(&stripped),
        stripped_size: stripped.len(),
        outputs,
    })
}

/// Merkle root reached from `txid` at `index` through `branch` (siblings from the leaf up). `None`
/// if the branch is too long or does not use every bit of `index`.
pub fn merkle_root_from_branch(
    txid: &Hash256,
    mut index: u32,
    branch: &[Hash256],
) -> Option<Hash256> {
    if branch.len() > MAX_MERKLE_DEPTH {
        return None;
    }
    let mut node = *txid;
    let mut pair = [0u8; 64];
    for sibling in branch {
        if index & 1 == 1 {
            pair[..32].copy_from_slice(sibling);
            pair[32..].copy_from_slice(&node);
        } else {
            pair[..32].copy_from_slice(&node);
            pair[32..].copy_from_slice(sibling);
        }
        node = sha256d(&pair);
        index >>= 1;
    }
    (index == 0).then_some(node)
}

/// The AIP-2 commitment to an era (AIP-2 Section 6): 72 bytes in an `OP_RETURN` output.
#[derive(
    Debug, Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub struct Commitment {
    /// First 4 bytes of the Autonomys genesis hash
    pub genesis_prefix: [u8; 4],
    /// Number of the era's last block
    pub block_number: u64,
    /// Hash of the era's last block
    pub block_hash: [u8; 32],
    /// First 24 bytes of the hash of the latest archived segment header at that block (zeros if
    /// none)
    pub segment_header_prefix: [u8; 24],
}

impl Commitment {
    /// The 72 bytes: magic `AIP2`, genesis prefix, block number (little-endian), block hash,
    /// segment header prefix.
    pub fn to_bytes(&self) -> [u8; COMMITMENT_SIZE] {
        let mut out = [0u8; COMMITMENT_SIZE];
        out[0..4].copy_from_slice(&COMMITMENT_MAGIC);
        out[4..8].copy_from_slice(&self.genesis_prefix);
        out[8..16].copy_from_slice(&self.block_number.to_le_bytes());
        out[16..48].copy_from_slice(&self.block_hash);
        out[48..72].copy_from_slice(&self.segment_header_prefix);
        out
    }

    /// Parse the 72 bytes; `None` without the magic.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != COMMITMENT_SIZE || bytes[0..4] != COMMITMENT_MAGIC {
            return None;
        }
        Some(Self {
            genesis_prefix: bytes[4..8].try_into().ok()?,
            block_number: u64::from_le_bytes(bytes[8..16].try_into().ok()?),
            block_hash: bytes[16..48].try_into().ok()?,
            segment_header_prefix: bytes[48..72].try_into().ok()?,
        })
    }

    /// The output script: `OP_RETURN` and one 72-byte push.
    pub fn script_pubkey(&self) -> Vec<u8> {
        let mut script = Vec::with_capacity(2 + COMMITMENT_SIZE);
        script.push(0x6a);
        script.push(COMMITMENT_SIZE as u8);
        script.extend_from_slice(&self.to_bytes());
        script
    }

    /// The commitment in an output script, if it is exactly `OP_RETURN` and one 72-byte push of a
    /// commitment.
    pub fn from_script(script: &[u8]) -> Option<Self> {
        match script {
            [0x6a, len, payload @ ..] if usize::from(*len) == COMMITMENT_SIZE => {
                Self::from_bytes(payload)
            }
            _ => None,
        }
    }
}
