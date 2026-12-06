//! The retrieval challenge and the publish challenge end to end on full-size records.

use kzg::{Fr as _, G1, G1Mul};
use rand::RngExt;
use rust_kzg_blst::consts::G1_GENERATOR;
use sp_data_domain::challenge::*;
use sp_data_domain::curve::{self, Fr};
use sp_data_domain::{RECORD_SCALARS, Record, Setup, merkle, publish};

fn random_record(setup: &Setup, seed: u8) -> Record {
    let mut rng = rand::rng();
    let payload: Vec<u8> = (0..RECORD_SCALARS * 31)
        .map(|i| if i % 97 == 0 { seed } else { rng.random() })
        .collect();
    Record::from_payload(setup, &payload).unwrap()
}

fn randomness(width: usize) -> Vec<[u8; 64]> {
    let mut rng = rand::rng();
    (0..width)
        .map(|_| {
            let mut b = [0u8; 64];
            rng.fill(&mut b[..]);
            b
        })
        .collect()
}

fn commit(width: u32) -> (Commit, [u8; 32]) {
    let salt = [7u8; 32];
    (
        Commit {
            deployment_id: [1; 32],
            object_id: [2; 32],
            respondent_id: [3; 32],
            challenger_id: [4; 32],
            nonce: 9,
            salt_commit: salt_commit(&salt),
            width,
            commit_height: 1_000,
        },
        salt,
    )
}

#[test]
fn honest_challenge_passes_and_data_is_needed() {
    let setup = Setup::get();
    let records: Vec<Record> = (0..3).map(|i| random_record(&setup, i)).collect();
    let coms: Vec<[u8; 48]> = records.iter().map(|r| r.commitment_bytes()).collect();
    let root = merkle::root(&coms);
    for width in [1u32, 2, 4] {
        let (c, salt) = commit(width);
        let id = c.id();
        let d = derive(&id, &[5; 32], &salt, 3, width);
        assert_eq!(d.alphas.len(), width as usize);
        let rec = &records[d.record_index as usize];
        // the commitment's path to the registry root
        let path = merkle::path(&coms, d.record_index as usize);
        assert!(merkle::verify(
            &root,
            3,
            d.record_index as usize,
            &rec.commitment_bytes(),
            &path
        ));
        let (published, k) = encapsulate(&setup, &id, rec, &d.alphas, &randomness(width as usize));
        let checked = check_published(&published, width as usize).unwrap();
        // honest replica recovers the key
        let (k2, _) = decapsulate(&setup, &id, rec, &d.alphas, &checked.cts);
        assert_eq!(k2, k);
        assert!(answer_ok(&published.key_hash, &k2));
        // a replica holding a different record does not
        let other = &records[(d.record_index as usize + 1) % 3];
        let (k3, _) = decapsulate(&setup, &id, other, &d.alphas, &checked.cts);
        assert!(!answer_ok(&published.key_hash, &k3));
    }
}

