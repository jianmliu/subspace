//! Record stores: records of 1,015,808 bytes keyed by `(object, index)`, each with its
//! Fiat–Shamir opening (80 bytes) when the operator has one.

use data_domain_client::challenger::RecordSource;
use data_domain_client::records::RecordOpening;
use data_domain_client::types::ObjectId;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

/// Where an operator keeps records.
pub trait RecordStore: Send + Sync {
    fn put(&self, object: ObjectId, index: u32, data: &[u8]) -> io::Result<()>;
    fn get(&self, object: ObjectId, index: u32) -> Option<Vec<u8>>;
    fn has(&self, object: ObjectId, index: u32) -> bool;
    fn remove(&self, object: ObjectId, index: u32);
    fn remove_object(&self, object: ObjectId);
    /// Stores a record's opening (kept until the record is removed).
    fn put_opening(&self, object: ObjectId, index: u32, opening: &RecordOpening) -> io::Result<()>;
    fn get_opening(&self, object: ObjectId, index: u32) -> Option<RecordOpening>;
    /// Records held.
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// In memory.
#[derive(Default)]
pub struct MemStore {
    records: Mutex<HashMap<(ObjectId, u32), Vec<u8>>>,
    openings: Mutex<HashMap<(ObjectId, u32), RecordOpening>>,
}

impl RecordStore for MemStore {
    fn put(&self, object: ObjectId, index: u32, data: &[u8]) -> io::Result<()> {
        self.records.lock().insert((object, index), data.to_vec());
        Ok(())
    }

    fn get(&self, object: ObjectId, index: u32) -> Option<Vec<u8>> {
        self.records.lock().get(&(object, index)).cloned()
    }

    fn has(&self, object: ObjectId, index: u32) -> bool {
        self.records.lock().contains_key(&(object, index))
    }

    fn remove(&self, object: ObjectId, index: u32) {
        self.records.lock().remove(&(object, index));
        self.openings.lock().remove(&(object, index));
    }

    fn remove_object(&self, object: ObjectId) {
        self.records.lock().retain(|(o, _), _| *o != object);
        self.openings.lock().retain(|(o, _), _| *o != object);
    }

    fn put_opening(&self, object: ObjectId, index: u32, opening: &RecordOpening) -> io::Result<()> {
        self.openings.lock().insert((object, index), *opening);
        Ok(())
    }

    fn get_opening(&self, object: ObjectId, index: u32) -> Option<RecordOpening> {
        self.openings.lock().get(&(object, index)).copied()
    }

    fn len(&self) -> usize {
        self.records.lock().len()
    }
}

/// On disk: `dir/{object}/{index}.rec` and its opening `dir/{object}/{index}.open`, each
/// written to a temporary file and renamed.
pub struct DiskStore {
    dir: PathBuf,
}

impl DiskStore {
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self, object: ObjectId, index: u32) -> PathBuf {
        self.dir
            .join(object.to_string())
            .join(format!("{index}.rec"))
    }

    fn opening_path(&self, object: ObjectId, index: u32) -> PathBuf {
        self.path(object, index).with_extension("open")
    }

    fn write(path: PathBuf, data: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        let ext = path
            .extension()
            .map_or(String::new(), |e| e.to_string_lossy().into_owned());
        let tmp = path.with_extension(format!("{ext}.tmp"));
        std::fs::write(&tmp, data)?;
        std::fs::rename(tmp, path)
    }
}

impl RecordStore for DiskStore {
    fn put(&self, object: ObjectId, index: u32, data: &[u8]) -> io::Result<()> {
        Self::write(self.path(object, index), data)
    }

    fn get(&self, object: ObjectId, index: u32) -> Option<Vec<u8>> {
        std::fs::read(self.path(object, index)).ok()
    }

    fn has(&self, object: ObjectId, index: u32) -> bool {
        self.path(object, index).exists()
    }

    fn remove(&self, object: ObjectId, index: u32) {
        let _ = std::fs::remove_file(self.path(object, index));
        let _ = std::fs::remove_file(self.opening_path(object, index));
    }

    fn put_opening(&self, object: ObjectId, index: u32, opening: &RecordOpening) -> io::Result<()> {
        Self::write(self.opening_path(object, index), &opening.to_bytes())
    }

    fn get_opening(&self, object: ObjectId, index: u32) -> Option<RecordOpening> {
        RecordOpening::from_bytes(&std::fs::read(self.opening_path(object, index)).ok()?)
    }

    fn remove_object(&self, object: ObjectId) {
        let _ = std::fs::remove_dir_all(self.dir.join(object.to_string()));
    }

    fn len(&self) -> usize {
        std::fs::read_dir(&self.dir)
            .map(|objects| {
                objects
                    .filter_map(Result::ok)
                    .filter_map(|o| std::fs::read_dir(o.path()).ok())
                    .map(|recs| {
                        recs.filter_map(Result::ok)
                            .filter(|r| r.path().extension().is_some_and(|e| e == "rec"))
                            .count()
                    })
                    .sum()
            })
            .unwrap_or(0)
    }
}

/// A store as the challenger's record source (audits and repair challenges use the operator's
/// own copy).
pub struct StoreSource<'a>(pub &'a dyn RecordStore);

impl RecordSource for StoreSource<'_> {
    fn record(&self, object: ObjectId, index: u32) -> Option<Vec<u8>> {
        self.0.get(object, index)
    }
}
