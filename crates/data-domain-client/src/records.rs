//! Objects as `subspace-record-v1` records: chunking, commitments, and checks.
//!
//! An object's payload is cut into records of 2^15 chunks of 31 bytes (1,015,808 bytes; the
//! last record zero-padded). Chunk `i` becomes the scalar `0x00 ‖ chunk` (32 bytes, big-endian),
//! the archiver's mapping (`Scalar::from(&[u8; 31])` in `subspace-kzg`), and a record's
//! commitment is the KZG commitment of the inverse FFT of its 2^15 scalars, as
//! `sp_data_domain::Record` and the archiver compute it (checked against
//! `subspace-data-segments` in this module's tests).
//!
//! On the wire and on disk a record is its padded 1,015,808 payload bytes.
//!
//! **Fiat–Shamir record openings** (`poc5_fs_ingest`). A [`RecordOpening`] `(y, π)` proves
//! that a record's scalars are the values of the polynomial committed in its commitment: `π`
//! opens the commitment to `y` at `z = HashToFr(tag ‖ com ‖ BLAKE3(scalars))`, the publish
//! challenge's point (`sp_data_domain::publish::point`), and the checker evaluates the record's
//! own values at `z` by the barycentric formula. Checking costs about 10 ms instead of the
//! 2^15-point MSM of a fresh commitment (about 315 ms); computing it costs the prover one more
//! MSM. [`check`] applies a [`VerifyMode`]: by opening, or by recomputing the commitment (the
//! step-4 path, kept for comparison and audits).

use crate::types::Commitment;
use kzg::{FFTFr, Fr as _, G1 as _};
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::poly::FsPoly;
use sp_data_domain::{RECORD_SCALARS, Record, Setup, Verifier, publish};
use std::time::{Duration, Instant};

/// Payload bytes per chunk.
pub const CHUNK_BYTES: usize = 31;
/// Payload bytes per record (2^15 × 31).
pub const RECORD_PAYLOAD: usize = RECORD_SCALARS * CHUNK_BYTES;

/// Splits `payload` into records of exactly [`RECORD_PAYLOAD`] bytes, zero-padding the last.
pub fn split(payload: &[u8]) -> Vec<Vec<u8>> {
    if payload.is_empty() {
        return Vec::new();
    }
    payload
        .chunks(RECORD_PAYLOAD)
        .map(|c| {
            let mut r = c.to_vec();
            r.resize(RECORD_PAYLOAD, 0);
            r
        })
        .collect()
}

/// A record's 2^15 scalars (`0x00 ‖ chunk`).
pub fn scalars(record: &[u8]) -> Vec<[u8; 32]> {
    let mut out = vec![[0u8; 32]; RECORD_SCALARS];
    for (s, c) in out.iter_mut().zip(record.chunks(CHUNK_BYTES)) {
        s[1..1 + c.len()].copy_from_slice(c);
    }
    out
}

/// A record's payload from its scalars; `None` unless every scalar is of the form
/// `0x00 ‖ chunk` and there are 2^15 of them.
pub fn payload_from_scalars(scalars: &[[u8; 32]]) -> Option<Vec<u8>> {
    if scalars.len() != RECORD_SCALARS || scalars.iter().any(|s| s[0] != 0) {
        return None;
    }
    let mut out = Vec::with_capacity(RECORD_PAYLOAD);
    for s in scalars {
        out.extend_from_slice(&s[1..]);
    }
    Some(out)
}

/// A record's commitment (inverse FFT and a 2^15-point MSM).
pub fn commit(setup: &Setup, record: &[u8]) -> Result<Commitment, String> {
    if record.len() > RECORD_PAYLOAD {
        return Err("record longer than 1,015,808 bytes".into());
    }
    Ok(Record::from_payload(setup, record)?.commitment_bytes())
}

/// Whether `record` has commitment `expected`.
pub fn verify(setup: &Setup, record: &[u8], expected: &Commitment) -> bool {
    record.len() == RECORD_PAYLOAD && commit(setup, record).is_ok_and(|c| &c == expected)
}

