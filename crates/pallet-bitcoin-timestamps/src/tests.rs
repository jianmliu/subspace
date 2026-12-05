//! Tests on real Bitcoin mainnet data (`testdata/`, fetched by `testdata/fetch.py`): 2,067
//! headers at heights 975,734 to 977,800, across the retarget at 977,760, and Merkle branches of
//! four transactions of block 977,780. AIP-2 commitments are not on mainnet, so the commitment
//! path is tested on regtest chains mined here.

use crate::mock::{
    DEPTH, MAX_REORG_DEPTH, PERIOD, SLACK, Test, new_test_ext, rewards, set_can_pay, set_keep,
    set_now, set_segment_header,
};
use crate::{
    BestHeader, CanonicalChain, Checkpoint, CheckpointHeight, EraEnds, Error, Event,
    HashesAtHeight, Headers, Pallet, RawHeader, RewardedEras, TimestampProof, Timestamps,
    TimestampsAtHeight,
};
use frame_support::pallet_prelude::ValidateUnsigned;
use frame_support::traits::Hooks;
use frame_support::{assert_noop, assert_ok};
use frame_system::RawOrigin;
use sp_bitcoin_anchor::{
    BlockHash, BtcHeader, Network, RETARGET_INTERVAL, TimestampCommitment, Transaction, U256,
    compact_from_target, merkle_root_from_branch, retarget_bits, sha256d, target_from_compact,
};
use sp_core::H256;
use sp_runtime::transaction_validity::TransactionSource;

type BitcoinTimestamps = Pallet<Test>;
type Hash256 = [u8; 32];
type System = frame_system::Pallet<Test>;

const FIRST_HEIGHT: u32 = 975_734;
const RETARGET_HEIGHT: u32 = 977_760;
const LAST_HEIGHT: u32 = 977_800;
const MERKLE_HEIGHT: u32 = 977_780;

fn mainnet_headers() -> Vec<RawHeader> {
    let bytes = include_bytes!("../testdata/headers_975734_977800.bin");
    assert_eq!(bytes.len(), 80 * (LAST_HEIGHT - FIRST_HEIGHT + 1) as usize);
    let (chunks, rest) = bytes.as_chunks::<80>();
    assert!(rest.is_empty());
    chunks.iter().map(|chunk| RawHeader(*chunk)).collect()
}

fn at(headers: &[RawHeader], height: u32) -> BtcHeader {
    headers[(height - FIRST_HEIGHT) as usize].header()
}

/// Display order (block explorers) to internal order.
fn internal(hex_display: &str) -> Hash256 {
    let mut bytes: Hash256 = hex::decode(hex_display).unwrap().try_into().unwrap();
    bytes.reverse();
    bytes
}

/// The first 11 headers, up to the retarget height 975,744, as the checkpoint.
fn mainnet_checkpoint(headers: &[RawHeader]) -> Checkpoint {
    Checkpoint {
        network: Network::Mainnet,
        height: FIRST_HEIGHT,
        headers: headers[..11].to_vec(),
        epoch_start_time: None,
    }
}

fn relay_mainnet(headers: &[RawHeader], through: u32) {
    for chunk in headers[11..=(through - FIRST_HEIGHT) as usize].chunks(500) {
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            chunk.to_vec()
        ));
    }
}

#[test]
fn compact_targets_round_trip_on_real_bits() {
    let headers = mainnet_headers();
    for raw in [headers[0], headers[10], headers[2_026], headers[2_066]] {
        let bits = raw.header().bits;
        assert_eq!(
            compact_from_target(target_from_compact(bits).unwrap()),
            bits
        );
    }
    // Bitcoin Core's own examples
    assert_eq!(
        target_from_compact(0x1d00ffff),
        Some(U256::from(0xffffu32) << 208)
    );
    assert!(target_from_compact(0x1d00ffff).unwrap() <= Network::Mainnet.pow_limit());
    assert_eq!(compact_from_target(U256::from(0x80u32)), 0x02008000);
    assert_eq!(target_from_compact(0x04923456), None, "negative");
    assert_eq!(target_from_compact(0xff123456), None, "overflow");
}

/// The retarget at 977,760, recomputed from 977,759 and the period's first block 975,744.
#[test]
fn real_retarget_is_recomputed_exactly() {
    let headers = mainnet_headers();
    let last = at(&headers, RETARGET_HEIGHT - 1);
    let first = at(&headers, RETARGET_HEIGHT - RETARGET_INTERVAL);
    let next = at(&headers, RETARGET_HEIGHT);
    assert_ne!(last.bits, next.bits, "the difficulty changed");
    assert_eq!(
        retarget_bits(Network::Mainnet, last.bits, last.time, first.time),
        next.bits
    );
    // Every header has its work
    for raw in &headers {
        assert!(Network::Mainnet.check_pow(&raw.header()).is_ok());
    }
}

