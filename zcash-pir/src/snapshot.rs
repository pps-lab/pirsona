//! Building a complete PIR snapshot, in the stages an insertion forces the
//! server to repeat.
//!
//! The ZIP draft lists incremental database updates as an explicit
//! non-requirement, and the shipped code has no insert path: `imt-tree` exposes
//! only whole-tree construction, and `docs/pir-tree-spec.md` says the payload
//! is "public, immutable for a snapshot", with a changed dataset requiring a
//! new snapshot and a fleet redeploy.
//!
//! So admitting one nullifier costs a full pass through every stage below.
//! That is what the `insertion` benchmark measures, and what it contrasts with
//! Pirsona's `Server::add_user`.

use crate::export::{export_tier0, export_tier1, Tier0};
use crate::imt::{
    build_levels, build_punctured_ranges, commit_punctured_ranges, precompute_empty_hashes,
    random_sorted_nullifiers, with_sentinels, Hash, Nullifier, PuncturedRange,
};
use crate::tiers::{TierSplit, CIRCUIT_DEPTH};

/// Nullifiers held by the Ironwood pool the deployed server serves.
///
/// Well under the depth-19 tree's 524,288-leaf capacity: the tree is sized for
/// growth, so most of it is empty. Rebuild costs that scale with occupancy and
/// rebuild costs that scale with capacity diverge sharply here, which is why
/// the benchmark reports depth 19 at both.
pub const IRONWOOD_NULLIFIERS: usize = 31_000;

/// How full a snapshot's tree is.
#[derive(Debug, Clone, Copy)]
pub struct Occupancy {
    pub nullifiers: usize,
}

impl Occupancy {
    /// Every leaf slot occupied, less a small margin.
    ///
    /// Ranges consume two nullifiers each and sentinels are merged in before
    /// the ranges are derived, so the margin keeps the sentinels from tipping
    /// the leaf count past the tree's capacity.
    pub fn full(split: &TierSplit) -> Self {
        let sentinel_margin = 2 * crate::imt::sentinels().len();
        Self {
            nullifiers: (1usize << split.depth) * crate::imt::STRIDE - sentinel_margin,
        }
    }

    /// The real Ironwood pool.
    pub fn ironwood() -> Self {
        Self {
            nullifiers: IRONWOOD_NULLIFIERS,
        }
    }

    /// Leaves this many nullifiers will occupy, sentinels included.
    pub fn leaves(&self) -> usize {
        (self.nullifiers + crate::imt::sentinels().len()).saturating_sub(1) / crate::imt::STRIDE
    }

    /// Fraction of the tree's capacity that ends up populated.
    pub fn fill_ratio(&self, split: &TierSplit) -> f64 {
        self.leaves() as f64 / (1u64 << split.depth) as f64
    }
}

/// A fully built snapshot, ready to answer queries.
pub struct Snapshot {
    pub split: TierSplit,
    pub empty: Vec<Hash>,
    pub nullifiers: Vec<Nullifier>,
    pub ranges: Vec<PuncturedRange>,
    pub leaves: Vec<Hash>,
    pub levels: Vec<Vec<Hash>>,
    pub root: Hash,
    pub tier0: Tier0,
    pub tier1: Vec<Vec<u8>>,
}

impl Snapshot {
    /// Generates the nullifier set for a given occupancy, sentinels included.
    ///
    /// Sentinel merging and sorting are part of the rebuild an insertion
    /// triggers, so they belong inside the measured stages, not here.
    pub fn nullifiers_for(occupancy: Occupancy) -> Vec<Nullifier> {
        random_sorted_nullifiers(occupancy.nullifiers)
    }

    /// Stage 1: sort the set and derive every punctured range.
    ///
    /// Ranges are consecutive overlapping triples over the sorted list, so an
    /// insertion mid-set re-derives every range after it.
    pub fn stage_ranges(nullifiers: &[Nullifier]) -> Vec<PuncturedRange> {
        build_punctured_ranges(&with_sentinels(nullifiers))
    }

    /// Stage 2: commit every range to its leaf digest.
    pub fn stage_leaves(ranges: &[PuncturedRange]) -> Vec<Hash> {
        commit_punctured_ranges(ranges)
    }

    /// Stage 3: build the Merkle levels.
    pub fn stage_levels(
        leaves: Vec<Hash>,
        empty: &[Hash],
        split: &TierSplit,
    ) -> (Hash, Vec<Vec<Hash>>) {
        build_levels(leaves, empty, split.depth)
    }

