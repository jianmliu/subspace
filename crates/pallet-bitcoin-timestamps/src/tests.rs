//! Tests on real Bitcoin mainnet data (`testdata/`, fetched by `testdata/fetch.py`): 2,067
//! headers at heights 975,734 to 977,800, across the retarget at 977,760, and Merkle branches of
//! four transactions of block 977,780. AIP-2 commitments are not on mainnet, so the commitment
//! path is tested on regtest chains mined here.

use crate::bitcoin::{
    BlockHeader, Commitment, Hash256, Network, RETARGET_INTERVAL, compact_from_target,
    has_proof_of_work, merkle_root_from_branch, parse_transaction, retarget_bits, sha256d,
    target_from_compact,
};
use crate::mock::{DEPTH, PERIOD, SLACK, Test, new_test_ext, set_now, set_segment_header};
use crate::{
    BestHeader, CanonicalChain, Checkpoint, EraEnds, Error, Event, Headers, Pallet, RawHeader,
    TimestampProof, Timestamps,
};
use frame_support::pallet_prelude::ValidateUnsigned;
use frame_support::traits::Hooks;
use frame_support::{assert_noop, assert_ok};
use frame_system::RawOrigin;
use sp_core::{H256, U256};
use sp_runtime::transaction_validity::TransactionSource;

type BitcoinTimestamps = Pallet<Test>;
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

fn at(headers: &[RawHeader], height: u32) -> BlockHeader {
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
        assert!(has_proof_of_work(Network::Mainnet, &raw.header()));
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
        assert_eq!(best, at(&headers, LAST_HEIGHT).hash());
        // Every height is on the canonical chain, and the retarget block starts a new period
        for h in FIRST_HEIGHT + 10..=LAST_HEIGHT {
            assert_eq!(
                CanonicalChain::<Test>::get(h),
                Some(at(&headers, h).hash()),
                "{h}"
            );
        }
        let retarget = Headers::<Test>::get(at(&headers, RETARGET_HEIGHT).hash()).unwrap();
        assert_eq!(retarget.epoch_start_time, retarget.header.time);
        assert_eq!(retarget.header.bits, 0x1701f0a3);
        let before = Headers::<Test>::get(at(&headers, RETARGET_HEIGHT - 1).hash()).unwrap();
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
        at(&headers, RETARGET_HEIGHT).hash(),
        internal("0000000000000000000141189eb49e8b217f8e8dc9871358c4661d9f13f345cc")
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
                vec![RawHeader(header.encode_raw())]
            ),
            Error::<Test>::BadBits
        );
        // A changed nonce breaks the work
        let mut header = at(&headers, RETARGET_HEIGHT);
        header.nonce ^= 1;
        assert_noop!(
            BitcoinTimestamps::submit_headers(
                RawOrigin::None.into(),
                vec![RawHeader(header.encode_raw())]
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
        block_hash: internal(&data.hash),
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
    assert_eq!(header.hash(), internal(&data.hash));
    assert_eq!(header.merkle_root, internal(&data.merkle_root));
    let kinds: Vec<&str> = data
        .transactions
        .iter()
        .map(|tx| tx.kind.as_str())
        .collect();
    assert_eq!(kinds, ["coinbase", "segwit", "op_return", "last"]);
    for tx in &data.transactions {
        let raw = hex::decode(&tx.raw).unwrap();
        let parsed = parse_transaction(&raw).unwrap();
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
            merkle_root_from_branch(&parsed.txid, proof.index, &proof.merkle_branch),
            Some(header.merkle_root),
            "{}",
            tx.kind
        );
        // Another index, or one sibling changed, reaches another root
        assert_ne!(
            merkle_root_from_branch(&parsed.txid, proof.index ^ 1, &proof.merkle_branch),
            Some(header.merkle_root)
        );
        let mut bad = proof.merkle_branch.clone();
        bad[5][0] ^= 1;
        assert_ne!(
            merkle_root_from_branch(&parsed.txid, proof.index, &bad),
            Some(header.merkle_root)
        );
        // An index with bits beyond the branch is refused
        assert_eq!(
            merkle_root_from_branch(&parsed.txid, proof.index | 1 << 20, &proof.merkle_branch),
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
        shallow.block_hash = at(&headers, LAST_HEIGHT - 1).hash();
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), shallow),
            Error::<Test>::NotConfirmed
        );
        let mut unknown = proof;
        unknown.block_hash = [7; 32];
        assert_noop!(
            BitcoinTimestamps::submit_timestamp(RawOrigin::None.into(), unknown),
            Error::<Test>::UnknownBitcoinBlock
        );
    });
}

