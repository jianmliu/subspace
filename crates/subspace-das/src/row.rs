//! A row of the grid: a record as a polynomial, its commitment, and its extension.

use crate::curve::fr_decode;
use crate::grid::{CELL_BYTES, CELLS_PER_GROUP, COLUMNS, GroupIndex, RECORD_SCALARS};
use crate::setup::DasSetup;
use kzg::{FFTFr, Fr as _, G1 as _, KZGSettings};
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::poly::FsPoly;

/// A record (row) of 2^15 scalars: chunk `i` is `f(ω^(2i))`, `f` of degree < 2^15.
#[derive(Debug, Clone)]
pub struct Row {
    /// The 2^15 scalars (evaluations on the record domain, natural order).
    pub values: Vec<FsFr>,
    /// `f` in coefficient form, exactly 2^15 coefficients (not normalised: FK20 needs the
    /// full length).
    pub poly: FsPoly,
}

impl Row {
    /// From the record's 2^15 chunks: canonical 32-byte big-endian scalars, as a piece's
    /// record holds them (`Record::NUM_CHUNKS × ScalarBytes::FULL_BYTES`).
    pub fn from_chunks(setup: &DasSetup, chunks: &[[u8; CELL_BYTES]]) -> Result<Self, String> {
        if chunks.len() != RECORD_SCALARS {
            return Err(format!(
                "expected {RECORD_SCALARS} chunks, got {}",
                chunks.len()
            ));
        }
        let values = chunks
            .iter()
            .enumerate()
            .map(|(i, c)| fr_decode(c).ok_or_else(|| format!("chunk {i} is not a scalar")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::from_values(setup, values))
    }

    /// From the 2^15 scalars: one inverse FFT on the record domain, as `Kzg::poly` does.
    pub fn from_values(setup: &DasSetup, values: Vec<FsFr>) -> Self {
        assert_eq!(values.len(), RECORD_SCALARS);
        let coeffs = setup
            .fft_record
            .fft_fr(&values, true)
            .expect("length is a power of two within the domain");
        Self {
            values,
            poly: FsPoly { coeffs },
        }
    }

    /// The record commitment (one 2^15-point MSM), equal to the archiver's
    /// `Kzg::commit(Kzg::poly(record))`.
    pub fn commit(&self, setup: &DasSetup) -> FsG1 {
        setup
            .ks
            .commit_to_poly(&self.poly)
            .expect("degree below the number of G1 powers")
    }

    /// Whether the record commitment (one 2^15-point MSM) equals `commitment`.
    pub fn has_commitment(&self, setup: &DasSetup, commitment: &FsG1) -> bool {
        self.commit(setup).equals(commitment)
    }

    /// The extended row: `f(ω^s)` for all 2^16 columns `s`, by one FFT of size 2^16 on the
    /// zero-padded coefficients. Even columns repeat [`Row::values`].
    pub fn extend(&self, setup: &DasSetup) -> ExtendedRow {
        let mut padded = self.poly.coeffs.clone();
        padded.resize(COLUMNS, FsFr::zero());
        let cells = setup
            .ks
            .fs
            .fft_fr(&padded, false)
            .expect("length equals the domain");
        ExtendedRow { cells }
    }
}

/// The 2^16 cells of a row, in natural column order (column `s` = s-bucket `s` = `f(ω^s)`).
#[derive(Debug, Clone, PartialEq)]
pub struct ExtendedRow {
    /// The cells.
    pub cells: Vec<FsFr>,
}

impl ExtendedRow {
    /// Extend a record's values directly (inverse FFT on 2^15, FFT on 2^16): what a server
    /// does with a record from its custody store.
    pub fn from_values(setup: &DasSetup, values: Vec<FsFr>) -> Self {
        Row::from_values(setup, values).extend(setup)
    }

    /// The group's cells in the order of `j` (columns `g + j · 4096`).
    pub fn group_cells(&self, group: GroupIndex) -> [FsFr; CELLS_PER_GROUP] {
        core::array::from_fn(|j| self.cells[group.column(j)])
    }

    /// The group's cells as 32-byte big-endian scalars.
    pub fn group_cell_bytes(&self, group: GroupIndex) -> [[u8; CELL_BYTES]; CELLS_PER_GROUP] {
        core::array::from_fn(|j| self.cells[group.column(j)].to_bytes())
    }
}
