//! Native costs of Data Domain challenges on full-size Subspace records (one core).
//!
//! cargo run --release -p sp-data-domain --example costs

use kzg::Fr as _;
use rand::RngExt;
use sp_data_domain::challenge::*;
use sp_data_domain::{RECORD_SCALARS, Record, Setup, curve, merkle, publish};
use std::time::Instant;

fn time<T>(reps: u32, mut f: impl FnMut() -> T) -> (f64, T) {
    let mut out = f();
    let start = Instant::now();
    for _ in 0..reps {
        out = f();
    }
    (start.elapsed().as_secs_f64() * 1e3 / f64::from(reps), out)
}

fn main() {
    let start = Instant::now();
    let setup = Setup::get();
    println!(
        "load reference string and domain: {:.0} ms (once per process)",
        start.elapsed().as_secs_f64() * 1e3
    );
    let mut rng = rand::rng();
    let payload: Vec<u8> = (0..RECORD_SCALARS * 31).map(|_| rng.random()).collect();
    let (t, rec) = time(3, || Record::from_payload(&setup, &payload).unwrap());
    println!("record polynomial and commitment (inverse FFT 2^15 + MSM 2^15): {t:.1} ms");

    let (c, salt) = (
        Commit {
            deployment_id: [1; 32],
            object_id: [2; 32],
            respondent_id: [3; 32],
            challenger_id: [4; 32],
            nonce: 1,
            salt_commit: salt_commit(&[7; 32]),
            width: 4,
            commit_height: 1,
        },
        [7u8; 32],
    );
    let id = c.id();
    let (t, d) = time(1000, || derive(&id, &[5; 32], &salt, 4096, 4));
    println!("derivations (record index and 4 points): {:.3} ms", t);
    let (t, _) = time(10, || rec.open(&setup, &d.alphas[0]));
    println!("opening at a point outside the domain (division + MSM 2^15): {t:.1} ms");
    let (t, _) = time(10, || rec.evaluate(&d.alphas[0]));
    println!("evaluation f(α) (Horner, 2^15): {t:.2} ms");

    let rnd = |n: usize| -> Vec<[u8; 64]> {
        let mut r = rand::rng();
        (0..n)
            .map(|_| {
                let mut b = [0u8; 64];
                r.fill(&mut b[..]);
                b
            })
            .collect()
    };
    for width in [1usize, 4] {
        let alphas = &d.alphas[..width];
        let rr = rnd(width);
        let (t_enc, (published, k)) = time(10, || encapsulate(&setup, &id, &rec, alphas, &rr));
        let (t_chk, checked) = time(100, || check_published(&published, width).unwrap());
        let (t_dec, (k2, proofs)) =
            time(5, || decapsulate(&setup, &id, &rec, alphas, &checked.cts));
        assert_eq!(k, k2);
        let (t_ans, ok) = time(10_000, || answer_ok(&published.key_hash, &k2));
        assert!(ok);
        let (t_d2, out) = time(10, || {
            dispute_d2(
                &setup.verifier(),
                &id,
                &checked,
                alphas,
                &published.key_hash,
                &proofs,
            )
        });
        assert_eq!(out, D2::Passed);
        println!(
            "ℓ = {width}: encapsulate {t_enc:.1} ms (includes f(α)); check publication {t_chk:.2} ms; \
             decapsulate {t_dec:.1} ms (includes openings); answer check {:.4} ms; D2 {t_d2:.1} ms",
            t_ans
        );
    }
    let a = d.alphas[0];
    let beta = rec.evaluate(&a);
    let proof = rec.open(&setup, &a);
    let (t, ok) = time(50, || {
        sp_data_domain::check_opening(&setup.verifier(), &rec.commitment, &a, &beta, &proof)
    });
    assert!(ok);
    println!("D1 / one KZG check at an arbitrary point: {t:.2} ms");
    let ct = curve::g2_decode(&encapsulate(&setup, &id, &rec, &[a], &rnd(1)).0.cts[0]).unwrap();
    let (t, _) = time(50, || curve::pairing(&proof, &ct));
    println!("one pairing with GT serialization: {t:.2} ms");

    let data: Vec<[u8; 32]> = rec.values.iter().map(|v| v.to_bytes()).collect();
    let (t, (y, pi)) = time(5, || publish::answer(&setup, &rec));
    println!("publish answer (respondent: point, f(z), opening): {t:.1} ms");
    let (t, _) = time(5, || {
        publish::evaluate_barycentric(&rec.values, &curve::hash_to_fr(b"z"))
    });
    println!("barycentric evaluation over 2^15 (one batch inversion): {t:.1} ms");
    let (t, r) = time(5, || {
        publish::verify(&setup.verifier(), &rec.commitment_bytes(), &data, &y, &pi)
    });
    assert_eq!(r, Ok(()));
    println!(
        "publish verify (decode 2^15 scalars, hash, barycentric, KZG check): {t:.1} ms; payload {} bytes",
        data.len() * 32 + 48 + 32 + 48
    );

    let coms: Vec<[u8; 48]> = (0..4096u32)
        .map(|i| {
            let mut c = [0u8; 48];
            c[..4].copy_from_slice(&i.to_le_bytes());
            c
        })
        .collect();
    let (t, root) = time(10, || merkle::root(&coms));
    let p = merkle::path(&coms, 1234);
    let (t2, ok) = time(10_000, || {
        merkle::verify(&root, 4096, 1234, &coms[1234], &p)
    });
    assert!(ok);
    println!(
        "Merkle root over 4,096 commitments (4 GiB object): {t:.2} ms; path of {} hashes verified in {:.4} ms",
        p.len(),
        t2
    );
    let _ = curve::Fr::one();
}