#[test]
fn real_headers_are_relayed_across_a_retarget() {
    let headers = mainnet_headers();
    new_test_ext(Some(mainnet_checkpoint(&headers))).execute_with(|| {
        set_now(u64::from(at(&headers, LAST_HEIGHT).time) + 600);
        relay_mainnet(&headers, LAST_HEIGHT);

        let (best, height) = BitcoinTimestamps::best().unwrap();
        assert_eq!(height, LAST_HEIGHT);
        assert_eq!(best, at(&headers, LAST_HEIGHT).block_hash());
        // Every height is on the canonical chain, and the retarget block starts a new period
        for h in FIRST_HEIGHT + 10..=LAST_HEIGHT {
            assert_eq!(
                CanonicalChain::<Test>::get(h),
                Some(at(&headers, h).block_hash()),
                "{h}"
            );
        }
        let retarget = Headers::<Test>::get(at(&headers, RETARGET_HEIGHT).block_hash()).unwrap();
        assert_eq!(retarget.epoch_start_time, retarget.header.time);
        assert_eq!(retarget.header.bits, 0x1701f0a3);
        let before = Headers::<Test>::get(at(&headers, RETARGET_HEIGHT - 1).block_hash()).unwrap();
        assert_eq!(
            before.epoch_start_time,
            at(&headers, RETARGET_HEIGHT - RETARGET_INTERVAL).time
        );
        assert!(retarget.chain_work > before.chain_work);
    });
}

#[test]
fn real_retarget_block_known_hash() {
    let headers = mainnet_headers();
    assert_eq!(
        at(&headers, RETARGET_HEIGHT).block_hash(),
        BlockHash(internal(
            "0000000000000000000141189eb49e8b217f8e8dc9871358c4661d9f13f345cc"
        ))
    );
}

#[test]
fn tampered_real_headers_are_rejected() {
    let headers = mainnet_headers();
    new_test_ext(Some(mainnet_checkpoint(&headers))).execute_with(|| {
        set_now(u64::from(at(&headers, LAST_HEIGHT).time) + 600);
        relay_mainnet(&headers, RETARGET_HEIGHT - 1);

        // The retarget block with the old difficulty
        let mut header = at(&headers, RETARGET_HEIGHT);
        header.bits = at(&headers, RETARGET_HEIGHT - 1).bits;
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![RawHeader(header.to_bytes())]
            ),
            Error::<Test>::BadBits
        );
        // A changed nonce breaks the work
        let mut header = at(&headers, RETARGET_HEIGHT);
        header.nonce ^= 1;
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![RawHeader(header.to_bytes())]
            ),
            Error::<Test>::InsufficientWork
        );
        // A gap
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![headers[(RETARGET_HEIGHT + 1 - FIRST_HEIGHT) as usize]]
            ),
            Error::<Test>::UnknownParent
        );
        // Out of order within a submission
        let i = (RETARGET_HEIGHT - FIRST_HEIGHT) as usize;
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![headers[i], headers[i + 2]]
            ),
            Error::<Test>::HeadersNotLinked
        );
        // Only known headers
        assert_noop!(
            BitcoinTimestamps::submit_headers(RawOrigin::None.into(), vec![headers[i - 1]]),
            Error::<Test>::NothingNew
        );
        // More than two hours ahead of the chain's clock
        set_now(u64::from(at(&headers, RETARGET_HEIGHT).time) - 2 * 60 * 60 - 1);
        assert_noop!(
            BitcoinTimestamps::submit_headers(RawOrigin::None.into(), vec![headers[i]]),
            Error::<Test>::TimeTooNew
        );
        // The pool rejects what the call rejects
        assert!(
            BitcoinTimestamps::validate_unsigned(
                TransactionSource::External,
                &crate::Call::submit_headers {
                    headers: vec![headers[i]]
                }
            )
            .is_err()
        );
        set_now(u64::from(at(&headers, RETARGET_HEIGHT).time));
        assert!(
            BitcoinTimestamps::validate_unsigned(
                TransactionSource::External,
                &crate::Call::submit_headers {
                    headers: vec![headers[i]]
                }
            )
            .is_ok()
        );
    });
}

#[test]
fn checkpoint_needs_its_period_start() {
    let headers = mainnet_headers();
    // Eleven headers that do not include the start of their period, 975,744
    let mut checkpoint = Checkpoint {
        network: Network::Mainnet,
        height: FIRST_HEIGHT + 11,
        headers: headers[11..22].to_vec(),
        epoch_start_time: None,
    };
    new_test_ext(None).execute_with(|| {
        assert_noop!(
            BitcoinTimestamps::initialize(RawOrigin::Root.into(), checkpoint.clone()),
            Error::<Test>::MissingEpochStartTime
        );
        checkpoint.headers.truncate(10);
        assert_noop!(
            BitcoinTimestamps::initialize(RawOrigin::Root.into(), checkpoint.clone()),
            Error::<Test>::CheckpointTooShort
        );
        checkpoint.headers = headers[11..22].to_vec();
        checkpoint.headers.swap(3, 4);
        assert_noop!(
            BitcoinTimestamps::initialize(RawOrigin::Root.into(), checkpoint.clone()),
            Error::<Test>::CheckpointNotLinked
        );
        checkpoint.headers = headers[11..22].to_vec();
        checkpoint.epoch_start_time = Some(at(&headers, 975_744).time);
        assert_ok!(BitcoinTimestamps::initialize(
            RawOrigin::Root.into(),
            checkpoint.clone()
        ));
        assert_noop!(
            BitcoinTimestamps::initialize(RawOrigin::Root.into(), checkpoint),
            Error::<Test>::AlreadyInitialized
        );
        // From a mid-period checkpoint, the relay still checks the retarget
        set_now(u64::from(at(&headers, LAST_HEIGHT).time));
        for chunk in headers[22..].chunks(700) {
            assert_ok!(BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                chunk.to_vec()
            ));
        }
        assert_eq!(BitcoinTimestamps::best().unwrap().1, LAST_HEIGHT);
    });
}

