//! PoC-6: the Bitcoin side of AIP-5, checked with libbitcoinconsensus (Bitcoin Core's script
//! verification, built from source by the `bitcoinconsensus` crate, with Taproot enabled).
//!
//! It builds, per AIP-5 Section 1 and the scheme `aigg:staking:we-slash-btc:v1`:
//! - the stake output: P2TR with the BIP-341 NUMS internal key and two leaves,
//!   `<T_end> CLTV DROP <P_op> CHECKSIG` and `<P_op> CHECKSIGVERIFY <P_slash> CHECKSIG`;
//! - `P_slash` as the MuSig2 (BIP-327) aggregate of n ceremony parties; witness encryption of
//!   their partial signatures is mocked by an escrow key released when the condition holds;
//! - `tx_slash` (nVersion 3): a provably unspendable Taproot burn output of `V − a` and a P2A
//!   anchor of `a` = 240 sats, signed by the operator with SIGHASH_DEFAULT at registration;
//! - a CPFP child spending the anchor plus a fee input;
//! - the timelock path at and before `T_end`;
//! and checks every input with libbitcoinconsensus, including negative cases.
//!
//! Policy (mempool standardness: TRUC, P2A, package relay) is not checked here: libbitcoinconsensus
//! covers consensus only.
use bitcoin::absolute::LockTime;
use bitcoin::consensus::encode::serialize;
use bitcoin::hashes::{sha256, Hash};
use bitcoin::key::{Keypair, Secp256k1, TapTweak, XOnlyPublicKey};
use bitcoin::opcodes::all::{OP_CHECKSIG, OP_CHECKSIGVERIFY, OP_CLTV, OP_DROP, OP_RETURN};
use bitcoin::script::{Builder, ScriptBuf};
use bitcoin::secp256k1::{Message, SecretKey};
use bitcoin::sighash::{Prevouts, SighashCache, TapSighashType};
use bitcoin::taproot::{LeafVersion, TapLeafHash, TaprootBuilder, TaprootSpendInfo};
use bitcoin::transaction::Version;
use bitcoin::{Amount, OutPoint, Sequence, Transaction, TxIn, TxOut, Txid, Witness};
use musig2::secp::{Point, Scalar};
use musig2::{AggNonce, KeyAggContext, PartialSignature, PubNonce, SecNonce};

const NUMS: &str = "50929b74c1a04954b78b4b6035e97a5e078a5a0f28ec96d547bfee9ace803ac0";
const V: u64 = 100_000_000; // 1 BTC stake
const ANCHOR: u64 = 240;
const T_END: u32 = 1_010_000; // stake term end, a Bitcoin height
const PARTIES: usize = 3;

fn nums() -> XOnlyPublicKey {
    XOnlyPublicKey::from_slice(&hex::decode(NUMS).unwrap()).unwrap()
}

fn seed(tag: &str, i: usize) -> [u8; 32] {
    sha256::Hash::hash(format!("aip5-poc6/{tag}/{i}").as_bytes()).to_byte_array()
}

fn verify_input(tx: &Transaction, spent: &[TxOut], index: usize) -> Result<(), String> {
    let utxos: Vec<bitcoinconsensus::Utxo> = spent
        .iter()
        .map(|o| bitcoinconsensus::Utxo {
            script_pubkey: o.script_pubkey.as_bytes().as_ptr(),
            script_pubkey_len: o.script_pubkey.len() as u32,
            value: o.value.to_sat() as i64,
        })
        .collect();
    let flags = bitcoinconsensus::VERIFY_ALL_PRE_TAPROOT | bitcoinconsensus::VERIFY_TAPROOT;
    bitcoinconsensus::verify_with_flags(
        spent[index].script_pubkey.as_bytes(),
        spent[index].value.to_sat(),
        &serialize(tx),
        Some(&utxos),
        index,
        flags,
    )
    .map_err(|e| format!("{e:?}"))
}

fn check(label: &str, result: Result<(), String>, expect_ok: bool) -> bool {
    let ok = result.is_ok() == expect_ok;
    println!(
        "{} {label}: {}",
        if ok { "PASS" } else { "FAIL" },
        match &result {
            Ok(()) => "valid".to_string(),
            Err(e) => format!("rejected ({e})"),
        }
    );
    ok
}

struct Stake {
    info: TaprootSpendInfo,
    timelock: ScriptBuf,
    slashing: ScriptBuf,
    txout: TxOut,
}