#[test]
fn disputes() {
    let setup = Setup::get();
    let rec = random_record(&setup, 1);
    let (c, salt) = commit(2);
    let id = c.id();
    let d = derive(&id, &[5; 32], &salt, 1, 2);

    // D1: the challenger published a wrong β_0
    let (mut p, _) = encapsulate(&setup, &id, &rec, &d.alphas, &randomness(2));
    p.betas[0] = Fr::from_u64(12345).to_bytes();
    let checked = check_published(&p, 2).unwrap();
    let true_beta = rec.evaluate(&d.alphas[0]);
    let proof = rec.open(&setup, &d.alphas[0]);
    assert!(dispute_d1(
        &setup.verifier(),
        &checked,
        &d.alphas[0],
        0,
        &true_beta,
        &proof
    ));
    // D1 with the published (equal) value, or a bad proof, is not upheld
    let (p_ok, _) = encapsulate(&setup, &id, &rec, &d.alphas, &randomness(2));
    let checked_ok = check_published(&p_ok, 2).unwrap();
    assert!(!dispute_d1(
        &setup.verifier(),
        &checked_ok,
        &d.alphas[0],
        0,
        &true_beta,
        &proof
    ));
    assert!(!dispute_d1(
        &setup.verifier(),
        &checked,
        &d.alphas[0],
        0,
        &true_beta.add(&Fr::one()),
        &proof
    ));

    // D2: correct β but a ciphertext for another point
    let (mut p2, _) = encapsulate(&setup, &id, &rec, &d.alphas, &randomness(2));
    let (p_other, _) = encapsulate(
        &setup,
        &id,
        &rec,
        &[d.alphas[1], d.alphas[0]],
        &randomness(2),
    );
    p2.cts[0] = p_other.cts[0];
    let checked2 = check_published(&p2, 2).unwrap();
    let (k, proofs) = decapsulate(&setup, &id, &rec, &d.alphas, &checked2.cts);
    assert!(!answer_ok(&p2.key_hash, &k));
    assert_eq!(
        dispute_d2(
            &setup.verifier(),
            &id,
            &checked2,
            &d.alphas,
            &p2.key_hash,
            &proofs
        ),
        D2::ChallengerFault
    );

    // D2: an arbitrary key hash
    let (mut p3, _) = encapsulate(&setup, &id, &rec, &d.alphas, &randomness(2));
    p3.key_hash = [9; 32];
    let checked3 = check_published(&p3, 2).unwrap();
    let (_, proofs3) = decapsulate(&setup, &id, &rec, &d.alphas, &checked3.cts);
    assert_eq!(
        dispute_d2(
            &setup.verifier(),
            &id,
            &checked3,
            &d.alphas,
            &p3.key_hash,
            &proofs3
        ),
        D2::ChallengerFault
    );

    // D2 on a well-formed challenge: Passed (the respondent could have answered)
    let (_, proofs_ok) = decapsulate(&setup, &id, &rec, &d.alphas, &checked_ok.cts);
    assert_eq!(
        dispute_d2(
            &setup.verifier(),
            &id,
            &checked_ok,
            &d.alphas,
            &p_ok.key_hash,
            &proofs_ok
        ),
        D2::Passed
    );

    // D2 with a bad opening: rejected
    let mut bad = proofs_ok.clone();
    bad[1] = bad[1].add(&G1_GENERATOR);
    assert_eq!(
        dispute_d2(
            &setup.verifier(),
            &id,
            &checked_ok,
            &d.alphas,
            &p_ok.key_hash,
            &bad
        ),
        D2::Rejected
    );
}

#[test]
fn malformed_publications() {
    let setup = Setup::get();
    let rec = random_record(&setup, 2);
    let (c, salt) = commit(1);
    let id = c.id();
    let d = derive(&id, &[5; 32], &salt, 1, 1);
    let (p, _) = encapsulate(&setup, &id, &rec, &d.alphas, &randomness(1));
    let mut q = p.clone();
    q.betas[0] = [0xff; 32]; // above r
    assert_eq!(check_published(&q, 1).err(), Some(Malformed::Beta(0)));
    let mut q = p.clone();
    q.cts[0][5] ^= 0x40; // off curve or not canonical
    assert_eq!(check_published(&q, 1).err(), Some(Malformed::Ciphertext(0)));
    let mut q = p.clone();
    q.cts[0] = [0; 96];
    q.cts[0][0] = 0xc0; // the identity
    assert_eq!(check_published(&q, 1).err(), Some(Malformed::Ciphertext(0)));
    // The identity commitment is accepted (an all-zero record commits to it); an identity
    // ciphertext, above, is not, since it would make the key public for any record.
    let mut q = p.clone();
    q.com = [0; 48];
    q.com[0] = 0xc0;
    assert!(check_published(&q, 1).is_ok());
    let mut q = p.clone();
    q.com[5] ^= 0x40; // off curve or not canonical
    assert_eq!(check_published(&q, 1).err(), Some(Malformed::Commitment));
    assert_eq!(check_published(&p, 2).err(), Some(Malformed::Width));
}

