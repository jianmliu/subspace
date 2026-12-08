//! Benchmarks of `pallet-bitcoin-timestamps`, each in its worst case. Headers are regtest headers
//! mined here (about two hashes each), with timestamps a few seconds apart from 1, so they pass
//! the future-time rule however the benchmark runtime's clock is set.

use crate::{
    BestHeader, BitcoinNetwork, Call, CanonicalChain, Checkpoint, CheckpointHeight, Config, EraEnd,
    EraEnds, HashesAtHeight, Headers, Pallet, RawHeader, StoredHeader, TimestampProof,
    TimestampRecord, Timestamps, TimestampsAtHeight,
};
use alloc::vec;
use alloc::vec::Vec;
use frame_benchmarking::v2::*;
use frame_support::traits::{Get, Hooks};
use frame_system::RawOrigin;
use frame_system::pallet_prelude::BlockNumberFor;
use sp_bitcoin_anchor::{
    BlockHash, BtcHeader, Network, TimestampCommitment, Transaction, merkle_root_from_branch,
};
use sp_runtime::SaturatedConversion;
use sp_runtime::traits::{One, Zero};

/// Regtest bits: the highest target, about one hash in two meets it.
const REGTEST_BITS: u32 = 0x207f_ffff;

fn mine(prev: BlockHash, merkle_root: [u8; 32], time: u32) -> RawHeader {
    let mut header = BtcHeader {
        version: 1,
        prev_blockhash: prev,
        merkle_root,
        time,
        bits: REGTEST_BITS,
        nonce: 0,
    };
    while Network::Regtest.check_pow(&header).is_err() {
        header.nonce += 1;
    }
    RawHeader(header.to_bytes())
}

/// `count` headers on `prev`, a second apart from `time`; `salt` tells branches apart.
fn mine_chain(prev: BlockHash, time: u32, count: u32, salt: u8) -> Vec<RawHeader> {
    let mut prev = prev;
    (0..count)
        .map(|i| {
            let raw = mine(prev, [salt; 32], time + i);
            prev = raw.header().block_hash();
            raw
        })
        .collect()
}

fn tip_of(headers: &[RawHeader]) -> BlockHash {
    headers.last().expect("not empty").header().block_hash()
}

/// A regtest relay whose base is at `base_height`, from 11 headers; returns the base's hash.
fn init<T: Config>(base_height: u32) -> BlockHash {
    let headers = mine_chain(BlockHash([0; 32]), 1, 11, 0);
    let base = tip_of(&headers);
    Pallet::<T>::do_initialize(&Checkpoint {
        network: Network::Regtest,
        height: base_height - 10,
        headers,
        epoch_start_time: Some(1),
    })
    .expect("valid checkpoint");
    base
}

fn submit<T: Config>(headers: &[RawHeader]) {
    for chunk in headers.chunks(T::MaxHeadersPerSubmission::get() as usize) {
        Pallet::<T>::do_submit_headers(chunk).expect("valid headers");
    }
}

fn record(bitcoin_height: u32) -> TimestampRecord {
    TimestampRecord {
        bitcoin_block_hash: BlockHash([1; 32]),
        bitcoin_height,
        median_time_past: 1,
        txid: [2; 32],
        timely: true,
        reward_key: Some([3; 32]),
    }
}

/// A legacy transaction of about `len` bytes: one input whose script fills it out, an AIP-2
/// commitment output and a Taproot output naming the reward recipient.
fn commitment_transaction(commitment: &TimestampCommitment, len: u32) -> Vec<u8> {
    // Everything but the input script and its length
    const FIXED: u32 = 4 + 1 + 36 + 4 + 1 + (8 + 1 + 74) + (8 + 1 + 34) + 4;
    let mut tx = vec![2, 0, 0, 0, 1];
    tx.extend_from_slice(&[7; 36]);
    // The script's length in Bitcoin's minimal `CompactSize`, so that the total is about `len`
    let room = len.saturating_sub(FIXED);
    let script_len = if room <= 0xfd {
        let script_len = room.saturating_sub(1);
        tx.push(script_len as u8);
        script_len
    } else if room <= 0x1_0002 {
        let script_len = (room - 3).max(0xfd);
        tx.push(0xfd);
        tx.extend_from_slice(&(script_len as u16).to_le_bytes());
        script_len
    } else {
        let script_len = room - 5;
        tx.push(0xfe);
        tx.extend_from_slice(&script_len.to_le_bytes());
        script_len
    } as usize;
    tx.extend(core::iter::repeat_n(0x51, script_len));
    tx.extend_from_slice(&[0xff; 4]);
    tx.push(2);
    tx.extend_from_slice(&0u64.to_le_bytes());
    tx.push(74);
    tx.extend_from_slice(&commitment.to_script());
    tx.extend_from_slice(&330u64.to_le_bytes());
    tx.push(34);
    tx.extend_from_slice(&[0x51, 0x20]);
    tx.extend_from_slice(&[9; 32]);
    tx.extend_from_slice(&[0; 4]);
    tx
}

#[benchmarks]
mod benchmarks {
    use super::*;

    /// A checkpoint of `h` headers.
    #[benchmark]
    fn initialize(h: Linear<11, 1_000>) {
        let headers = mine_chain(BlockHash([0; 32]), 1, h, 0);
        let checkpoint = Checkpoint {
            network: Network::Regtest,
            height: 100,
            headers,
            epoch_start_time: Some(1),
        };

        #[extrinsic_call]
        _(RawOrigin::Root, checkpoint);

        assert!(BitcoinNetwork::<T>::get().is_some());
    }

