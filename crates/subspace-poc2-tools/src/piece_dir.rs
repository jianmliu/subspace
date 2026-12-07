//! The data-piece directory shared with the farmer (`--poc2-data-pieces-dir`).
//!
//! Fixed format: `<dir>/data-segment-<index>/piece-<position>.bin`, where `<index>` is the data
//! segment index the chain assigned at `close_blob` and `<position>` is the piece position in the
//! data segment (`0..256`, source and parity interleaved, as `build_from_bytes` returns them),
//! both in decimal without padding. Each file holds exactly `Piece::SIZE` raw bytes.
//!
//! Pieces are first written to a staging directory (the chain assigns indices only at
//! `close_blob`), then each segment's directory is renamed into place in one step, so the farmer
//! never sees a partly written data segment.

use std::path::{Path, PathBuf};
use std::{fs, io};
use subspace_core_primitives::pieces::Piece;
use subspace_core_primitives::segments::{ArchivedHistorySegment, DataSegmentIndex};

/// Pieces per data segment
pub const PIECES_PER_SEGMENT: usize = ArchivedHistorySegment::NUM_PIECES;

/// Directory of a data segment's pieces
pub fn data_segment_dir(root: &Path, index: DataSegmentIndex) -> PathBuf {
    root.join(format!("data-segment-{}", index.0))
}

/// File of one piece
pub fn piece_path(root: &Path, index: DataSegmentIndex, position: usize) -> PathBuf {
    data_segment_dir(root, index).join(format!("piece-{position}.bin"))
}

/// Staging directory of a blob's segment `segment` (its position in the blob), before the chain
/// assigns data segment indices. Hidden, so that it never matches `data-segment-*`.
pub fn staging_segment_dir(root: &Path, blob_id: &[u8; 32], segment: u32) -> PathBuf {
    staging_blob_dir(root, blob_id).join(format!("segment-{segment}"))
}

/// Staging directory of a blob
pub fn staging_blob_dir(root: &Path, blob_id: &[u8; 32]) -> PathBuf {
    root.join(format!(".staging-{}", hex::encode(blob_id)))
}

/// Write the 256 pieces of a data segment into `dir` (created if missing) as
/// `piece-<position>.bin`.
pub fn write_segment_pieces(dir: &Path, pieces: &ArchivedHistorySegment) -> io::Result<()> {
    write_pieces(dir, pieces.iter().map(|piece| piece.as_ref()))
}

/// Write pieces in position order into `dir`; there must be exactly [`PIECES_PER_SEGMENT`] of
/// `Piece::SIZE` bytes each.
pub fn write_pieces<'a>(dir: &Path, pieces: impl IntoIterator<Item = &'a [u8]>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut count = 0;
    for (position, bytes) in pieces.into_iter().enumerate() {
        if bytes.len() != Piece::SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "piece {position} has {} bytes, expected {}",
                    bytes.len(),
                    Piece::SIZE
                ),
            ));
        }
        fs::write(dir.join(format!("piece-{position}.bin")), bytes)?;
        count += 1;
    }
    if count != PIECES_PER_SEGMENT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{count} pieces, expected {PIECES_PER_SEGMENT}"),
        ));
    }
    Ok(())
}

/// Move a staged segment directory to its final place `data-segment-<index>`. Fails if that
/// directory exists, so pieces of another data segment are never overwritten.
pub fn commit_staged_segment(
    root: &Path,
    staged: &Path,
    index: DataSegmentIndex,
) -> io::Result<PathBuf> {
    let target = data_segment_dir(root, index);
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists", target.display()),
        ));
    }
    fs::rename(staged, &target)?;
    Ok(target)
}

/// Read one piece back, checking its size
pub fn read_piece(root: &Path, index: DataSegmentIndex, position: usize) -> io::Result<Piece> {
    let bytes = fs::read(piece_path(root, index, position))?;
    Piece::try_from(bytes.as_slice()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "piece file has {} bytes, expected {}",
                bytes.len(),
                Piece::SIZE
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "poc2-piece-dir-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn paths_follow_the_fixed_format() {
        let root = Path::new("/pieces");
        assert_eq!(
            data_segment_dir(root, DataSegmentIndex(7)),
            Path::new("/pieces/data-segment-7")
        );
        assert_eq!(
            piece_path(root, DataSegmentIndex(12), 255),
            Path::new("/pieces/data-segment-12/piece-255.bin")
        );
        assert_eq!(
            piece_path(root, DataSegmentIndex(0), 0),
            Path::new("/pieces/data-segment-0/piece-0.bin")
        );
        // Staging never matches `data-segment-*`
        let staged = staging_segment_dir(root, &[0xab; 32], 3);
        assert!(
            staged
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".staging-abab")
        );
    }

    #[test]
    fn write_stage_commit_and_read_back() {
        let root = temp_root("roundtrip");
        let mut segment = ArchivedHistorySegment::default();
        for (position, piece) in segment.iter_mut().enumerate() {
            // Mark every piece so that positions can be told apart
            let bytes: &mut [u8] = piece.as_mut();
            bytes[..8].copy_from_slice(&(position as u64).to_le_bytes());
            bytes[Piece::SIZE - 1] = position as u8;
        }
        let blob_id = [1u8; 32];
        let staged = staging_segment_dir(&root, &blob_id, 0);
        write_segment_pieces(&staged, &segment).unwrap();
        let target = commit_staged_segment(&root, &staged, DataSegmentIndex(42)).unwrap();
        assert_eq!(target, root.join("data-segment-42"));
        assert!(!staged.exists());

        // Exactly 256 files named piece-<position>.bin of Piece::SIZE bytes
        let mut names = fs::read_dir(&target)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        let mut expected = (0..PIECES_PER_SEGMENT)
            .map(|p| format!("piece-{p}.bin"))
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(names, expected);
        for position in [0, 1, 127, 128, 255] {
            let piece = read_piece(&root, DataSegmentIndex(42), position).unwrap();
            assert_eq!(
                AsRef::<[u8]>::as_ref(&piece),
                AsRef::<[u8]>::as_ref(&segment[position])
            );
            assert_eq!(
                fs::metadata(piece_path(&root, DataSegmentIndex(42), position))
                    .unwrap()
                    .len(),
                Piece::SIZE as u64
            );
        }

        // An existing data segment directory is never overwritten
        let staged = staging_segment_dir(&root, &blob_id, 1);
        write_segment_pieces(&staged, &segment).unwrap();
        assert_eq!(
            commit_staged_segment(&root, &staged, DataSegmentIndex(42))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn wrong_sizes_and_counts_are_rejected() {
        let root = temp_root("invalid");
        let short = vec![0u8; Piece::SIZE - 1];
        assert_eq!(
            write_pieces(&root.join("a"), [short.as_slice()])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let full = vec![0u8; Piece::SIZE];
        assert_eq!(
            write_pieces(&root.join("b"), [full.as_slice(), full.as_slice()])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