#[derive(serde::Deserialize)]
struct MerkleData {
    height: u32,
    hash: String,
    merkle_root: String,
    transactions: Vec<MerkleTx>,
}

#[derive(serde::Deserialize)]
struct MerkleTx {
    kind: String,
    index: u32,
    txid: String,
    raw: String,
    branch: Vec<String>,
}

fn merkle_data() -> MerkleData {
    serde_json::from_str(include_str!("../testdata/merkle_977780.json")).unwrap()
}

fn proof_of(data: &MerkleData, tx: &MerkleTx) -> TimestampProof {
    TimestampProof {
        block_hash: BlockHash(internal(&data.hash)),
        transaction: hex::decode(&tx.raw).unwrap(),
        index: tx.index,
        merkle_branch: tx
            .branch
            .iter()
            .map(|h| hex::decode(h).unwrap().try_into().unwrap())
            .collect(),
    }
}

/// Real transactions, segwit included, hash to their real txids, and their branches reach the
/// real header's Merkle root.
#[test]
fn real_merkle_proofs_verify() {
    let headers = mainnet_headers();
    let data = merkle_data();
    assert_eq!(data.height, MERKLE_HEIGHT);
    let header = at(&headers, MERKLE_HEIGHT);
    assert_eq!(header.block_hash(), BlockHash(internal(&data.hash)));
    assert_eq!(header.merkle_root, internal(&data.merkle_root));
    let kinds: Vec<&str> = data
        .transactions
        .iter()
        .map(|tx| tx.kind.as_str())
        .collect();
    assert_eq!(kinds, ["coinbase", "segwit", "op_return", "last"]);
    for tx in &data.transactions {
        let raw = hex::decode(&tx.raw).unwrap();
        let parsed = Transaction::parse(&raw).unwrap();
        assert_eq!(parsed.txid, internal(&tx.txid), "{}", tx.kind);
        if tx.kind == "segwit" {
            assert_eq!(&raw[4..6], &[0, 1]);
            assert!(parsed.stripped_size < raw.len());
            assert_ne!(sha256d(&raw), parsed.txid, "the wtxid is not the txid");
        }
        if tx.kind == "op_return" {
            assert!(
                parsed
                    .outputs
                    .iter()
                    .any(|o| o.script_pubkey.first() == Some(&0x6a))
            );
        }
        let proof = proof_of(&data, tx);
        assert_eq!(
            merkle_root_from_branch(parsed.txid, proof.index, &proof.merkle_branch),
            Some(header.merkle_root),
            "{}",
            tx.kind
        );
        // Another index, or one sibling changed, reaches another root
        assert_ne!(
            merkle_root_from_branch(parsed.txid, proof.index ^ 1, &proof.merkle_branch),
            Some(header.merkle_root)
        );
        let mut bad = proof.merkle_branch.clone();
        bad[5][0] ^= 1;
        assert_ne!(
            merkle_root_from_branch(parsed.txid, proof.index, &bad),
            Some(header.merkle_root)
        );
        // An index with bits beyond the branch is refused
        assert_eq!(
            merkle_root_from_branch(parsed.txid, proof.index | 1 << 20, &proof.merkle_branch),
            None
        );
    }
}

/// Through the pallet, real proofs pass every inclusion check and stop at the missing AIP-2
/// commitment; broken ones stop earlier.
#[test]
fn real_proofs_through_the_pallet() {
    let headers = mainnet_headers();
    let data = merkle_data();
    new_test_ext(Some(mainnet_checkpoint(&headers))).execute_with(|| {
        set_now(u64::from(at(&headers, LAST_HEIGHT).time) + 600);
        relay_mainnet(&headers, LAST_HEIGHT);
        for tx in &data.transactions {
            let proof = proof_of(&data, tx);
            assert_noop!(
                BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), proof.clone()),
                Error::<Test>::NoCommitment
            );
            let mut wrong_index = proof.clone();
            wrong_index.index ^= 1;
            assert_noop!(
                BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), wrong_index),
                Error::<Test>::BadMerkleProof
            );
            let mut truncated = proof.clone();
            truncated.transaction.pop();
            assert_noop!(
                BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), truncated),
                Error::<Test>::BadTransaction
            );
        }
        let proof = proof_of(&data, &data.transactions[2]);
        // Too few confirmations: block 977,799 has two
        let mut shallow = proof.clone();
        shallow.block_hash = at(&headers, LAST_HEIGHT - 1).block_hash();
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), shallow),
            Error::<Test>::NotConfirmed
        );
        let mut unknown = proof;
        unknown.block_hash = BlockHash([7; 32]);
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), unknown),
            Error::<Test>::UnknownBitcoinBlock
        );
    });
}

// Regtest chains mined here

const REGTEST_BITS: u32 = 0x207f_ffff;
const T0: u32 = 1_700_000_000;

