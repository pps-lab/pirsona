//! Punctured-range indexed Merkle tree.
//!
//! Ported from `imt-tree/src/tree/mod.rs` of
//! <https://github.com/valargroup/vote-nullifier-pir> (MIT OR Apache-2.0).
//!
//! Each leaf commits a `K = 2` punctured range `[nf_lo, nf_mid, nf_hi]`, which
//! covers the open interval `(nf_lo, nf_hi)` with a single puncture at
//! `nf_mid`. A value is proven absent from the nullifier set by exhibiting the
//! one leaf whose range covers it.
//!
//! # Deliberate substitution
//!
//! Zcash hashes over the Pallas base field; we hash over BN254 `Fr` using the
//! `light-poseidon` already vendored by the root crate. Both are ~254-bit
//! prime fields and the Poseidon arities are identical, so the cost is
//! representative — but the digests are **not** byte-identical to Zcash's, and
//! nothing here should be presented as reproducing their roots.
//!
//! # Insertion
//!
//! There is no insert function, and that is faithful: the upstream crate does
//! not expose one either. Punctured ranges are consecutive overlapping triples
//! over a globally sorted list, so admitting one nullifier re-derives every
//! range after the insertion point. Quantifying that is the point of the
//! `insertion` benchmark.

use ark_bn254::Fr;
use light_poseidon::{Poseidon, PoseidonBytesHasher};
use rayon::prelude::*;

/// A nullifier, as a canonical big-endian field element.
pub type Nullifier = [u8; 32];

/// `[nf_lo, nf_mid, nf_hi]`, covering `(nf_lo, nf_hi) \ {nf_mid}`.
pub type PuncturedRange = [Nullifier; 3];

/// A Merkle node digest.
pub type Hash = [u8; 32];

/// Every range's outer span must stay under `2^250`, so that no single range
/// can swallow a large slice of the field.
pub const MAX_SPAN_LOG2: usize = 250;

/// Consecutive nullifiers consumed per leaf. `K = 2` punctured ranges overlap
/// at their endpoints, so `n` nullifiers yield about `n / 2` leaves.
pub const STRIDE: usize = 2;

/// Forces a 32-byte value below the BN254 scalar modulus (`0x3064...`), so it
/// is a canonical field element and bytewise order matches numeric order.
#[inline]
pub fn canonicalize(value: &mut Nullifier) {
    value[0] &= 0x2f;
}

/// Generates `count` distinct canonical nullifiers, sorted ascending.
pub fn random_sorted_nullifiers(count: usize) -> Vec<Nullifier> {
    let mut nullifiers: Vec<Nullifier> = (0..count)
        .into_par_iter()
        .map_init(fastrand::Rng::new, |rng, _| {
            let mut value = [0u8; 32];
            rng.fill(&mut value);
            canonicalize(&mut value);
            value
        })
        .collect();
    nullifiers.par_sort_unstable();
    nullifiers.dedup();
    nullifiers
}

/// Returns `true` when `hi - lo` fits below `2^MAX_SPAN_LOG2`.
fn span_within_bound(lo: &Nullifier, hi: &Nullifier) -> bool {
    // Big-endian 256-bit subtraction, least significant byte first.
    let mut diff = [0u8; 32];
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let d = hi[i] as i16 - lo[i] as i16 - borrow;
        if d < 0 {
            diff[i] = (d + 256) as u8;
            borrow = 1;
        } else {
            diff[i] = d as u8;
            borrow = 0;
        }
    }
    if borrow != 0 {
        return false; // hi < lo
    }
    // The value is below 2^250 exactly when bits 255..250 are clear.
    diff[0] & 0xfc == 0
}

/// Sentinels bounding the covered interval, so the first and last real gaps
/// have finite spans and every canonical value falls inside some range.
///
/// Upstream spaces marks at multiples of `2^249` plus a top bound; we use the
/// same shape at `2^248`, which keeps every inter-sentinel gap comfortably
/// under [`MAX_SPAN_LOG2`] even when two adjacent gaps fall in one range.
pub fn sentinels() -> Vec<Nullifier> {
    let mut marks = Vec::with_capacity(0x31);
    for k in 0..=0x2fu8 {
        let mut mark = [0u8; 32];
        mark[0] = k;
        marks.push(mark);
    }
    let mut top = [0xffu8; 32];
    canonicalize(&mut top);
    marks.push(top);
    marks
}

/// Merges sentinels into a sorted nullifier list, preserving order.
pub fn with_sentinels(sorted_nullifiers: &[Nullifier]) -> Vec<Nullifier> {
    let mut all = Vec::with_capacity(sorted_nullifiers.len() + 64);
    all.extend_from_slice(&sentinels());
    all.extend_from_slice(sorted_nullifiers);
    all.par_sort_unstable();
    all.dedup();
    all
}