/// A record as a polynomial with a commitment already known (from the chain), without the
/// MSM of a fresh commitment: what a replica or challenger needs to open or encapsulate.
pub fn record_with_commitment(
    setup: &Setup,
    record: &[u8],
    commitment: &Commitment,
) -> Result<Record, String> {
    if record.len() != RECORD_PAYLOAD {
        return Err("record is not 1,015,808 bytes".into());
    }
    let values = scalars(record)
        .iter()
        .map(|s| FsFr::from_bytes(s))
        .collect::<Result<Vec<_>, _>>()?;
    let coeffs = setup.fft.fft_fr(&values, true)?;
    let commitment = FsG1::from_bytes(commitment)?;
    Ok(Record {
        values,
        poly: FsPoly { coeffs },
        commitment,
    })
}

/// A Fiat–Shamir opening of a record against its commitment: `π` opens the commitment to `y` at
/// the publish challenge's point `z = HashToFr(tag ‖ com ‖ BLAKE3(scalars))`. The same
/// `(y, π)` is a valid publish answer for the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordOpening {
    /// `f(z)`, a canonical 32-byte big-endian scalar.
    pub y: [u8; 32],
    /// `π`, a 48-byte compressed `G1` point.
    pub proof: [u8; 48],
}

impl RecordOpening {
    /// Encoded size: `y ‖ π`.
    pub const BYTES: usize = 80;

    pub fn to_bytes(&self) -> [u8; Self::BYTES] {
        let mut out = [0u8; Self::BYTES];
        out[..32].copy_from_slice(&self.y);
        out[32..].copy_from_slice(&self.proof);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::BYTES {
            return None;
        }
        Some(Self {
            y: bytes[..32].try_into().ok()?,
            proof: bytes[32..].try_into().ok()?,
        })
    }
}

/// The opening of a record whose polynomial is known (one division and one 2^15-point MSM).
pub fn open(setup: &Setup, record: &Record) -> RecordOpening {
    let (y, proof) = publish::answer(setup, record);
    RecordOpening {
        y: y.to_bytes(),
        proof: proof.to_bytes(),
    }
}

/// A record's commitment and opening, sharing one inverse FFT (two MSMs).
pub fn commit_and_open(
    setup: &Setup,
    record: &[u8],
) -> Result<(Commitment, RecordOpening), String> {
    if record.len() > RECORD_PAYLOAD {
        return Err("record longer than 1,015,808 bytes".into());
    }
    let rec = Record::from_payload(setup, record)?;
    Ok((rec.commitment_bytes(), open(setup, &rec)))
}

/// The opening of a stored record whose commitment is known from the chain (inverse FFT and one
/// MSM): what an operator computes once to serve a record it holds without an opening.
pub fn opening_for(
    setup: &Setup,
    record: &[u8],
    commitment: &Commitment,
) -> Result<RecordOpening, String> {
    Ok(open(
        setup,
        &record_with_commitment(setup, record, commitment)?,
    ))
}

/// Whether `opening` proves that `record` (exactly [`RECORD_PAYLOAD`] bytes) matches
/// `commitment`: the publish check (`sp_data_domain::publish::verify_encoded`) on the record's
/// scalars. About 10 ms; no MSM.
pub fn verify_opening(
    verifier: &Verifier,
    record: &[u8],
    commitment: &Commitment,
    opening: &RecordOpening,
) -> bool {
    record.len() == RECORD_PAYLOAD
        && publish::verify_encoded(
            verifier,
            commitment,
            &scalars(record),
            &opening.y,
            &opening.proof,
        )
        .is_ok()
}

/// How a party checks a record it receives against its commitment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VerifyMode {
    /// Recompute the commitment (inverse FFT and a 2^15-point MSM, about 315 ms). An opening
    /// that comes with the record is checked as well. The step-4 path; for audits.
    #[default]
    Recompute,
    /// Check the record's Fiat–Shamir opening (about 10 ms); recompute only when no opening
    /// comes with the record.
    Opening,
}