fn mine(prev: BlockHash, merkle_root: Hash256, time: u32) -> RawHeader {
    let mut header = BtcHeader {
        version: 4,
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

/// `count` headers on `prev`, ten minutes apart from `time`, with a distinct Merkle root each.
fn mine_chain(prev: BlockHash, time: u32, count: u32, salt: u8) -> Vec<RawHeader> {
    let mut out = Vec::new();
    let mut prev = prev;
    for i in 0..count {
        let raw = mine(prev, [salt.wrapping_add(i as u8); 32], time + 600 * i);
        prev = raw.header().block_hash();
        out.push(raw);
    }
    out
}

/// Heights 0 to 10, from `T0`.
fn regtest_checkpoint() -> Checkpoint {
    Checkpoint {
        network: Network::Regtest,
        height: 0,
        headers: mine_chain(BlockHash([0; 32]), T0, 11, 0),
        epoch_start_time: None,
    }
}

fn tip_of(headers: &[RawHeader]) -> BlockHash {
    headers.last().unwrap().header().block_hash()
}

fn assert_canonical_consistent() {
    let (mut hash, best_height) = BitcoinTimestamps::best().unwrap();
    for height in (10..=best_height).rev() {
        assert_eq!(
            CanonicalChain::<Test>::get(height),
            Some(hash),
            "height {height}"
        );
        hash = Headers::<Test>::get(hash).unwrap().header.prev_blockhash;
    }
    assert_eq!(CanonicalChain::<Test>::get(best_height + 1), None);
}

#[test]
fn reorganizations_follow_the_most_work() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_now(u64::from(T0) + 100_000);
        let a = mine_chain(base, T0 + 6_600, 5, 100);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            a.clone()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some((tip_of(&a), 15)));

        // A branch from height 12 that is longer: the canonical chain switches
        let b = mine_chain(a[1].header().block_hash(), T0 + 7_900, 4, 200);
        System::reset_events();
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            b.clone()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some((tip_of(&b), 16)));
        assert_canonical_consistent();
        assert!(System::events().iter().any(|r| {
            r.event
                == Event::Reorganized {
                    fork_height: 12,
                    new_best: tip_of(&b),
                }
                .into()
        }));

        // An equally long extension of the old branch does not switch back; a longer one does
        let a2 = mine_chain(tip_of(&a), T0 + 9_700, 1, 50);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            a2.clone()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some((tip_of(&b), 16)));
        let a3 = mine_chain(tip_of(&a2), T0 + 10_300, 1, 60);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            a3.clone()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some((tip_of(&a3), 17)));
        assert_canonical_consistent();
        assert_eq!(BestHeader::<Test>::get(), Some(tip_of(&a3)));
    });
}

#[test]
fn time_must_pass_the_median() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_now(u64::from(T0) + 100_000);
        // The median of heights 0..=10 is the timestamp of height 5
        let median = T0 + 5 * 600;
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![mine(base, [9; 32], median)]
            ),
            Error::<Test>::TimeTooOld
        );
        // Earlier than its parent but above the median is valid, as in Bitcoin
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            vec![mine(base, [9; 32], median + 1)]
        ));
    });
}