/// Groups consecutive nullifiers into overlapping `K = 2` punctured triples.
///
/// Range `i` is `[n[2i], n[2i+1], n[2i+2]]`, so adjacent ranges share an
/// endpoint and their union covers `(n[0], n[last])` minus the nullifiers.
pub fn build_punctured_ranges(sorted_nullifiers: &[Nullifier]) -> Vec<PuncturedRange> {
    if sorted_nullifiers.len() < 3 {
        return Vec::new();
    }
    let num_ranges = (sorted_nullifiers.len() - 1) / STRIDE;
    (0..num_ranges)
        .into_par_iter()
        .map(|i| {
            let base = i * STRIDE;
            [
                sorted_nullifiers[base],
                sorted_nullifiers[base + 1],
                sorted_nullifiers[base + 2],
            ]
        })
        .collect()
}

/// Validates that no range spans more than `2^MAX_SPAN_LOG2`.
pub fn verify_punctured_range_spans(ranges: &[PuncturedRange]) -> Result<(), String> {
    match ranges
        .par_iter()
        .position_any(|r| !span_within_bound(&r[0], &r[2]))
    {
        Some(idx) => Err(format!("range {idx} exceeds the 2^{MAX_SPAN_LOG2} span bound")),
        None => Ok(()),
    }
}

pub fn poseidon3_hasher() -> Poseidon<Fr> {
    Poseidon::<Fr>::new_circom(3).expect("arity 3 is supported")
}

pub fn poseidon2_hasher() -> Poseidon<Fr> {
    Poseidon::<Fr>::new_circom(2).expect("arity 2 is supported")
}

/// Poseidon over three inputs, committing one punctured range.
#[inline]
pub fn poseidon3(hasher: &mut Poseidon<Fr>, range: &PuncturedRange) -> Hash {
    hasher
        .hash_bytes_be(&[&range[0], &range[1], &range[2]])
        .expect("poseidon3 over canonical field elements")
}

/// Poseidon over two inputs, combining two Merkle children.
#[inline]
pub fn poseidon2(hasher: &mut Poseidon<Fr>, left: &Hash, right: &Hash) -> Hash {
    hasher
        .hash_bytes_be(&[left, right])
        .expect("poseidon2 over canonical field elements")
}

/// Commits every punctured range to its leaf digest.
pub fn commit_punctured_ranges(ranges: &[PuncturedRange]) -> Vec<Hash> {
    ranges
        .par_iter()
        .map_init(poseidon3_hasher, |hasher, range| poseidon3(hasher, range))
        .collect()
}

/// Locates the range covering `value`, or `None` when `value` is itself a
/// nullifier in the set and therefore covered by no range.
pub fn find_punctured_range_for_value(
    ranges: &[PuncturedRange],
    value: &Nullifier,
) -> Option<usize> {
    // Ranges are sorted by nf_lo and tile the covered interval, so the only
    // candidate is the last range whose nf_lo lies below `value`.
    let idx = ranges.partition_point(|r| &r[0] < value).checked_sub(1)?;
    let range = &ranges[idx];
    let covered = &range[0] < value && value < &range[2] && value != &range[1];
    covered.then_some(idx)
}

/// Empty-subtree digests; index `i` is the root of an empty depth-`i` subtree.
/// Level 0 is the digest of an unoccupied leaf slot.
pub fn precompute_empty_hashes(depth: usize) -> Vec<Hash> {
    let mut hasher3 = poseidon3_hasher();
    let mut hasher2 = poseidon2_hasher();
    let mut empty = Vec::with_capacity(depth + 1);
    empty.push(poseidon3(&mut hasher3, &[[0u8; 32]; 3]));
    for level in 1..=depth {
        let below = empty[level - 1];
        empty.push(poseidon2(&mut hasher2, &below, &below));
    }
    empty
}

/// Builds the Merkle levels bottom-up over left-packed `leaves`, padding to a
/// full depth-`depth` tree.
///
/// Subtrees containing no leaf are filled from `empty` rather than hashed.
/// That shortcut is why occupancy dominates rebuild cost: a tree sized for
/// growth only pays for its populated prefix.
pub fn build_levels(leaves: Vec<Hash>, empty: &[Hash], depth: usize) -> (Hash, Vec<Vec<Hash>>) {
    assert!(
        leaves.len() <= 1usize << depth,
        "{} leaves overflow a depth-{depth} tree",
        leaves.len()
    );
    assert!(empty.len() > depth, "empty hashes must cover depth {depth}");

    let mut levels: Vec<Vec<Hash>> = Vec::with_capacity(depth + 1);
    levels.push(leaves);

    for level in 0..depth {
        let below = &levels[level];
        let empty_child = empty[level];
        let parents = below.len().div_ceil(2);
        let next: Vec<Hash> = (0..parents)
            .into_par_iter()
            .map_init(poseidon2_hasher, |hasher, i| {
                let left = below[2 * i];
                let right = *below.get(2 * i + 1).unwrap_or(&empty_child);
                poseidon2(hasher, &left, &right)
            })
            .collect();
        levels.push(next);
    }

    let root = levels[depth].first().copied().unwrap_or(empty[depth]);
    (root, levels)
}

