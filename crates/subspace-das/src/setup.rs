//! The reference string and domains used for sampling.

use crate::grid::{CELLS_PER_GROUP, COLUMNS, RECORD_SCALARS};
use kzg::{FFTSettings, FK20MultiSettings, G1, G2};
use rust_kzg_blst::types::fft_settings::FsFFTSettings;
use rust_kzg_blst::types::fk20_multi_settings::FsFK20MultiSettings;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::g2::FsG2;
use rust_kzg_blst::types::kzg_settings::FsKZGSettings;
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{EMBEDDED_KZG_SETTINGS_BYTES, Kzg, NUM_G1_POWERS, NUM_G2_POWERS};

/// Subspace's embedded reference string (`subspace-kzg`: 2^15 G1 powers, 65 G2 powers) with
/// the FFT domains AIP-7 needs.
///
/// `subspace-kzg`'s own `FsKZGSettings` carries an FFT domain of 2^14 only (it is never used
/// there for FFTs); sampling needs the 2^16 domain for the row extension, FK20, and
/// `check_proof_multi`, so the settings are rebuilt here from the same bytes with
/// `FsFFTSettings::new(16)`. Both domains come from the same `SCALE2_ROOT_OF_UNITY` table, so
/// `ω_15 = ω_16^2` and positions agree with `subspace-kzg` (tested).
pub struct DasSetup {
    /// `subspace-kzg`'s instance, for the archiver's code paths (record and segment
    /// commitments, record witnesses).
    pub kzg: Kzg,
    /// KZG settings with the 2^16 domain.
    pub ks: FsKZGSettings,
    /// The record domain (2^15), as `Kzg::poly` uses for records.
    pub fft_record: FsFFTSettings,
    /// Erasure coding as nodes construct it (scale `log2(Record::NUM_S_BUCKETS)` = 16) and
    /// share between the archiver (`extend_commitments` over a segment's 128 source
    /// commitments) and the farmer (`extend` of a record's 2^15 chunks).
    pub erasure_coding: ErasureCoding,
    fk20: OnceLock<FsFK20MultiSettings>,
}

impl DasSetup {
    fn load() -> Self {
        let (g1_bytes, g2_bytes) = EMBEDDED_KZG_SETTINGS_BYTES.split_at(48 * NUM_G1_POWERS);
        let secret_g1 = g1_bytes
            .as_chunks::<48>()
            .0
            .iter()
            .map(|b| FsG1::from_bytes(b))
            .collect::<Result<Vec<_>, _>>()
            .expect("embedded parameters are valid");
        let secret_g2 = g2_bytes
            .as_chunks::<96>()
            .0
            .iter()
            .map(|b| FsG2::from_bytes(b))
            .collect::<Result<Vec<_>, _>>()
            .expect("embedded parameters are valid");
        assert_eq!(secret_g1.len(), RECORD_SCALARS);
        assert!(secret_g2.len() == NUM_G2_POWERS && NUM_G2_POWERS > CELLS_PER_GROUP);
        let ks = FsKZGSettings {
            fs: FsFFTSettings::new(COLUMNS.ilog2() as usize).expect("valid scale"),
            secret_g1,
            secret_g2,
            precomputation: None,
        };
        Self {
            kzg: Kzg::new(),
            ks,
            fft_record: FsFFTSettings::new(RECORD_SCALARS.ilog2() as usize).expect("valid scale"),
            erasure_coding: ErasureCoding::new(
                NonZeroUsize::new(COLUMNS.ilog2() as usize).expect("not zero"),
            )
            .expect("valid scale"),
            fk20: OnceLock::new(),
        }
    }

    /// The shared instance (loading takes a few seconds).
    pub fn get() -> Arc<DasSetup> {
        static SETUP: OnceLock<Arc<DasSetup>> = OnceLock::new();
        SETUP.get_or_init(|| Arc::new(Self::load())).clone()
    }

    /// `[τ^c]_2` for `c` = 16, the G2 power a multi-proof check needs.
    pub fn tau_c_g2(&self) -> &FsG2 {
        &self.ks.secret_g2[CELLS_PER_GROUP]
    }

    /// `[1]_2`.
    pub fn g2_generator(&self) -> &FsG2 {
        &self.ks.secret_g2[0]
    }

    /// `[1]_1`.
    pub fn g1_generator(&self) -> FsG1 {
        FsG1::generator()
    }

    /// `ω^i` on the 2^16 domain.
    pub fn root(&self, i: usize) -> rust_kzg_blst::types::fr::FsFr {
        self.ks.fs.expanded_roots_of_unity[i % COLUMNS]
    }

    /// Whether the FK20 precomputation has been built.
    pub fn fk20_ready(&self) -> bool {
        self.fk20.get().is_some()
    }

    /// The FK20 multi-proof precomputation for `c` = 16 on the 2^16 domain: 16 G1 FFTs of size
    /// 4,096 over the reference string, once per process (tens of seconds on one core; the
    /// writer would keep it on disk).
    pub fn fk20(&self) -> &FsFK20MultiSettings {
        self.fk20.get_or_init(|| {
            FsFK20MultiSettings::new(&self.ks, COLUMNS, CELLS_PER_GROUP)
                .expect("parameters are within bounds")
        })
    }
}