fn stake(secp: &Secp256k1<bitcoin::secp256k1::All>, p_op: XOnlyPublicKey, p_slash: XOnlyPublicKey) -> Stake {
    let timelock = Builder::new()
        .push_int(T_END as i64)
        .push_opcode(OP_CLTV)
        .push_opcode(OP_DROP)
        .push_x_only_key(&p_op)
        .push_opcode(OP_CHECKSIG)
        .into_script();
    let slashing = Builder::new()
        .push_x_only_key(&p_op)
        .push_opcode(OP_CHECKSIGVERIFY)
        .push_x_only_key(&p_slash)
        .push_opcode(OP_CHECKSIG)
        .into_script();
    let info = TaprootBuilder::new()
        .add_leaf(1, timelock.clone())
        .unwrap()
        .add_leaf(1, slashing.clone())
        .unwrap()
        .finalize(secp, nums())
        .unwrap();
    let txout = TxOut {
        value: Amount::from_sat(V),
        script_pubkey: ScriptBuf::new_p2tr_tweaked(info.output_key()),
    };
    Stake { info, timelock, slashing, txout }
}

/// Provably unspendable Taproot burn output: NUMS internal key committing to a single OP_RETURN leaf.
fn burn_spk(secp: &Secp256k1<bitcoin::secp256k1::All>) -> ScriptBuf {
    let leaf = Builder::new().push_opcode(OP_RETURN).into_script();
    let info = TaprootBuilder::new().add_leaf(0, leaf).unwrap().finalize(secp, nums()).unwrap();
    ScriptBuf::new_p2tr_tweaked(info.output_key())
}

fn p2a() -> ScriptBuf {
    ScriptBuf::from_bytes(vec![0x51, 0x02, 0x4e, 0x73])
}

fn leaf_sighash(tx: &Transaction, spent: &[TxOut], index: usize, leaf: &ScriptBuf) -> [u8; 32] {
    let lh = TapLeafHash::from_script(leaf, LeafVersion::TapScript);
    SighashCache::new(tx)
        .taproot_script_spend_signature_hash(index, &Prevouts::All(spent), lh, TapSighashType::Default)
        .unwrap()
        .to_byte_array()
}

fn schnorr(secp: &Secp256k1<bitcoin::secp256k1::All>, kp: &Keypair, msg: [u8; 32]) -> Vec<u8> {
    secp.sign_schnorr_no_aux_rand(&Message::from_digest(msg), kp).as_ref().to_vec()
}

fn script_witness(items: Vec<Vec<u8>>, leaf: &ScriptBuf, info: &TaprootSpendInfo) -> Witness {
    let mut w = Witness::new();
    for i in items {
        w.push(i);
    }
    w.push(leaf.as_bytes());
    w.push(info.control_block(&(leaf.clone(), LeafVersion::TapScript)).unwrap().serialize());
    w
}

/// Ceremony of AIP-5 Section 4 (MuSig2 part): returns (P_slash, key-agg context, parties' keys).
fn ceremony() -> (KeyAggContext, Vec<Scalar>) {
    let sks: Vec<Scalar> = (0..PARTIES).map(|i| Scalar::from_slice(&seed("party", i)).unwrap()).collect();
    let pks: Vec<Point> = sks.iter().map(|k| k.base_point_mul()).collect();
    (KeyAggContext::new(pks).unwrap(), sks)
}

/// Each party signs `msg` (the tx_slash sighash) and "encrypts" its partial signature. The
/// encryption is a mock of witness encryption: XOR with a pad derived from an escrowed release key.
fn sign_and_encrypt(ctx: &KeyAggContext, sks: &[Scalar], msg: [u8; 32]) -> (Vec<[u8; 32]>, AggNonce, Vec<PubNonce>) {
    let agg_pk: Point = ctx.aggregated_pubkey();
    let secnonces: Vec<SecNonce> = sks
        .iter()
        .enumerate()
        .map(|(i, sk)| SecNonce::generate(seed("nonce", i), *sk, agg_pk, msg, b""))
        .collect();
    let pubnonces: Vec<PubNonce> = secnonces.iter().map(|n| n.public_nonce()).collect();
    let agg_nonce = AggNonce::sum(&pubnonces);
    let mut cts = Vec::new();
    for (i, (sk, sn)) in sks.iter().zip(secnonces).enumerate() {
        let ps: PartialSignature = musig2::sign_partial(ctx, *sk, sn, &agg_nonce, msg).unwrap();
        // Verifiable-encryption check stand-in: the partial signature verifies (BIP-327 PartialSigVerify)
        musig2::verify_partial(ctx, ps, &agg_nonce, sk.base_point_mul(), &pubnonces[i], msg).unwrap();
        let pad = seed("we-escrow-pad", i);
        let mut ct: [u8; 32] = ps.serialize();
        for (b, p) in ct.iter_mut().zip(pad) {
            *b ^= p;
        }
        cts.push(ct);
    }
    (cts, agg_nonce, pubnonces)
}

