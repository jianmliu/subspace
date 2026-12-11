//! What sampling shares across a process: the erasure coding of records and segments.

use crate::grid::COLUMNS;
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};
use subspace_erasure_coding::ErasureCoding;

/// Shared parameters. With hash commitments there is no reference string; what is left is the
/// erasure coding (scale `log2(Record::NUM_S_BUCKETS)` = 16), as nodes construct it, used for the
/// row extension of records and the column code across records.
pub struct DasSetup {
    /// Erasure coding for 2^16 shards.
    pub erasure_coding: ErasureCoding,
}

impl DasSetup {
    /// The shared instance.
    pub fn get() -> Arc<DasSetup> {
        static SETUP: OnceLock<Arc<DasSetup>> = OnceLock::new();
        SETUP
            .get_or_init(|| {
                Arc::new(Self {
                    erasure_coding: ErasureCoding::new(
                        NonZeroUsize::new(COLUMNS.ilog2() as usize).expect("not zero"),
                    )
                    .expect("valid scale"),
                })
            })
            .clone()
    }
}