/// How a record was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckedBy {
    Opening,
    Recompute,
}

/// Why a record was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckError {
    /// The data does not match the commitment (or is not a full record).
    Mismatch,
    /// The opening that came with the record does not verify.
    BadOpening,
}

/// Checks `record` against `commitment` under `mode`, with the opening that came with it, if any.
pub fn check(
    setup: &Setup,
    mode: VerifyMode,
    record: &[u8],
    commitment: &Commitment,
    opening: Option<&RecordOpening>,
) -> Result<CheckedBy, CheckError> {
    if record.len() != RECORD_PAYLOAD {
        return Err(CheckError::Mismatch);
    }
    if let Some(o) = opening
        && !verify_opening(&setup.verifier(), record, commitment, o)
    {
        return Err(CheckError::BadOpening);
    }
    match (mode, opening) {
        (VerifyMode::Opening, Some(_)) => Ok(CheckedBy::Opening),
        _ => verify(setup, record, commitment)
            .then_some(CheckedBy::Recompute)
            .ok_or(CheckError::Mismatch),
    }
}

/// Commitments of `records`, computed on `threads` threads.
pub fn commit_all(
    setup: &Setup,
    records: &[Vec<u8>],
    threads: usize,
) -> Result<Vec<Commitment>, String> {
    let threads = threads.clamp(1, records.len().max(1));
    let per = records.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> = records
            .chunks(per)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|r| commit(setup, r))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        let mut out = Vec::with_capacity(records.len());
        for h in handles {
            out.extend(
                h.join()
                    .map_err(|_| "commit thread panicked".to_string())??,
            );
        }
        Ok(out)
    })
}

/// Commitments and openings of `records`, computed on `threads` threads.
pub fn commit_and_open_all(
    setup: &Setup,
    records: &[Vec<u8>],
    threads: usize,
) -> Result<Vec<(Commitment, RecordOpening)>, String> {
    let threads = threads.clamp(1, records.len().max(1));
    let per = records.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> = records
            .chunks(per)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|r| commit_and_open(setup, r))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        let mut out = Vec::with_capacity(records.len());
        for h in handles {
            out.extend(
                h.join()
                    .map_err(|_| "commit thread panicked".to_string())??,
            );
        }
        Ok(out)
    })
}

/// An object ready to create: its records, their commitments, and (optionally) their openings.
#[derive(Clone)]
pub struct PreparedObject {
    /// Records of [`RECORD_PAYLOAD`] bytes.
    pub records: Vec<Vec<u8>>,
    pub commitments: Vec<Commitment>,
    /// One Fiat–Shamir opening per record, sent with it on upload; empty if not computed.
    pub openings: Vec<RecordOpening>,
    /// Payload bytes before padding.
    pub size: u64,
    /// Time spent computing commitments (and openings, if any).
    pub commit_time: Duration,
}

impl PreparedObject {
    /// Chunks and commits `payload` on `threads` threads.
    pub fn new(payload: &[u8], threads: usize) -> Result<Self, String> {
        if payload.is_empty() {
            return Err("empty object".into());
        }
        let setup = Setup::get();
        let records = split(payload);
        let start = Instant::now();
        let commitments = commit_all(&setup, &records, threads)?;
        Ok(Self {
            records,
            commitments,
            openings: Vec::new(),
            size: payload.len() as u64,
            commit_time: start.elapsed(),
        })
    }

    /// Chunks `payload`, and commits and opens each record, on `threads` threads.
    pub fn with_openings(payload: &[u8], threads: usize) -> Result<Self, String> {
        if payload.is_empty() {
            return Err("empty object".into());
        }
        let setup = Setup::get();
        let records = split(payload);
        let start = Instant::now();
        let (commitments, openings) = commit_and_open_all(&setup, &records, threads)?
            .into_iter()
            .unzip();
        Ok(Self {
            records,
            commitments,
            openings,
            size: payload.len() as u64,
            commit_time: start.elapsed(),
        })
    }

