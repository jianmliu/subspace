//! The grid of a data segment (AIP-7 Section 1).
//!
//! - 256 rows (records, source and parity interleaved as piece positions) by 65,536 columns
//!   (positions on the 2^16 domain, in natural order: column `s` is `f_row(ω^s)`, the farmer's
//!   s-bucket `s`), with 32-byte cells.
//! - Each row is split into [`GROUPS_PER_ROW`] = 4,096 groups of [`CELLS_PER_GROUP`] = 16
//!   consecutive cells: group `g` holds the columns `16 g + j`, `j = 0 … 15`, a subtree of the
//!   record's Merkle tree (`subspace_archiving::hash_da`).

use core::fmt;

/// Rows per data segment (pieces: 128 source and 128 parity).
pub const ROWS: usize = 256;
/// Source rows per data segment.
pub const SOURCE_ROWS: usize = ROWS / 2;
/// Scalars per record (the degree bound of a row polynomial), 2^15.
pub const RECORD_SCALARS: usize = 1 << 15;
/// Columns of the grid: positions on the 2^16 domain.
pub const COLUMNS: usize = 1 << 16;
/// `c`: cells per group.
pub const CELLS_PER_GROUP: usize = 16;
/// `G = COLUMNS / c`: groups per row.
pub const GROUPS_PER_ROW: usize = COLUMNS / CELLS_PER_GROUP;
/// Bytes per cell (a canonical big-endian BLS12-381 scalar, as `ScalarBytes::FULL_BYTES`).
pub const CELL_BYTES: usize = 32;

/// Index of a data segment in its own index space (`subspace-data-segments`'
/// `DataSegmentIndex`).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct DataIndex(pub u64);

impl From<u64> for DataIndex {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl fmt::Display for DataIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A row of the grid: a piece position in the segment, `0 … 255`. Even rows are source
/// records, odd rows parity records (the archiver's interleaving).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct RowIndex(pub u8);

impl RowIndex {
    /// Whether this row is a source record (even position).
    pub fn is_source(self) -> bool {
        self.0.is_multiple_of(2)
    }

    /// Position of the row in the segment, as used for the record witness.
    pub fn position(self) -> u32 {
        u32::from(self.0)
    }
}

/// A cell group of a row, `0 … 4095`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GroupIndex(u16);

impl GroupIndex {
    /// The group with index `g`, if `g < GROUPS_PER_ROW`.
    pub fn new(g: u16) -> Option<Self> {
        (usize::from(g) < GROUPS_PER_ROW).then_some(Self(g))
    }

    /// The index as a number.
    pub fn get(self) -> u16 {
        self.0
    }

    /// The group's `j`-th column: `16 g + j`.
    pub fn column(self, j: usize) -> usize {
        debug_assert!(j < CELLS_PER_GROUP);
        usize::from(self.0) * CELLS_PER_GROUP + j
    }

    /// The group's columns, in the order of its cells.
    pub fn columns(self) -> impl ExactSizeIterator<Item = usize> {
        (0..CELLS_PER_GROUP).map(move |j| self.column(j))
    }

    /// The group containing a column, and the cell's place `j` in it.
    pub fn of_column(column: usize) -> (Self, usize) {
        assert!(column < COLUMNS);
        (
            Self((column / CELLS_PER_GROUP) as u16),
            column % CELLS_PER_GROUP,
        )
    }
}

/// What a sampler asks for: `(data_index, row, group)`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SampleId {
    /// Data segment
    pub data_index: DataIndex,
    /// Row (piece position)
    pub row: RowIndex,
    /// Cell group
    pub group: GroupIndex,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_partition_the_row() {
        let mut seen = vec![false; COLUMNS];
        for g in 0..GROUPS_PER_ROW as u16 {
            let group = GroupIndex::new(g).unwrap();
            for (j, col) in group.columns().enumerate() {
                assert!(!seen[col]);
                seen[col] = true;
                assert_eq!(GroupIndex::of_column(col), (group, j));
            }
        }
        assert!(seen.into_iter().all(|s| s));
        assert!(GroupIndex::new(4096).is_none());
        assert_eq!(GroupIndex::new(3).unwrap().column(0), 48);
    }
}