/// A legacy transaction: one input, the given outputs.
fn transaction(outputs: &[(u64, Vec<u8>)], salt: u8) -> Vec<u8> {
    let mut tx = vec![2, 0, 0, 0, 1];
    tx.extend_from_slice(&[salt; 32]);
    tx.extend_from_slice(&[0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    tx.push(outputs.len() as u8);
    for (value, script) in outputs {
        tx.extend_from_slice(&value.to_le_bytes());
        tx.push(script.len() as u8);
        tx.extend_from_slice(script);
    }
    tx.extend_from_slice(&[0, 0, 0, 0]);
    tx
}

/// Merkle root of `txids` and the branch of `index`, as Bitcoin builds them.
fn merkle(txids: &[Hash256], mut index: usize) -> (Hash256, Vec<Hash256>) {
    let mut level = txids.to_vec();
    let mut branch = Vec::new();
    while level.len() > 1 {
        if level.len() % 2 == 1 {
            level.push(*level.last().unwrap());
        }
        branch.push(level[index ^ 1]);
        level = level
            .chunks(2)
            .map(|pair| sha256d(&[pair[0], pair[1]].concat()))
            .collect();
        index /= 2;
    }
    (level[0], branch)
}

/// Run Autonomys blocks `2..=to`, giving block `n` the hash `[n; 32]` and the time `T0 + n`
/// seconds when its successor starts.
fn run_to_block(to: u64) {
    for n in System::block_number() + 1..=to {
        System::initialize(&n, &H256::repeat_byte((n - 1) as u8), &Default::default());
        set_now(u64::from(T0) + (n - 1));
        BitcoinTimestamps::on_initialize(n);
    }
}

struct Committed {
    headers: Vec<RawHeader>,
    proof: TimestampProof,
}

/// A Bitcoin block on `prev` at `time` holding a transaction with `commitment` at index 2 of 3,
/// and `confirmations - 1` blocks on it.
fn commit_in_block(
    prev: BlockHash,
    time: u32,
    commitment: &TimestampCommitment,
    confirmations: u32,
    salt: u8,
) -> Committed {
    let others = [
        transaction(&[(50, vec![0x51])], salt),
        transaction(&[(10, vec![0x51]), (20, vec![0x52])], salt.wrapping_add(1)),
    ];
    let tx = transaction(
        &[
            (0, commitment.to_script().to_vec()),
            (1_000, vec![0x00, 0x14, 7, 7]),
        ],
        salt.wrapping_add(2),
    );
    let txids: Vec<Hash256> = [&others[0], &others[1], &tx]
        .iter()
        .map(|raw| Transaction::parse(raw).unwrap().txid)
        .collect();
    let (root, branch) = merkle(&txids, 2);
    let block = mine(prev, root, time);
    let mut headers = vec![block];
    headers.extend(mine_chain(
        block.header().block_hash(),
        time + 600,
        confirmations - 1,
        salt,
    ));
    Committed {
        proof: TimestampProof {
            block_hash: block.header().block_hash(),
            transaction: tx,
            index: 2,
            merkle_branch: branch,
        },
        headers,
    }
}

/// The commitment to era `era` as the chain recorded it.
fn era_commitment(era: u32) -> TimestampCommitment {
    let end = EraEnds::<Test>::get(era).unwrap();
    let mut segment_header_prefix = [0; 24];
    if let Some(hash) = end.segment_header_hash {
        segment_header_prefix.copy_from_slice(&hash[..24]);
    }
    TimestampCommitment {
        genesis_prefix: System::block_hash(0).as_ref()[..4].try_into().unwrap(),
        block_number: end.block_number,
        block_hash: end.block_hash.into(),
        segment_header_prefix,
    }
}

#[test]
fn era_ends_are_recorded() {
    new_test_ext(None).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(2 * PERIOD + 1);
        // Era 0 ends at block 10, era 1 at 20
        for (era, last) in [(0u32, PERIOD), (1, 2 * PERIOD)] {
            let end = EraEnds::<Test>::get(era).unwrap();
            assert_eq!(end.block_number, last);
            assert_eq!(end.block_hash, H256::repeat_byte(last as u8));
            assert_eq!(end.time, u64::from(T0) + last);
            assert_eq!(end.segment_header_hash, Some([3; 32]));
        }
        assert_eq!(EraEnds::<Test>::get(2), None);
    });
}

/// A commitment in a regtest block passes every check and is recorded, with its timeliness.
#[test]
fn timestamps_are_recorded() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(2 * PERIOD + 1);
        let end = EraEnds::<Test>::get(0).unwrap().time as u32;
        let commitment = era_commitment(0);
        set_now(u64::from(T0) + 1_000_000);

        // Commitment in a block well after the era's end, and the era's MTP is past the deadline
        let late = commit_in_block(base, end + SLACK + 6_000, &commitment, DEPTH, 10);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            late.headers[..DEPTH as usize - 1].to_vec()
        ));
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), late.proof.clone()),
            Error::<Test>::NotConfirmed
        );
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            late.headers[DEPTH as usize - 1..].to_vec()
        ));
        assert!(
            BitcoinTimestamps::validate_unsigned(
                TransactionSource::External,
                &crate::Call::submit_timestamp {
                    proof: late.proof.clone()
                }
            )
            .is_ok()
        );
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            late.proof.clone()
        ));
        let record = Timestamps::<Test>::get(0).unwrap();
        // The block's median time past is that of the checkpoint's height 6: it is still early
        assert_eq!(record.bitcoin_height, 11);
        assert_eq!(record.median_time_past, T0 + 6 * 600);
        assert!(record.timely);
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), late.proof),
            Error::<Test>::AlreadyTimestamped
        );

        // Era 1 committed once the median time past is past its deadline: recorded, not timely
        let commitment = era_commitment(1);
        let tip = BitcoinTimestamps::best().unwrap().0;
        let filler = mine_chain(tip, end + SLACK + 7_000, 11, 40);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            filler.clone()
        ));
        let untimely = commit_in_block(
            tip_of(&filler),
            end + SLACK + 20_000,
            &commitment,
            DEPTH,
            60,
        );
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            untimely.headers
        ));
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            untimely.proof
        ));
        let record = Timestamps::<Test>::get(1).unwrap();
        assert!(record.median_time_past > end + SLACK);
        assert!(!record.timely);
        assert!(BitcoinTimestamps::is_timely(0) && !BitcoinTimestamps::is_timely(1));
    });
}