    /// Builds every stage, which is exactly the work one insertion costs.
    pub fn build(split: TierSplit, occupancy: Occupancy) -> Self {
        let empty = precompute_empty_hashes(CIRCUIT_DEPTH);
        let nullifiers = Self::nullifiers_for(occupancy);
        let ranges = Self::stage_ranges(&nullifiers);
        assert!(
            ranges.len() <= 1usize << split.depth,
            "{} ranges overflow a depth-{} tree",
            ranges.len(),
            split.depth
        );
        let leaves = Self::stage_leaves(&ranges);
        let (root, levels) = Self::stage_levels(leaves.clone(), &empty, &split);
        let tier0 = export_tier0(&levels, &ranges, &empty, &split);
        let tier1 = export_tier1(&ranges, &split);

        Self {
            split,
            empty,
            nullifiers,
            ranges,
            leaves,
            levels,
            root,
            tier0,
            tier1,
        }
    }

    /// Total Tier 1 bytes actually exported.
    pub fn tier1_bytes(&self) -> usize {
        self.tier1.len() * self.split.tier1_row_bytes()
    }
}

/// Re-exports two Tier 1 rows, recommits one leaf, and re-hashes a single path
/// to the root.
///
/// This is an **aspirational floor, not this design's floor**, and it is not an
/// implementation of anything. It presumes two things that are not true of the
/// deployed system:
///
/// - **An incremental PIR hint update.** No implementation in this family
///   exposes one, and whether SimplePIR's rank-one hint update survives YPIR's
///   negacyclic-`A` preprocessing is **unverified**. This is the dominant term,
///   so excluding it is not a small omission.
/// - **A leaf layout stable under insertion.** Punctured ranges are consecutive
///   overlapping triples over a globally sorted list, so inserting one
///   nullifier mid-set shifts every subsequent range and therefore every
///   downstream row -- not the two rows counted here. Two rows is what an
///   append-only indexed-Merkle-tree layout would touch, which is a different
///   data structure.
///
/// It is reported as a table footnote only, and deliberately kept out of the
/// figures: read as a bar next to the real numbers it invites the conclusion
/// that a 300 microsecond update is within reach of this design, which is
/// exactly what has not been shown.
pub fn row_local_update(snapshot: &Snapshot, leaf_idx: usize) -> Hash {
    use crate::export::export_tier1_row;
    use crate::imt::{poseidon2, poseidon2_hasher, poseidon3, poseidon3_hasher};

    let split = &snapshot.split;
    let leaves_per_row = split.tier1_leaves();

    // Two rows: what an append-only layout would touch. The real punctured-range
    // layout shifts every downstream row, so this undercounts by design.
    let row = leaf_idx / leaves_per_row;
    let neighbour = (row + 1).min(split.tier1_rows() - 1);
    let _row_bytes = export_tier1_row(&snapshot.ranges, row, split);
    let _neighbour_bytes = export_tier1_row(&snapshot.ranges, neighbour, split);

    // Recommit the changed leaves.
    let mut hasher3 = poseidon3_hasher();
    let mut node = poseidon3(&mut hasher3, &snapshot.ranges[leaf_idx]);

    // Re-hash the path to the root.
    let mut hasher2 = poseidon2_hasher();
    let mut idx = leaf_idx;
    for level in 0..split.depth {
        let sibling = snapshot.levels[level]
            .get(idx ^ 1)
            .copied()
            .unwrap_or(snapshot.empty[level]);
        node = if idx % 2 == 0 {
            poseidon2(&mut hasher2, &node, &sibling)
        } else {
            poseidon2(&mut hasher2, &sibling, &node)
        };
        idx /= 2;
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ironwood_occupancy_is_a_small_fraction_of_capacity() {
        let split = TierSplit::derive(19, 12);
        let occupancy = Occupancy::ironwood();
        let ratio = occupancy.fill_ratio(&split);
        assert!(
            ratio < 0.05,
            "Ironwood should fill well under 5% of the depth-19 tree, got {ratio}"
        );
        let full = Occupancy::full(&split).fill_ratio(&split);
        assert!((0.99..=1.0).contains(&full), "full occupancy was {full}");
    }

    #[test]
    fn row_local_update_reproduces_the_root_when_nothing_changed() {
        let split = TierSplit::derive(13, 8);
        let snapshot = Snapshot::build(split, Occupancy { nullifiers: 4_000 });
        // Re-deriving the path for an unchanged leaf must land on the same root.
        assert_eq!(row_local_update(&snapshot, 0), snapshot.root);
        assert_eq!(row_local_update(&snapshot, 37), snapshot.root);
    }
}