    /// Chunks and commits `payload`, with openings if `mode` is [`VerifyMode::Opening`].
    pub fn for_mode(payload: &[u8], threads: usize, mode: VerifyMode) -> Result<Self, String> {
        match mode {
            VerifyMode::Recompute => Self::new(payload, threads),
            VerifyMode::Opening => Self::with_openings(payload, threads),
        }
    }

    /// The opening of record `index`, if computed.
    pub fn opening(&self, index: usize) -> Option<RecordOpening> {
        self.openings.get(index).copied()
    }

    /// The registry's root over the commitments.
    pub fn root(&self) -> [u8; 32] {
        sp_data_domain::merkle::root(&self.commitments)
    }
}

/// The object's payload from its records, cut to `size`.
pub fn join(records: &[Vec<u8>], size: u64) -> Vec<u8> {
    let mut out: Vec<u8> = records.iter().flatten().copied().collect();
    out.truncate(size as usize);
    out
}

/// Bytes of a `G1` point, for openings.
pub fn g1_bytes(p: &FsG1) -> [u8; 48] {
    p.to_bytes()
}

/// Bytes of a scalar.
pub fn fr_bytes(f: &FsFr) -> [u8; 32] {
    f.to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u64 * 2_654_435_761 % 251) as u8 ^ seed)
            .collect()
    }

    #[test]
    fn chunking_round_trips() {
        let p = payload(RECORD_PAYLOAD * 2 + 1234, 7);
        let recs = split(&p);
        assert_eq!(recs.len(), 3);
        assert!(recs.iter().all(|r| r.len() == RECORD_PAYLOAD));
        assert_eq!(join(&recs, p.len() as u64), p);
        for r in &recs {
            assert_eq!(payload_from_scalars(&scalars(r)).as_deref(), Some(&r[..]));
        }
        let mut bad = scalars(&recs[0]);
        bad[17][0] = 1;
        assert!(payload_from_scalars(&bad).is_none());
    }

    /// The commitment equals the archiver's (`subspace-data-segments::builder::record_commitment`
    /// over the record's 32-byte chunks, built with `Scalar::from(&[u8; 31])`), and a record
    /// built with a known commitment opens the same as one committed afresh.
    #[test]
    fn commitments_match_the_archiver() {
        use subspace_core_primitives::ScalarBytes;
        let setup = Setup::get();
        let rec = split(&payload(RECORD_PAYLOAD - 100, 3)).remove(0);
        let ours = commit(&setup, &rec).unwrap();
        let chunks: Vec<[u8; ScalarBytes::FULL_BYTES]> = rec
            .as_chunks::<{ ScalarBytes::SAFE_BYTES }>()
            .0
            .iter()
            .map(|c| subspace_kzg::Scalar::from(c).to_bytes())
            .collect();
        let kzg = subspace_kzg::Kzg::new();
        let theirs = subspace_data_segments::builder::record_commitment(&kzg, &chunks).unwrap();
        assert_eq!(ours, theirs.to_bytes());
        assert!(verify(&setup, &rec, &ours));
        let mut corrupt = rec.clone();
        corrupt[5000] ^= 1;
        assert!(!verify(&setup, &corrupt, &ours));

        let known = record_with_commitment(&setup, &rec, &ours).unwrap();
        let fresh = Record::from_payload(&setup, &rec).unwrap();
        let x = sp_data_domain::curve::hash_to_fr(b"point");
        assert!(known.evaluate(&x).equals(&fresh.evaluate(&x)));
    }

    /// A record's Fiat–Shamir opening is accepted with the record and its commitment, and is
    /// the publish answer for it; a wrong opening, another record's opening, or data that does
    /// not match the commitment are rejected, in both modes.
    #[test]
    fn openings_check_and_reject() {
        let setup = Setup::get();
        let recs = split(&payload(RECORD_PAYLOAD * 2, 9));
        let (c0, o0) = commit_and_open(&setup, &recs[0]).unwrap();
        let (c1, o1) = commit_and_open(&setup, &recs[1]).unwrap();
        assert_eq!(c0, commit(&setup, &recs[0]).unwrap());
        // An operator's opening from the chain's commitment is the writer's.
        assert_eq!(opening_for(&setup, &recs[0], &c0).unwrap(), o0);
        // And it is a valid publish answer.
        assert!(
            sp_data_domain::publish::verify_encoded(
                &setup.verifier(),
                &c0,
                &scalars(&recs[0]),
                &o0.y,
                &o0.proof
            )
            .is_ok()
        );
        let ok = |mode, r: &[u8], c, o: Option<&RecordOpening>| check(&setup, mode, r, c, o);
        use VerifyMode::*;
        assert_eq!(
            ok(Opening, &recs[0], &c0, Some(&o0)),
            Ok(CheckedBy::Opening)
        );
        assert_eq!(
            ok(Recompute, &recs[0], &c0, Some(&o0)),
            Ok(CheckedBy::Recompute)
        );
        assert_eq!(ok(Opening, &recs[0], &c0, None), Ok(CheckedBy::Recompute));
        // A wrong opening: another y, a proof for another point, or garbage bytes.
        let mut wrong_y = o0;
        wrong_y.y = o1.y;
        let mut wrong_pi = o0;
        wrong_pi.proof = o1.proof;
        let mut garbage = o0;
        garbage.proof[5] ^= 1;
        for bad in [wrong_y, wrong_pi, garbage] {
            for mode in [Opening, Recompute] {
                assert_eq!(
                    ok(mode, &recs[0], &c0, Some(&bad)),
                    Err(CheckError::BadOpening)
                );
            }
        }
        // The opening of another record.
        assert_eq!(
            ok(Opening, &recs[0], &c0, Some(&o1)),
            Err(CheckError::BadOpening)
        );
        // A record that does not match the commitment: with the true record's opening, with
        // its own valid opening (for its own commitment), and without an opening.
        let mut tampered = recs[0].clone();
        tampered[1234] ^= 1;
        let (_, o_t) = commit_and_open(&setup, &tampered).unwrap();
        assert_eq!(
            ok(Opening, &tampered, &c0, Some(&o0)),
            Err(CheckError::BadOpening)
        );
        assert_eq!(
            ok(Opening, &tampered, &c0, Some(&o_t)),
            Err(CheckError::BadOpening)
        );
        assert_eq!(ok(Opening, &tampered, &c0, None), Err(CheckError::Mismatch));
        // Another record presented under record 1's commitment with record 0's opening.
        assert_eq!(
            ok(Opening, &recs[0], &c1, Some(&o0)),
            Err(CheckError::BadOpening)
        );
        // A short record.
        assert_eq!(
            ok(Opening, &recs[0][..1000], &c0, Some(&o0)),
            Err(CheckError::Mismatch)
        );
        assert_eq!(RecordOpening::from_bytes(&o0.to_bytes()), Some(o0));
    }

    /// An all-zero record (a run of zeros in a payload) commits to the identity point and its
    /// opening is the identity: both modes accept it, and the opening is a valid publish answer.
    #[test]
    fn zero_record_opens() {
        let setup = Setup::get();
        let rec = vec![0u8; RECORD_PAYLOAD];
        let (com, o) = commit_and_open(&setup, &rec).unwrap();
        assert_eq!(com[0], 0xc0, "the identity");
        for mode in [VerifyMode::Opening, VerifyMode::Recompute] {
            assert!(
                check(&setup, mode, &rec, &com, Some(&o)).is_ok(),
                "{mode:?}"
            );
        }
        let mut other = rec.clone();
        other[0] = 1;
        assert_eq!(
            check(&setup, VerifyMode::Opening, &other, &com, Some(&o)),
            Err(CheckError::BadOpening)
        );
    }
}
