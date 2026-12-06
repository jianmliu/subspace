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

use crate::types::Commitment;
use kzg::{FFTFr, Fr as _, G1 as _};
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::poly::FsPoly;
use sp_data_domain::{RECORD_SCALARS, Record, Setup};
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

/// An object ready to create: its records and their commitments.
#[derive(Clone)]
pub struct PreparedObject {
    /// Records of [`RECORD_PAYLOAD`] bytes.
    pub records: Vec<Vec<u8>>,
    pub commitments: Vec<Commitment>,
    /// Payload bytes before padding.
    pub size: u64,
    /// Time spent computing commitments.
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
            size: payload.len() as u64,
            commit_time: start.elapsed(),
        })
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
}
