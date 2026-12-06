//! Helpers for tests: regtest headers mined on the spot (regtest's target admits about half of
//! all hashes).

use crate::chain::{Checkpoint, Network, has_proof_of_work};
use sp_bitcoin_anchor::{BlockHash, BtcHeader};

/// Regtest's compact target.
pub const REGTEST_BITS: u32 = 0x207f_ffff;

/// A regtest header on `prev` at `time`; `tag` goes into the Merkle root so that branches
/// differ.
pub fn mine_regtest(prev: BlockHash, time: u32, tag: u32) -> BtcHeader {
    let mut merkle_root = [0u8; 32];
    merkle_root[..4].copy_from_slice(&tag.to_le_bytes());
    let mut h = BtcHeader {
        version: 4,
        prev_blockhash: prev,
        merkle_root,
        time,
        bits: REGTEST_BITS,
        nonce: 0,
    };
    while !has_proof_of_work(Network::Regtest, &h) {
        h.nonce += 1;
    }
    h
}

/// `n` regtest headers on `prev`, the first at `start_time`, then every `spacing` seconds.
pub fn regtest_chain(
    prev: BlockHash,
    n: usize,
    start_time: u32,
    spacing: u32,
    tag: u32,
) -> Vec<BtcHeader> {
    let mut out: Vec<BtcHeader> = Vec::with_capacity(n);
    let mut parent = prev;
    for i in 0..n {
        let h = mine_regtest(parent, start_time + spacing * i as u32, tag);
        parent = h.block_hash();
        out.push(h);
    }
    out
}

/// A regtest checkpoint of 11 headers at heights 0..=10 starting at `start_time`, 600 s apart.
pub fn regtest_checkpoint(start_time: u32) -> Checkpoint {
    let headers = regtest_chain(BlockHash([0; 32]), 11, start_time, 600, 0);
    Checkpoint {
        height: 0,
        epoch_start_time: headers[0].time,
        headers,
        base_work: [0; 32],
    }
}
