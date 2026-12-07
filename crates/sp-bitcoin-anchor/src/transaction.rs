//! Transactions: parsing, with or without witnesses (BIP 144), and the AIP-2 reward output.

use crate::sha256d;
use alloc::vec::Vec;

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
    pub txid: [u8; 32],
    /// Size of the serialization without witnesses
    pub stripped_size: usize,
    /// Outputs
    pub outputs: Vec<TxOut>,
}

impl Transaction {
    /// Parse a serialized transaction, with or without witnesses (BIP 144). `None` unless the
    /// bytes are exactly one well-formed transaction with at least one input.
    pub fn parse(raw: &[u8]) -> Option<Self> {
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
        Some(Self {
            txid: sha256d(&stripped),
            stripped_size: stripped.len(),
            outputs,
        })
    }

    /// Whether the transaction could be mistaken for an inner Merkle node: 64 bytes without
    /// witnesses, the size of two hashes (CVE-2017-12842). Bitcoin has not relayed such
    /// transactions since 0.16, and a Merkle proof for one proves nothing.
    pub fn is_ambiguous(&self) -> bool {
        self.stripped_size == 64
    }

    /// The first output whose script is a [`TimestampCommitment`](crate::TimestampCommitment),
    /// with its index.
    pub fn commitment(&self) -> Option<(usize, crate::TimestampCommitment)> {
        self.outputs.iter().enumerate().find_map(|(i, output)| {
            crate::TimestampCommitment::from_script(&output.script_pubkey).map(|c| (i, c))
        })
    }

    /// The reward recipient an AIP-2 commitment transaction names: the x-only key of the first
    /// Taproot output (`OP_1 <32 bytes>`) after output `commitment_index`.
    pub fn reward_key(&self, commitment_index: usize) -> Option<[u8; 32]> {
        self.outputs
            .iter()
            .skip(commitment_index + 1)
            .find_map(|output| match output.script_pubkey.as_slice() {
                [0x51, 0x20, key @ ..] => key.try_into().ok(),
                _ => None,
            })
    }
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