// Regtest chains mined here

const REGTEST_BITS: u32 = 0x207f_ffff;
const T0: u32 = 1_700_000_000;

fn mine(prev: Hash256, merkle_root: Hash256, time: u32) -> RawHeader {
    let mut header = BlockHeader {
        version: 4,
        prev_block_hash: prev,
        merkle_root,
        time,
        bits: REGTEST_BITS,
        nonce: 0,
    };
    while !has_proof_of_work(Network::Regtest, &header) {
        header.nonce += 1;
    }
    RawHeader(header.encode_raw())
}

/// `count` headers on `prev`, ten minutes apart from `time`, with a distinct Merkle root each.
fn mine_chain(prev: Hash256, time: u32, count: u32, salt: u8) -> Vec<RawHeader> {
    let mut out = Vec::new();
    let mut prev = prev;
    for i in 0..count {
        let raw = mine(prev, [salt.wrapping_add(i as u8); 32], time + 600 * i);
        prev = raw.header().hash();
        out.push(raw);
    }
    out
}

/// Heights 0 to 10, from `T0`.
fn regtest_checkpoint() -> Checkpoint {
    Checkpoint {
        network: Network::Regtest,
        height: 0,
        headers: mine_chain([0; 32], T0, 11, 0),
        epoch_start_time: None,
    }
}

fn tip_of(headers: &[RawHeader]) -> Hash256 {
    headers.last().unwrap().header().hash()
}

fn assert_canonical_consistent() {
    let (mut hash, best_height) = BitcoinTimestamps::best().unwrap();
    for height in (10..=best_height).rev() {
        assert_eq!(
            CanonicalChain::<Test>::get(height),
            Some(hash),
            "height {height}"
        );
        hash = Headers::<Test>::get(hash).unwrap().header.prev_block_hash;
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
        let b = mine_chain(a[1].header().hash(), T0 + 7_900, 4, 200);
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
    prev: Hash256,
    time: u32,
    commitment: &Commitment,
    confirmations: u32,
    salt: u8,
) -> Committed {
    let others = [
        transaction(&[(50, vec![0x51])], salt),
        transaction(&[(10, vec![0x51]), (20, vec![0x52])], salt.wrapping_add(1)),
    ];
    let tx = transaction(
        &[
            (0, commitment.script_pubkey()),
            (1_000, vec![0x00, 0x14, 7, 7]),
        ],
        salt.wrapping_add(2),
    );
    let txids: Vec<Hash256> = [&others[0], &others[1], &tx]
        .iter()
        .map(|raw| parse_transaction(raw).unwrap().txid)
        .collect();
    let (root, branch) = merkle(&txids, 2);
    let block = mine(prev, root, time);
    let mut headers = vec![block];
    headers.extend(mine_chain(
        block.header().hash(),
        time + 600,
        confirmations - 1,
        salt,
    ));
    Committed {
        proof: TimestampProof {
            block_hash: block.header().hash(),
            transaction: tx,
            index: 2,
            merkle_branch: branch,
        },
        headers,
    }
}

/// The commitment to era `era` as the chain recorded it.
fn era_commitment(era: u32) -> Commitment {
    let end = EraEnds::<Test>::get(era).unwrap();
    let mut segment_header_prefix = [0; 24];
    if let Some(hash) = end.segment_header_hash {
        segment_header_prefix.copy_from_slice(&hash[..24]);
    }
    Commitment {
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
        let cases: Vec<(Commitment, Error<Test>)> = vec![
            (
                Commitment {
                    genesis_prefix: [1, 2, 3, 4],
                    ..good.clone()
                },
                Error::<Test>::WrongGenesis,
            ),
            (
                Commitment {
                    block_number: PERIOD + 1,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                Commitment {
                    block_number: 2 * PERIOD,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                Commitment {
                    block_number: 0,
                    ..good.clone()
                },
                Error::<Test>::UnknownEra,
            ),
            (
                Commitment {
                    block_hash: [9; 32],
                    ..good.clone()
                },
                Error::<Test>::CommitmentMismatch,
            ),
            (
                Commitment {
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