/// The sibling path from `leaf_idx` up to the depth-`depth` root, reading
/// empty-subtree digests wherever the level is not populated that far.
pub fn authentication_path(
    levels: &[Vec<Hash>],
    empty: &[Hash],
    depth: usize,
    leaf_idx: usize,
) -> Vec<Hash> {
    let mut path = Vec::with_capacity(depth);
    let mut idx = leaf_idx;
    for level in 0..depth {
        let sibling_idx = idx ^ 1;
        let sibling = levels[level]
            .get(sibling_idx)
            .copied()
            .unwrap_or(empty[level]);
        path.push(sibling);
        idx /= 2;
    }
    path
}

/// Recomputes a root from a leaf digest and its sibling path.
pub fn root_from_path(leaf: Hash, leaf_idx: usize, path: &[Hash]) -> Hash {
    let mut hasher = poseidon2_hasher();
    let mut node = leaf;
    let mut idx = leaf_idx;
    for sibling in path {
        node = if idx % 2 == 0 {
            poseidon2(&mut hasher, &node, sibling)
        } else {
            poseidon2(&mut hasher, sibling, &node)
        };
        idx /= 2;
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_overlap_at_endpoints() {
        let nullifiers = random_sorted_nullifiers(101);
        let ranges = build_punctured_ranges(&nullifiers);
        assert_eq!(ranges.len(), (nullifiers.len() - 1) / STRIDE);
        for window in ranges.windows(2) {
            assert_eq!(window[0][2], window[1][0], "ranges must share endpoints");
        }
    }

    #[test]
    fn every_non_member_is_covered_exactly_once() {
        let nullifiers = with_sentinels(&random_sorted_nullifiers(255));
        let ranges = build_punctured_ranges(&nullifiers);
        verify_punctured_range_spans(&ranges).expect("sentinels bound every span");

        let rng = fastrand::Rng::new();
        let mut probed = 0;
        while probed < 200 {
            let mut probe = [0u8; 32];
            rng.clone().fill(&mut probe);
            canonicalize(&mut probe);
            if nullifiers.binary_search(&probe).is_ok() {
                continue;
            }
            let hits = ranges
                .iter()
                .filter(|r| &r[0] < &probe && &probe < &r[2] && r[1] != probe)
                .count();
            assert_eq!(hits, 1, "non-member must be covered by exactly one range");
            assert!(find_punctured_range_for_value(&ranges, &probe).is_some());
            probed += 1;
        }
    }

    #[test]
    fn members_are_not_covered() {
        let nullifiers = with_sentinels(&random_sorted_nullifiers(255));
        let ranges = build_punctured_ranges(&nullifiers);
        // Each range's nf_mid is a member, punctured out of its own range.
        for range in ranges.iter().take(50) {
            assert!(find_punctured_range_for_value(&ranges, &range[1]).is_none());
        }
    }

    #[test]
    fn empty_hashes_chain() {
        let empty = precompute_empty_hashes(8);
        assert_eq!(empty.len(), 9);
        let mut hasher = poseidon2_hasher();
        for level in 1..=8 {
            assert_eq!(
                empty[level],
                poseidon2(&mut hasher, &empty[level - 1], &empty[level - 1])
            );
        }
    }

    #[test]
    fn build_levels_shapes_and_root() {
        let empty = precompute_empty_hashes(6);
        let leaves: Vec<Hash> = (0..10u8)
            .map(|i| {
                let mut h = [0u8; 32];
                h[31] = i;
                h
            })
            .collect();
        let (root, levels) = build_levels(leaves, &empty, 6);
        assert_eq!(levels.len(), 7);
        assert_eq!(levels[0].len(), 10);
        assert_eq!(levels[6].len(), 1);
        assert_eq!(root, levels[6][0]);

        let (empty_root, _) = build_levels(Vec::new(), &empty, 6);
        assert_eq!(empty_root, empty[6]);
    }

    #[test]
    fn authentication_path_reproduces_the_root() {
        let depth = 8;
        let empty = precompute_empty_hashes(depth);
        let nullifiers = with_sentinels(&random_sorted_nullifiers(120));
        let ranges = build_punctured_ranges(&nullifiers);
        let leaves = commit_punctured_ranges(&ranges);
        let (root, levels) = build_levels(leaves.clone(), &empty, depth);

        for leaf_idx in [0usize, 1, 5, leaves.len() - 1] {
            let path = authentication_path(&levels, &empty, depth, leaf_idx);
            assert_eq!(path.len(), depth);
            assert_eq!(root_from_path(leaves[leaf_idx], leaf_idx, &path), root);
        }
    }
}