#[test]
fn commitments_must_match_the_chain() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(PERIOD + 1);
        set_now(u64::from(T0) + 1_000_000);
        let good = era_commitment(0);
        let cases: Vec<(TimestampCommitment, Error<Test>)> = vec![
            (
                TimestampCommitment {
                    genesis_prefix: [1, 2, 3, 4],
                    ..good.clone()
                },
                Error::<Test>::WrongGenesis,
            ),
            (
                TimestampCommitment {
                    block_number: PERIOD + 1,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                TimestampCommitment {
                    block_number: 2 * PERIOD,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                TimestampCommitment {
                    block_number: 0,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                TimestampCommitment {
                    block_hash: [9; 32],
                    ..good.clone()
                },
                Error::<Test>::CommitmentMismatch,
            ),
            (
                TimestampCommitment {
                    segment_header_prefix: [0; 24],
                    ..good.clone()
                },
                Error::<Test>::CommitmentMismatch,
            ),
        ];
        let mut prev = base;
        for (i, (commitment, error)) in cases.into_iter().enumerate() {
            let committed = commit_in_block(
                prev,
                T0 + 7_000 + 4_000 * i as u32,
                &commitment,
                DEPTH,
                20 * i as u8,
            );
            prev = tip_of(&committed.headers);
            assert_ok!(BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                committed.headers
            ));
            assert_noop!(
                BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), committed.proof),
                error
            );
        }

        // A commitment on a branch that lost a reorganization no longer counts
        let height = BitcoinTimestamps::best().unwrap().1;
        let side = commit_in_block(base, T0 + 7_000, &good, DEPTH, 200);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            side.headers
        ));
        assert_eq!(BitcoinTimestamps::best().unwrap().1, height);
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), side.proof),
            Error::<Test>::NotCanonical
        );

        // A 64-byte transaction could be an inner node of the tree
        let ambiguous = transaction(&[(0, vec![0x51, 0x51, 0x51, 0x51])], 1);
        assert_eq!(ambiguous.len(), 64);
        let proof = TimestampProof {
            block_hash: CanonicalChain::<Test>::get(11).unwrap(),
            transaction: ambiguous,
            index: 0,
            merkle_branch: vec![],
        };
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), proof),
            Error::<Test>::AmbiguousTransaction
        );
    });
}

/// A proof in a lower Bitcoin block replaces a recorded one; a higher one does not.
#[test]
fn a_lower_block_replaces_the_record() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        run_to_block(PERIOD + 1);
        set_now(u64::from(T0) + 1_000_000);
        let commitment = era_commitment(0);
        // Both on one chain: the first at height 11, the second at 11 + DEPTH
        let first = commit_in_block(base, T0 + 7_000, &commitment, DEPTH, 1);
        let second = commit_in_block(tip_of(&first.headers), T0 + 20_000, &commitment, DEPTH, 100);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            first.headers.clone()
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            second.headers
        ));
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            second.proof.clone()
        ));
        assert_eq!(
            Timestamps::<Test>::get(0).unwrap().bitcoin_height,
            11 + DEPTH
        );
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            first.proof
        ));
        assert_eq!(Timestamps::<Test>::get(0).unwrap().bitcoin_height, 11);
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), second.proof),
            Error::<Test>::AlreadyTimestamped
        );
    });
}

// Reward and pruning

/// A Taproot output paying to the x-only key whose first 8 bytes encode `account`.
fn p2tr_to(account: u64) -> Vec<u8> {
    let mut script = vec![0x51, 0x20];
    let mut key = [0xaa; 32];
    key[..8].copy_from_slice(&account.to_le_bytes());
    script.extend_from_slice(&key);
    script
}

/// A Bitcoin block on `prev` at `time` whose only transaction is `tx`.
fn block_with(prev: BlockHash, time: u32, tx: Vec<u8>) -> (RawHeader, TimestampProof) {
    let txid = Transaction::parse(&tx).unwrap().txid;
    let block = mine(prev, txid, time);
    let proof = TimestampProof {
        block_hash: block.header().block_hash(),
        transaction: tx,
        index: 0,
        merkle_branch: vec![],
    };
    (block, proof)
}

#[test]
fn first_timestamp_pays_the_named_recipient() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(3 * PERIOD + 1);
        set_now(u64::from(T0) + 1_000_000);
        let c0 = era_commitment(0);
        // A Taproot output before the commitment is not the recipient; the first after it is
        let tx_low = transaction(
            &[
                (500, p2tr_to(1)),
                (0, c0.to_script().to_vec()),
                (330, p2tr_to(7)),
                (330, p2tr_to(8)),
            ],
            1,
        );
        let tx_high = transaction(
            &[
                (0, c0.to_script().to_vec()),
                (900, vec![0x00, 0x14, 1]),
                (330, p2tr_to(42)),
            ],
            2,
        );
        let (low, low_proof) = block_with(base, T0 + 7_000 + 60, tx_low);
        let filler = mine_chain(low.header().block_hash(), T0 + 7_000 + 700, 3, 90);
        let (high, high_proof) = block_with(tip_of(&filler), T0 + 7_000 + 3_000, tx_high);
        let mut headers = vec![low];
        headers.extend(filler);
        headers.push(high);
        headers.extend(mine_chain(
            high.header().block_hash(),
            T0 + 7_000 + 3_600,
            DEPTH,
            91,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            headers
        ));

        // The higher block's proof comes first: it is recorded and its recipient paid
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            high_proof
        ));
        assert_eq!(rewards(), vec![(0, 42)]);
        assert_eq!(
            Timestamps::<Test>::get(0).unwrap().reward_key.map(|k| k[0]),
            Some(42)
        );
        // A proof in a lower block replaces the record but pays nothing more
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            low_proof
        ));
        assert_eq!(
            Timestamps::<Test>::get(0).unwrap().reward_key.map(|k| k[0]),
            Some(7)
        );
        assert_eq!(rewards(), vec![(0, 42)]);

        // No Taproot output after the commitment: recorded, nobody to pay
        let c1 = era_commitment(1);
        let tip = BitcoinTimestamps::best().unwrap().0;
        let (b1, p1) = block_with(
            tip,
            T0 + 7_000 + 9_000,
            transaction(&[(0, c1.to_script().to_vec()), (5, vec![0x51])], 3),
        );
        let mut h1 = vec![b1];
        h1.extend(mine_chain(
            b1.header().block_hash(),
            T0 + 7_000 + 9_600,
            DEPTH,
            92,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            h1
        ));
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            p1
        ));
        assert!(Timestamps::<Test>::get(1).is_some());
        assert_eq!(Timestamps::<Test>::get(1).unwrap().reward_key, None);
        assert_eq!(rewards(), vec![(0, 42)]);

        // The reward source cannot pay: recorded, and the event says so
        set_can_pay(false);
        let c2 = era_commitment(2);
        let tip = BitcoinTimestamps::best().unwrap().0;
        let (b2, p2) = block_with(
            tip,
            T0 + 7_000 + 15_000,
            transaction(&[(0, c2.to_script().to_vec()), (330, p2tr_to(9))], 4),
        );
        let mut h2 = vec![b2];
        h2.extend(mine_chain(
            b2.header().block_hash(),
            T0 + 7_000 + 15_600,
            DEPTH,
            93,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            h2
        ));
        System::reset_events();
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            p2
        ));
        assert!(System::events().iter().any(|r| {
            r.event
                == Event::TimestampRewarded {
                    era: 2,
                    recipient: 9,
                    paid: false,
                }
                .into()
        }));
        assert!(Timestamps::<Test>::get(2).is_some());
        set_can_pay(true);
    });
}