fn decrypt(cts: &[[u8; 32]]) -> Vec<PartialSignature> {
    cts.iter()
        .enumerate()
        .map(|(i, ct)| {
            let pad = seed("we-escrow-pad", i);
            let mut b = *ct;
            for (x, p) in b.iter_mut().zip(pad) {
                *x ^= p;
            }
            PartialSignature::from_slice(&b).unwrap()
        })
        .collect()
}

fn main() {
    let secp = Secp256k1::new();
    let mut all = true;
    println!("libbitcoinconsensus version {}", bitcoinconsensus::version());

    // Keys
    let op = Keypair::from_secret_key(&secp, &SecretKey::from_slice(&seed("operator", 0)).unwrap());
    let p_op = op.x_only_public_key().0;
    let (ctx, party_sks) = ceremony();
    let p_slash = XOnlyPublicKey::from_slice(&ctx.aggregated_pubkey_untweaked::<Point>().serialize_xonly()).unwrap();
    let s = stake(&secp, p_op, p_slash);
    println!("stake output: {} ({} sats), P_slash = MuSig2 of {PARTIES} parties", s.txout.script_pubkey, V);

    // Funding transaction (its own input is not verified here)
    let funding = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn { previous_output: OutPoint::new(Txid::all_zeros(), 0), ..Default::default() }],
        output: vec![s.txout.clone()],
    };
    let stake_outpoint = OutPoint::new(funding.compute_txid(), 0);
    let spent = vec![s.txout.clone()];

    // tx_slash: nVersion 3, burn output and P2A anchor, no fee of its own
    let burn = burn_spk(&secp);
    let mut tx_slash = Transaction {
        version: Version(3),
        lock_time: LockTime::ZERO,
        input: vec![TxIn { previous_output: stake_outpoint, sequence: Sequence::MAX, ..Default::default() }],
        output: vec![
            TxOut { value: Amount::from_sat(V - ANCHOR), script_pubkey: burn.clone() },
            TxOut { value: Amount::from_sat(ANCHOR), script_pubkey: p2a() },
        ],
    };
    let msg = leaf_sighash(&tx_slash, &spent, 0, &s.slashing);
    let sig_op = schnorr(&secp, &op, msg); // published at registration
    let (cts, agg_nonce, _) = sign_and_encrypt(&ctx, &party_sks, msg);
    println!("registration: operator signed tx_slash; {PARTIES} partial signatures verified and encrypted (WE mocked)");

    // Condition met: ciphertexts decrypted, partial signatures aggregated into P_slash's signature
    let partials = decrypt(&cts);
    let agg: [u8; 64] = musig2::aggregate_partial_signatures::<_, musig2::LiftedSignature>(&ctx, &agg_nonce, partials.clone(), msg)
        .unwrap()
        .serialize();
    tx_slash.input[0].witness = script_witness(vec![agg.to_vec(), sig_op.clone()], &s.slashing, &s.info);
    all &= check("tx_slash with operator signature and aggregated P_slash signature", verify_input(&tx_slash, &spent, 0), true);
    println!("     tx_slash: {} vbytes, {} weight units", tx_slash.vsize(), tx_slash.weight().to_wu());

    // Negative: only 2 of 3 partial signatures aggregated
    let two = musig2::aggregate_partial_signatures::<_, musig2::LiftedSignature>(&ctx, &agg_nonce, partials[..2].to_vec(), msg);
    all &= check("aggregation from 2 of 3 partial signatures", two.map(|_| ()).map_err(|e| format!("{e}")), false);
    // Negative: operator signature only, P_slash signature missing or forged by the operator
    let mut t = tx_slash.clone();
    t.input[0].witness = script_witness(vec![schnorr(&secp, &op, msg), sig_op.clone()], &s.slashing, &s.info);
    all &= check("slashing leaf with the operator signing for P_slash", verify_input(&t, &spent, 0), false);
    // Negative: outputs changed (operator redirects the stake to itself) with the original signatures
    let mut t = tx_slash.clone();
    t.output[0].script_pubkey = ScriptBuf::new_p2tr(&secp, p_op, None);
    all &= check("tx_slash with the burn output redirected to the operator", verify_input(&t, &spent, 0), false);
    // Negative: fee taken from the stake (anchor value changed)
    let mut t = tx_slash.clone();
    t.output[0].value = Amount::from_sat(V - ANCHOR - 10_000);
    all &= check("tx_slash with a fee taken from the burn output", verify_input(&t, &spent, 0), false);

    // CPFP child: spends the P2A anchor (no witness) and a fee input, nVersion 3
    let fee_kp = Keypair::from_secret_key(&secp, &SecretKey::from_slice(&seed("fee", 0)).unwrap());
    let (fee_xonly, _) = fee_kp.x_only_public_key();
    let fee_utxo = TxOut { value: Amount::from_sat(100_000), script_pubkey: ScriptBuf::new_p2tr(&secp, fee_xonly, None) };
    let fee_outpoint = OutPoint::new(Txid::from_byte_array(seed("fee-txid", 0)), 0);
    let mut child = Transaction {
        version: Version(3),
        lock_time: LockTime::ZERO,
        input: vec![
            TxIn { previous_output: OutPoint::new(tx_slash.compute_txid(), 1), sequence: Sequence::MAX, ..Default::default() },
            TxIn { previous_output: fee_outpoint, sequence: Sequence::MAX, ..Default::default() },
        ],
        output: vec![TxOut { value: Amount::from_sat(100_000 + ANCHOR - 6_000), script_pubkey: fee_utxo.script_pubkey.clone() }],
    };
    let child_spent = vec![tx_slash.output[1].clone(), fee_utxo.clone()];
    let key_msg = SighashCache::new(&child)
        .taproot_key_spend_signature_hash(1, &Prevouts::All(&child_spent), TapSighashType::Default)
        .unwrap();
    let tweaked = fee_kp.tap_tweak(&secp, None);
    let sig = secp.sign_schnorr_no_aux_rand(&Message::from_digest(key_msg.to_byte_array()), &tweaked.to_keypair());
    child.input[1].witness = Witness::from_slice(&[sig.as_ref()]);
    all &= check("CPFP child, anchor input (P2A, empty witness)", verify_input(&child, &child_spent, 0), true);
    all &= check("CPFP child, fee input (key path)", verify_input(&child, &child_spent, 1), true);
    let package_vsize = tx_slash.vsize() + child.vsize();
    println!("     child: {} vbytes; package {} vbytes pays 6,000 sats ({:.1} sat/vB)", child.vsize(), package_vsize, 6000.0 / package_vsize as f64);

    // Timelock path: operator alone, at T_end and before it
    for (lt, expect) in [(T_END, true), (T_END - 1, false)] {
        let mut t = Transaction {
            version: Version::TWO,
            lock_time: LockTime::from_height(lt).unwrap(),
            input: vec![TxIn { previous_output: stake_outpoint, sequence: Sequence::ENABLE_LOCKTIME_NO_RBF, ..Default::default() }],
            output: vec![TxOut { value: Amount::from_sat(V - 1_000), script_pubkey: ScriptBuf::new_p2tr(&secp, p_op, None) }],
        };
        let m = leaf_sighash(&t, &spent, 0, &s.timelock);
        t.input[0].witness = script_witness(vec![schnorr(&secp, &op, m)], &s.timelock, &s.info);
        all &= check(&format!("timelock leaf with nLockTime {lt} (T_end = {T_END})"), verify_input(&t, &spent, 0), expect);
    }
    // Negative: key-path spend is impossible (NUMS internal key): any signature fails
    let mut t = tx_slash.clone();
    t.input[0].witness = Witness::from_slice(&[schnorr(&secp, &op, msg)]);
    all &= check("key-path spend of the stake output", verify_input(&t, &spent, 0), false);

    println!("\n{}", if all { "ALL CHECKS PASSED" } else { "SOME CHECKS FAILED" });
    std::process::exit(if all { 0 } else { 1 });
}