    /// `n` headers extending the canonical tip.
    #[benchmark]
    fn submit_headers(n: Linear<1, { T::MaxHeadersPerSubmission::get() }>) {
        let base = init::<T>(10);
        let headers = mine_chain(base, 12, n, 1);
        let tip = tip_of(&headers);

        #[extrinsic_call]
        _(RawOrigin::None, headers);

        assert_eq!(BestHeader::<T>::get(), Some(tip));
    }

    /// One header that makes a side branch canonical, replacing `r` blocks that each hold the
    /// most timestamps a block can.
    #[benchmark]
    fn reorganize(r: Linear<1, { T::MaxReorgDepth::get() }>) {
        let base = init::<T>(10);
        let main = mine_chain(base, 12, r, 1);
        submit::<T>(&main);
        let per_block = T::MaxTimestampsPerBitcoinBlock::get();
        for height in 11..=10 + r {
            let eras: Vec<u32> = (0..per_block).map(|i| height * per_block + i).collect();
            for era in &eras {
                Timestamps::<T>::insert(era, record(height));
            }
            TimestampsAtHeight::<T>::insert(
                height,
                frame_support::BoundedVec::try_from(eras).expect("at most the bound"),
            );
        }
        let side = mine_chain(base, 12, r, 2);
        submit::<T>(&side);
        let overtaking = mine_chain(tip_of(&side), 12 + r, 1, 2);
        let tip = tip_of(&overtaking);

        #[extrinsic_call]
        submit_headers(RawOrigin::None, overtaking);

        assert_eq!(BestHeader::<T>::get(), Some(tip));
        assert!(TimestampsAtHeight::<T>::get(11).is_none());
    }

    /// One header whose submission prunes `p` heights, each with two headers and a timestamp.
    #[benchmark]
    fn prune(p: Linear<1, { T::MaxPrunePerSubmission::get() }>) {
        let keep = T::HeadersToKeep::get();
        // After one more header the tip is at `p + keep`: heights below `p` go
        let base = init::<T>(p + keep - 1);
        CheckpointHeight::<T>::put(0);
        let template = Headers::<T>::get(base).expect("stored");
        for height in 0..p {
            for branch in 0..2u8 {
                let mut hash = BlockHash([branch; 32]);
                hash.0[28..].copy_from_slice(&height.to_le_bytes());
                Headers::<T>::insert(
                    hash,
                    StoredHeader {
                        height,
                        ..template.clone()
                    },
                );
                HashesAtHeight::<T>::insert(height, hash, ());
                if branch == 0 {
                    CanonicalChain::<T>::insert(height, hash);
                }
            }
            TimestampsAtHeight::<T>::insert(
                height,
                frame_support::BoundedVec::try_from(vec![height]).expect("one"),
            );
        }
        let next = mine_chain(base, 12, 1, 1);

        #[extrinsic_call]
        submit_headers(RawOrigin::None, next);

        assert_eq!(CheckpointHeight::<T>::get(), Some(p));
    }

    /// A proof with an `l`-byte transaction and a branch of `b` hashes that replaces an era's
    /// record in a higher block and pays the reward.
    #[benchmark]
    fn submit_timestamp(
        l: Linear<300, { T::MaxTransactionSize::get() }>,
        b: Linear<0, { sp_bitcoin_anchor::MAX_MERKLE_DEPTH as u32 }>,
    ) {
        let base = init::<T>(10);
        let period = T::TimestampPeriod::get();
        let block_hash = frame_system::Pallet::<T>::block_hash(BlockNumberFor::<T>::zero());
        EraEnds::<T>::insert(
            0,
            EraEnd {
                block_number: period,
                block_hash,
                time: 0,
                segment_header_hash: None,
            },
        );
        let mut block_hash_bytes = [0; 32];
        block_hash_bytes.copy_from_slice(block_hash.as_ref());
        let mut genesis_prefix = [0; 4];
        genesis_prefix.copy_from_slice(&block_hash.as_ref()[..4]);
        let commitment = TimestampCommitment {
            genesis_prefix,
            block_number: period.saturated_into::<u64>(),
            block_hash: block_hash_bytes,
            segment_header_prefix: [0; 24],
        };
        let transaction = commitment_transaction(&commitment, l);
        let txid = Transaction::parse(&transaction).expect("well formed").txid;
        let merkle_branch: Vec<[u8; 32]> = (0..b).map(|i| [i as u8; 32]).collect();
        let root = merkle_root_from_branch(txid, 0, &merkle_branch).expect("index 0");
        let block = mine(base, root, 12);
        let mut headers = vec![block];
        headers.extend(mine_chain(
            block.header().block_hash(),
            13,
            T::ConfirmationDepth::get(),
            1,
        ));
        submit::<T>(&headers);
        // A record in a higher block, whose index entry the proof replaces
        Timestamps::<T>::insert(0, record(12));
        TimestampsAtHeight::<T>::insert(
            12,
            frame_support::BoundedVec::try_from(vec![0]).expect("one"),
        );
        let proof = TimestampProof {
            block_hash: block.header().block_hash(),
            transaction,
            index: 0,
            merkle_branch,
        };

        #[extrinsic_call]
        _(RawOrigin::None, proof);

        assert_eq!(
            Timestamps::<T>::get(0).map(|record| record.bitcoin_height),
            Some(11)
        );
    }

    /// The start of an era: recording the end of the previous one.
    #[benchmark]
    fn record_era_end() {
        let block_number = T::TimestampPeriod::get() + One::one();

        #[block]
        {
            Pallet::<T>::on_initialize(block_number);
        }

        assert!(EraEnds::<T>::get(0).is_some());
    }

    impl_benchmark_test_suite!(Pallet, crate::mock::new_test_ext(None), crate::mock::Test);
}