#[test]
fn old_headers_are_pruned() {
    set_keep(20);
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_now(u64::from(T0) + 10_000_000);
        // A side branch at height 12, then the main chain to height 110 in steps of 10
        let side = mine_chain(base, T0 + 6_600, 2, 200);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            side.clone()
        ));
        let main = mine_chain(base, T0 + 6_700, 100, 1);
        for chunk in main.chunks(10) {
            assert_ok!(BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                chunk.to_vec()
            ));
        }
        let (tip, best_height) = BitcoinTimestamps::best().unwrap();
        assert_eq!(best_height, 110);
        assert_eq!(CheckpointHeight::<Test>::get(), Some(best_height - 20));
        // Everything below the pruning point is gone, branches included
        for h in 10..best_height - 20 {
            assert_eq!(CanonicalChain::<Test>::get(h), None, "height {h}");
            assert_eq!(HashesAtHeight::<Test>::iter_prefix(h).count(), 0);
        }
        assert!(Headers::<Test>::get(side[1].header().block_hash()).is_none());
        assert!(Headers::<Test>::get(main[0].header().block_hash()).is_none());
        // What remains is consistent and can be extended, including the retarget context
        for h in best_height - 20..=best_height {
            let hash = CanonicalChain::<Test>::get(h).unwrap();
            assert_eq!(Headers::<Test>::get(hash).unwrap().height, h);
        }
        let more = mine_chain(tip, T0 + 6_700 + 600 * 100, 5, 2);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            more
        ));
        assert_eq!(BitcoinTimestamps::best().unwrap().1, 115);
        // A branch from a pruned header cannot be relayed
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                mine_chain(main[5].header().block_hash(), T0 + 99_000, 1, 3)
            ),
            Error::<Test>::UnknownParent
        );
        // A reorganization within the kept window still works
        let fork_parent = CanonicalChain::<Test>::get(105).unwrap();
        let fork = mine_chain(fork_parent, T0 + 200_000, 12, 4);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            fork.clone()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some((tip_of(&fork), 117)));
        assert_canonical_consistent_from(BitcoinTimestamps::best().unwrap().1 - 20);
    });
    set_keep(1_000_000);
}

fn assert_canonical_consistent_from(lowest: u32) {
    let (mut hash, best_height) = BitcoinTimestamps::best().unwrap();
    for height in (lowest..=best_height).rev() {
        assert_eq!(
            CanonicalChain::<Test>::get(height),
            Some(hash),
            "height {height}"
        );
        hash = Headers::<Test>::get(hash).unwrap().header.prev_blockhash;
    }
}

// Bitcoin reorganizations after a timestamp