#[test]
fn derivations() {
    let (c, salt) = commit(4);
    let id = c.id();
    let a = derive(&id, &[5; 32], &salt, 1_000, 4);
    let b = derive(&id, &[5; 32], &salt, 1_000, 4);
    assert_eq!(a.record_index, b.record_index);
    assert!(a.alphas.iter().zip(&b.alphas).all(|(x, y)| x.equals(y)));
    // the beacon, the salt and the commit fields all change the result
    let e = derive(&id, &[6; 32], &salt, 1_000, 4);
    assert!(!a.alphas[0].equals(&e.alphas[0]));
    let mut c2 = c;
    c2.nonce += 1;
    assert_ne!(c2.id(), id);
    // roots of unity of any power-of-two order are rejected
    let setup = Setup::get();
    use kzg::FFTSettings;
    let w = setup.fft.get_expanded_roots_of_unity_at(3);
    assert!(curve::in_power_of_two_subgroup(&w));
    assert!(!acceptable(&w, &[]));
    assert!(!acceptable(&Fr::zero(), &[]));
    assert!(!acceptable(&a.alphas[0], &a.alphas));
    assert!(a.alphas.iter().all(|x| !curve::in_power_of_two_subgroup(x)));
    // known-answer vector of the identifier digest
    assert_eq!(
        hex::encode(blake3::hash(SCHEME_ID.as_bytes()).as_bytes()),
        "6b2253d9c446c0167e792cd523531e3212a5a5f53818e6660b8a030e3f2c3222"
    );
}

#[test]
fn publish_challenge() {
    let setup = Setup::get();
    let rec = random_record(&setup, 3);
    let data: Vec<[u8; 32]> = rec.values.iter().map(|v| v.to_bytes()).collect();
    // the barycentric evaluation equals the coefficient-form evaluation
    let z = Fr::from_u64(987_654_321);
    assert!(
        publish::evaluate_barycentric(&rec.values, &z)
            .unwrap()
            .equals(&rec.evaluate(&z))
    );
    let (y, proof) = publish::answer(&setup, &rec);
    assert_eq!(
        publish::verify(
            &setup.verifier(),
            &rec.commitment_bytes(),
            &data,
            &y,
            &proof
        ),
        Ok(())
    );
    // the encoded form (ingestion and reads check the same proof, `poc5_fs_ingest`)
    let com = rec.commitment_bytes();
    let (yb, pb) = (y.to_bytes(), proof.to_bytes());
    assert_eq!(
        publish::verify_encoded(&setup.verifier(), &com, &data, &yb, &pb),
        Ok(())
    );
    assert_eq!(
        publish::verify_encoded(&setup.verifier(), &com, &data, &[0xff; 32], &pb),
        Err(publish::PublishError::Encoding)
    );
    assert_eq!(
        publish::verify_encoded(&setup.verifier(), &com, &data, &yb, &[0; 48]),
        Err(publish::PublishError::Encoding)
    );
    // one wrong scalar: the point moves and the value no longer matches the opening
    let mut wrong = data.clone();
    wrong[100][31] ^= 1;
    assert!(
        publish::verify(
            &setup.verifier(),
            &rec.commitment_bytes(),
            &wrong,
            &y,
            &proof
        )
        .is_err()
    );
    // a forger that recomputes y for its wrong data still lacks the opening
    let wrong_vals: Vec<Fr> = wrong.iter().map(|b| curve::fr_decode(b).unwrap()).collect();
    let z2 = publish::point(&rec.commitment_bytes(), &wrong);
    let y2 = publish::evaluate_barycentric(&wrong_vals, &z2).unwrap();
    assert_eq!(
        publish::verify(
            &setup.verifier(),
            &rec.commitment_bytes(),
            &wrong,
            &y2,
            &proof
        ),
        Err(publish::PublishError::BadOpening)
    );
    assert_eq!(
        publish::verify(
            &setup.verifier(),
            &rec.commitment_bytes(),
            &data[..10],
            &y,
            &proof
        ),
        Err(publish::PublishError::Length)
    );
    let _ = G1_GENERATOR.mul(&y);
}
