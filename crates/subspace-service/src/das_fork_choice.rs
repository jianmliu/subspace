//! AIP-7 fork choice in the node (PoC-4 step 5) with a stand-in for data availability.
//!
//! `sc-das` is not wired into the node yet, so availability comes from [`DelayedAvailability`]:
//! a data segment becomes available a fixed delay after the node first asks about it (standing
//! for a sampling verdict, measured at 8 s for honest data and 31 s for a withholding writer in
//! PoC-4), or never.

use parking_lot::Mutex;
use sc_consensus_subspace::das_fork_choice::SegmentAvailability;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// AIP-7 fork-choice configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DasForkChoiceConfig {
    /// Delay after which a data segment counts as available to this node; `None`: never.
    pub availability_delay: Option<Duration>,
}

/// Availability stand-in: a segment is available `delay` after it was first asked about.
#[derive(Debug)]
pub struct DelayedAvailability {
    delay: Option<Duration>,
    first_asked: Mutex<HashMap<u64, Instant>>,
}

impl DelayedAvailability {
    /// Segments become available `delay` after they are first asked about (`None`: never).
    pub fn new(delay: Option<Duration>) -> Self {
        Self {
            delay,
            first_asked: Mutex::default(),
        }
    }
}

impl SegmentAvailability for DelayedAvailability {
    fn is_available(&self, data_segment_index: u64) -> bool {
        let first_asked = *self
            .first_asked
            .lock()
            .entry(data_segment_index)
            .or_insert_with(Instant::now);
        self.delay
            .is_some_and(|delay| first_asked.elapsed() >= delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_availability() {
        let never = DelayedAvailability::new(None);
        assert!(!never.is_available(1));
        let at_once = DelayedAvailability::new(Some(Duration::ZERO));
        assert!(at_once.is_available(1));
        let later = DelayedAvailability::new(Some(Duration::from_secs(3_600)));
        assert!(!later.is_available(1));
        assert!(!later.is_available(1));
    }
}