#[test]
fn reorganized_timestamps_are_reverted() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(2 * PERIOD + 1);
        set_now(u64::from(T0) + 1_000_000);
        let c0 = era_commitment(0);
        let tx = transaction(&[(0, c0.to_script().to_vec()), (330, p2tr_to(9))], 1);

        // Recorded at height 11, and its recipient paid
        let (block, proof) = block_with(base, T0 + 7_000, tx.clone());
        let mut headers = vec![block];
        headers.extend(mine_chain(
            block.header().block_hash(),
            T0 + 7_600,
            DEPTH - 1,
            1,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            headers
        ));
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            proof.clone()
        ));
        assert_eq!(rewards(), vec![(0, 9)]);
        assert_eq!(
            TimestampsAtHeight::<Test>::get(11).unwrap().to_vec(),
            vec![0]
        );

        // A longer branch from the checkpoint without the transaction: the record is reverted
        let side = mine_chain(base, T0 + 7_100, DEPTH + 1, 2);
        System::reset_events();
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            side.clone()
        ));
        assert_eq!(
            BitcoinTimestamps::best(),
            Some((tip_of(&side), 10 + DEPTH + 1))
        );
        assert_eq!(Timestamps::<Test>::get(0), None);
        assert_eq!(TimestampsAtHeight::<Test>::get(11), None);
        assert!(RewardedEras::<Test>::contains_key(0));
        assert!(System::events().iter().any(|r| {
            r.event
                == Event::TimestampReverted {
                    era: 0,
                    bitcoin_block_hash: proof.block_hash,
                }
                .into()
        }));
        assert!(!BitcoinTimestamps::is_timely(0));
        // The old proof no longer counts
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), proof),
            Error::<Test>::NotCanonical
        );

        // The same transaction mined again on the new branch: recorded again, not paid again
        let (again, again_proof) = block_with(tip_of(&side), T0 + 12_000, tx);
        let mut headers = vec![again];
        headers.extend(mine_chain(
            again.header().block_hash(),
            T0 + 12_600,
            DEPTH - 1,
            3,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            headers
        ));
        System::reset_events();
        assert_ok!(BitcoinTimestamps::submit_timestamp(
            RawOrigin::None.into(),
            again_proof
        ));
        let height = 10 + DEPTH + 2;
        assert_eq!(Timestamps::<Test>::get(0).unwrap().bitcoin_height, height);
        assert_eq!(
            TimestampsAtHeight::<Test>::get(height).unwrap().to_vec(),
            vec![0]
        );
        assert_eq!(rewards(), vec![(0, 9)]);
        assert!(!System::events().iter().any(|r| matches!(
            r.event,
            crate::mock::RuntimeEvent::BitcoinTimestamps(Event::TimestampRewarded { .. })
        )));
    });
}

#[test]
fn deep_reorganizations_are_refused() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_now(u64::from(T0) + 1_000_000);
        let main = mine_chain(base, T0 + 7_000, MAX_REORG_DEPTH + 2, 1);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            main.clone()
        ));
        let best = BitcoinTimestamps::best().unwrap();
        assert_eq!(best.1, 10 + MAX_REORG_DEPTH + 2);

        // A heavier branch from the checkpoint would replace 17 blocks: refused, in the pool too
        let deep = mine_chain(base, T0 + 7_100, MAX_REORG_DEPTH + 3, 2);
        let (stored, overtaking) = deep.split_at(deep.len() - 1);
        // Not heavier yet: stored as a side branch
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            stored.to_vec()
        ));
        assert_eq!(BitcoinTimestamps::best(), Some(best));
        assert_noop!(
            BitcoinTimestamps::submit_headers(RawOrigin::None.into(), overtaking.to_vec()),
            Error::<Test>::ReorgTooDeep
        );
        assert!(
            BitcoinTimestamps::validate_unsigned(
                TransactionSource::External,
                &crate::Call::submit_headers {
                    headers: overtaking.to_vec()
                }
            )
            .is_err()
        );

        // A branch replacing exactly `MaxReorgDepth` blocks is followed
        let fork_parent = main[1].header().block_hash();
        let ok = mine_chain(fork_parent, T0 + 7_200, MAX_REORG_DEPTH + 1, 3);
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            ok.clone()
        ));
        assert_eq!(
            BitcoinTimestamps::best(),
            Some((tip_of(&ok), 10 + MAX_REORG_DEPTH + 3))
        );
        assert_canonical_consistent();
    });
}

#[test]
fn timestamps_per_bitcoin_block_are_bounded() {
    let checkpoint = regtest_checkpoint();
    let base = tip_of(&checkpoint.headers);
    new_test_ext(Some(checkpoint)).execute_with(|| {
        set_segment_header(Some([3; 32]));
        run_to_block(5 * PERIOD + 1);
        set_now(u64::from(T0) + 1_000_000);
        // Eras 0 to 4 committed in one block; the mock allows 4 per block
        let txs: Vec<Vec<u8>> = (0..5)
            .map(|era| transaction(&[(0, era_commitment(era).to_script().to_vec())], era as u8))
            .collect();
        let txids: Vec<Hash256> = txs
            .iter()
            .map(|raw| Transaction::parse(raw).unwrap().txid)
            .collect();
        let block = mine(base, merkle(&txids, 0).0, T0 + 7_000);
        let mut headers = vec![block];
        headers.extend(mine_chain(
            block.header().block_hash(),
            T0 + 7_600,
            DEPTH - 1,
            1,
        ));
        assert_ok!(BitcoinTimestamps::submit_headers(
            RawOrigin::None.into(),
            headers
        ));
        for (index, tx) in txs.into_iter().enumerate() {
            let proof = TimestampProof {
                block_hash: block.header().block_hash(),
                transaction: tx,
                index: index as u32,
                merkle_branch: merkle(&txids, index).1,
            };
            if index < 4 {
                assert_ok!(BitcoinTimestamps::submit_timestamp(
                    RawOrigin::None.into(),
                    proof
                ));
            } else {
                assert_noop!(
                    BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), proof),
                    Error::<Test>::TooManyTimestampsInBlock
                );
            }
        }
        assert_eq!(
            TimestampsAtHeight::<Test>::get(11).unwrap().to_vec(),
            vec![0, 1, 2, 3]
        );
    });
}
