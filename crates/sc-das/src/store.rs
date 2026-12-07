//! The custody store: rows and proof sets of pending segments.

use parking_lot::Mutex;
use schnellru::{ByLength, LruMap};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use subspace_das::row::ExtendedRow;
use subspace_das::{DataIndex, GroupIndex, RowIndex};

/// Key of a row in the store.
pub type RowKey = (DataIndex, RowIndex);

/// A stored row: the record (2^15 chunks, 1 MiB) and its proof set (192 KiB), as received.
#[derive(Debug, Clone)]
pub struct StoredRow {
    /// Record bytes
    pub record: Arc<Vec<u8>>,
    /// Proof-set bytes, proofs in natural group order
    pub proof_set: Arc<Vec<u8>>,
}

/// Rows a node holds for pending segments, by `(data_index, row)`, and a small LRU cache of
/// extended rows (2 MiB each) for serving samples: a server extends a row by FFT once and keeps
/// it while it is hot.
pub struct CustodyStore {
    rows: Mutex<HashMap<RowKey, StoredRow>>,
    extended: Mutex<LruMap<RowKey, Arc<ExtendedRow>>>,
    /// Adversary model only: groups of a row that this node does not serve.
    withheld: Mutex<HashMap<RowKey, Arc<HashSet<u16>>>>,
}

impl CustodyStore {
    /// An empty store keeping up to `extended_cache_rows` extended rows.
    pub fn new(extended_cache_rows: u32) -> Self {
        Self {
            rows: Mutex::default(),
            extended: Mutex::new(LruMap::new(ByLength::new(extended_cache_rows.max(1)))),
            withheld: Mutex::default(),
        }
    }

    /// Store a row.
    pub fn insert(&self, key: RowKey, row: StoredRow) {
        self.rows.lock().insert(key, row);
    }

    /// A stored row.
    pub fn get(&self, key: &RowKey) -> Option<StoredRow> {
        self.rows.lock().get(key).cloned()
    }

    /// Whether a row is stored.
    pub fn contains(&self, key: &RowKey) -> bool {
        self.rows.lock().contains_key(key)
    }

    /// Rows held of a segment.
    pub fn rows_of(&self, data_index: DataIndex) -> Vec<RowIndex> {
        let mut rows: Vec<RowIndex> = self
            .rows
            .lock()
            .keys()
            .filter(|(d, _)| *d == data_index)
            .map(|(_, r)| *r)
            .collect();
        rows.sort();
        rows
    }

    /// Number of rows held.
    pub fn len(&self) -> usize {
        self.rows.lock().len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.rows.lock().is_empty()
    }

    /// Bytes held (records and proof sets).
    pub fn bytes(&self) -> u64 {
        self.rows
            .lock()
            .values()
            .map(|r| (r.record.len() + r.proof_set.len()) as u64)
            .sum()
    }

    /// Drop everything (an era change without handover, or the end of a run).
    pub fn clear(&self) {
        self.rows.lock().clear();
        self.extended.lock().clear();
        self.withheld.lock().clear();
    }

    /// Drop a row (and its cached extension).
    pub fn remove(&self, key: &RowKey) -> bool {
        self.extended.lock().remove(key);
        self.withheld.lock().remove(key);
        self.rows.lock().remove(key).is_some()
    }

    /// All rows held.
    pub fn keys(&self) -> Vec<RowKey> {
        let mut keys: Vec<RowKey> = self.rows.lock().keys().copied().collect();
        keys.sort();
        keys
    }

    /// Drop all cached extensions (rows are kept).
    pub fn clear_extended(&self) {
        self.extended.lock().clear();
    }

    /// Drop a row's cached extension (the row is kept).
    pub fn drop_extended(&self, key: &RowKey) {
        self.extended.lock().remove(key);
    }

    /// Drop a segment's rows (its blob became `Live` or `Dropped`).
    pub fn remove_segment(&self, data_index: DataIndex) {
        self.rows.lock().retain(|(d, _), _| *d != data_index);
        let keys: Vec<RowKey> = self
            .extended
            .lock()
            .iter()
            .map(|(k, _)| *k)
            .filter(|(d, _)| *d == data_index)
            .collect();
        for k in keys {
            self.extended.lock().remove(&k);
        }
        self.withheld.lock().retain(|(d, _), _| *d != data_index);
    }

    /// A cached extended row.
    pub fn extended(&self, key: &RowKey) -> Option<Arc<ExtendedRow>> {
        self.extended.lock().get(key).cloned()
    }

    /// Cache an extended row.
    pub fn put_extended(&self, key: RowKey, row: Arc<ExtendedRow>) {
        self.extended.lock().insert(key, row);
    }

    /// Adversary model: do not serve these groups of a row.
    pub fn withhold(&self, key: RowKey, groups: Arc<HashSet<u16>>) {
        self.withheld.lock().insert(key, groups);
    }

    /// Whether a group of a row is withheld.
    pub fn is_withheld(&self, key: &RowKey, group: GroupIndex) -> bool {
        self.withheld
            .lock()
            .get(key)
            .is_some_and(|g| g.contains(&group.get()))
    }
}
