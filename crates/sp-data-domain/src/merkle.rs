//! The registry's root over an object's record commitments (PoC-5 design, Section 4.2): a
//! binary BLAKE3 tree with domain-separated leaves and nodes; an odd node is carried up.

use alloc::vec::Vec;

fn leaf(commitment: &[u8; 48]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&[0]);
    h.update(commitment);
    *h.finalize().as_bytes()
}

fn node(l: &[u8; 32], r: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&[1]);
    h.update(l);
    h.update(r);
    *h.finalize().as_bytes()
}

/// The root over `commitments` (at least one).
pub fn root(commitments: &[[u8; 48]]) -> [u8; 32] {
    assert!(!commitments.is_empty());
    let mut level: Vec<[u8; 32]> = commitments.iter().map(leaf).collect();
    while level.len() > 1 {
        level = level
            .chunks(2)
            .map(|p| {
                if p.len() == 2 {
                    node(&p[0], &p[1])
                } else {
                    p[0]
                }
            })
            .collect();
    }
    level[0]
}

/// The path for `index`: the sibling at each level where one exists.
pub fn path(commitments: &[[u8; 48]], mut index: usize) -> Vec<[u8; 32]> {
    let mut level: Vec<[u8; 32]> = commitments.iter().map(leaf).collect();
    let mut out = Vec::new();
    while level.len() > 1 {
        let sib = index ^ 1;
        if sib < level.len() {
            out.push(level[sib]);
        }
        level = level
            .chunks(2)
            .map(|p| {
                if p.len() == 2 {
                    node(&p[0], &p[1])
                } else {
                    p[0]
                }
            })
            .collect();
        index /= 2;
    }
    out
}

/// Checks `commitment` at `index` of `n` leaves against `root`.
pub fn verify(
    root_hash: &[u8; 32],
    n: usize,
    mut index: usize,
    commitment: &[u8; 48],
    path: &[[u8; 32]],
) -> bool {
    if index >= n {
        return false;
    }
    let mut h = leaf(commitment);
    let mut width = n;
    let mut it = path.iter();
    while width > 1 {
        let sib = index ^ 1;
        if sib < width {
            let Some(s) = it.next() else { return false };
            h = if index.is_multiple_of(2) {
                node(&h, s)
            } else {
                node(s, &h)
            };
        }
        index /= 2;
        width = width.div_ceil(2);
    }
    it.next().is_none() && &h == root_hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_verify() {
        for n in [1usize, 2, 3, 5, 8, 13] {
            let leaves: Vec<[u8; 48]> = (0..n).map(|i| [i as u8 + 1; 48]).collect();
            let r = root(&leaves);
            for i in 0..n {
                let p = path(&leaves, i);
                assert!(verify(&r, n, i, &leaves[i], &p), "n={n} i={i}");
                assert!(!verify(&r, n, i, &[0xee; 48], &p));
                if n > 1 {
                    assert!(
                        !verify(&r, n, (i + 1) % n, &leaves[i], &p)
                            || leaves[i] == leaves[(i + 1) % n]
                    );
                }
            }
            assert!(!verify(&r, n, n, &leaves[0], &[]));
        }
    }
}
