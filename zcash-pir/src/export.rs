//! Tier 0 / Tier 1 export and the client-side reconstruction.
//!
//! Mirrors `pir/export/src/{tier0,tier1}.rs` and the eight-step client
//! procedure in `docs/pir-tree-spec.md` of
//! <https://github.com/valargroup/vote-nullifier-pir>.
//!
//! The architectural point this module makes concrete: because the tree is
//! sorted by the lookup key and its top layers are published in the clear, the
//! client finds its row by **binary search over plaintext**. There is no
//! keyword-PIR step at all — one PIR query, for the subtree block, is the whole
//! private part of the protocol.

use rayon::prelude::*;

use crate::imt::{
    poseidon2, poseidon2_hasher, poseidon3, poseidon3_hasher, Hash, Nullifier, PuncturedRange,
};
use crate::tiers::{TierSplit, HASH_BYTES, LEAF_BYTES};

/// The plaintext payload every client downloads once and caches.
///
/// Holds every internal hash strictly above the split, plus one record per
/// Tier 1 row carrying that subtree's lowest key and its root.
pub struct Tier0 {
    /// Internal hashes above the split, `internal[k - 1]` being the level `k`
    /// steps up from the subtree roots. Totals
    /// `2^(t-1) + ... + 2^1 + 2^0 = 2^t - 1` nodes.
    pub internal: Vec<Vec<Hash>>,
    /// Lowest key covered by each Tier 1 row; the binary-search index.
    pub min_keys: Vec<Nullifier>,
    /// Root of each Tier 1 row's subtree.
    pub subtree_roots: Vec<Hash>,
    pub split: TierSplit,
}

impl Tier0 {
    /// Wire size of the payload, matching `docs/params.md`'s accounting:
    /// internal hashes at 32 bytes, plus a 64-byte record per row.
    pub fn bytes(&self) -> usize {
        let internal: usize = self.internal.iter().map(|level| level.len()).sum();
        internal * HASH_BYTES + self.min_keys.len() * (2 * HASH_BYTES)
    }

    /// Step 2 of the client procedure: binary-search the row boundaries.
    ///
    /// Returns the row whose subtree covers `value`.
    pub fn row_for_value(&self, value: &Nullifier) -> Option<usize> {
        self.min_keys
            .partition_point(|min_key| min_key <= value)
            .checked_sub(1)
    }

    /// Step 3: the sibling hashes from the subtree root up to the tree root.
    pub fn siblings_for_row(&self, row: usize) -> Vec<Hash> {
        let mut siblings = Vec::with_capacity(self.split.tier0_layers);
        let mut idx = row;

        // The first sibling comes from the depth-12 level itself.
        siblings.push(self.subtree_roots[idx ^ 1]);
        idx /= 2;

        // `internal[k - 1]` holds the level `k` steps above the subtree roots,
        // so walk it forward to move upward toward the root.
        for level in 1..self.split.tier0_layers {
            let nodes = &self.internal[level - 1];
            siblings.push(nodes[idx ^ 1]);
            idx /= 2;
        }
        siblings
    }
}

/// Builds the Tier 0 payload from the tree levels and the leaf ranges.
pub fn export_tier0(
    levels: &[Vec<Hash>],
    ranges: &[PuncturedRange],
    empty: &[Hash],
    split: &TierSplit,
) -> Tier0 {
    let rows = split.tier1_rows();
    let leaves_per_row = split.tier1_leaves();

    // Level `tier1_layers` of the tree is exactly the per-row subtree roots.
    let root_level = &levels[split.tier1_layers];
    let subtree_roots: Vec<Hash> = (0..rows)
        .map(|s| {
            root_level
                .get(s)
                .copied()
                .unwrap_or(empty[split.tier1_layers])
        })
        .collect();

    // A row's lowest key is the nf_lo of its first leaf. Rows past the end of
    // the populated prefix inherit the maximum key so they sort last and are
    // never selected.
    let mut sentinel_high = [0xffu8; 32];
    crate::imt::canonicalize(&mut sentinel_high);
    let min_keys: Vec<Nullifier> = (0..rows)
        .map(|s| {
            ranges
                .get(s * leaves_per_row)
                .map(|r| r[0])
                .unwrap_or(sentinel_high)
        })
        .collect();

    // Every level above the split, up to and including the root. The root is
    // never used as a sibling but is part of the published payload, and it is
    // what makes the count `2^tier0_layers - 1`.
    let internal: Vec<Vec<Hash>> = (1..=split.tier0_layers)
        .map(|level| {
            let tree_level = split.tier1_layers + level;
            let width = 1usize << (split.tier0_layers - level);
            (0..width)
                .map(|i| {
                    levels[tree_level]
                        .get(i)
                        .copied()
                        .unwrap_or(empty[tree_level])
                })
                .collect()
        })
        .collect();

    Tier0 {
        internal,
        min_keys,
        subtree_roots,
        split: *split,
    }
}

/// Serializes one Tier 1 row: `tier1_leaves` records of
/// `[nf_lo, nf_mid, nf_hi]`, unoccupied slots left zeroed.
///
/// Rows are independent of one another, which is what makes a row-local
/// rebuild possible in principle even though the deployment rebuilds wholesale.
pub fn export_tier1_row(ranges: &[PuncturedRange], row: usize, split: &TierSplit) -> Vec<u8> {
    let leaves_per_row = split.tier1_leaves();
    let mut buf = vec![0u8; split.tier1_row_bytes()];
    let base = row * leaves_per_row;
    for i in 0..leaves_per_row {
        let Some(range) = ranges.get(base + i) else {
            break;
        };
        let at = i * LEAF_BYTES;
        buf[at..at + 32].copy_from_slice(&range[0]);
        buf[at + 32..at + 64].copy_from_slice(&range[1]);
        buf[at + 64..at + 96].copy_from_slice(&range[2]);
    }
    buf
}

/// Serializes the whole Tier 1 database, row by row.
pub fn export_tier1(ranges: &[PuncturedRange], split: &TierSplit) -> Vec<Vec<u8>> {
    (0..split.tier1_rows())
        .into_par_iter()
        .map(|row| export_tier1_row(ranges, row, split))
        .collect()
}

/// Parses a Tier 1 row back into its punctured ranges.
pub fn parse_tier1_row(row_bytes: &[u8], split: &TierSplit) -> Vec<PuncturedRange> {
    (0..split.tier1_leaves())
        .map(|i| {
            let at = i * LEAF_BYTES;
            let mut range = [[0u8; 32]; 3];
            for (j, slot) in range.iter_mut().enumerate() {
                slot.copy_from_slice(&row_bytes[at + j * 32..at + (j + 1) * 32]);
            }
            range
        })
        .collect()
}

/// Steps 5 and 6: locate the leaf within a decoded row that covers `value`.
pub fn find_leaf_in_row(
    ranges: &[PuncturedRange],
    value: &Nullifier,
) -> Option<usize> {
    ranges.iter().position(|r| {
        // Unoccupied slots are all-zero and cover nothing.
        r != &[[0u8; 32]; 3] && &r[0] < value && value < &r[2] && &r[1] != value
    })
}

/// Step 7: rebuild the row's subtree and return the sibling path from
/// `leaf_idx` up to the subtree root.
///
/// This is the client-side compute the architecture trades a PIR round trip
/// for: one 3-input hash per leaf record, one 2-input hash per internal node.
pub fn rebuild_subtree_path(
    row_ranges: &[PuncturedRange],
    leaf_idx: usize,
    split: &TierSplit,
) -> (Vec<Hash>, Hash) {
    let mut hasher3 = poseidon3_hasher();
    let mut hasher2 = poseidon2_hasher();

    let mut level: Vec<Hash> = row_ranges.iter().map(|r| poseidon3(&mut hasher3, r)).collect();

    let mut siblings = Vec::with_capacity(split.tier1_layers);
    let mut idx = leaf_idx;
    for _ in 0..split.tier1_layers {
        siblings.push(level[idx ^ 1]);
        level = level
            .chunks(2)
            .map(|pair| poseidon2(&mut hasher2, &pair[0], &pair[1]))
            .collect();
        idx /= 2;
    }
    (siblings, level[0])
}

/// Step 8: the fixed empty-subtree hashes padding the path out to the depth the
/// circuit expects.
pub fn padding_siblings(empty: &[Hash], split: &TierSplit) -> Vec<Hash> {
    (split.depth..split.depth + split.padding_layers())
        .map(|level| empty[level])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imt::*;
    use crate::tiers::CIRCUIT_DEPTH;

    /// Full retrieval round trip against a directly-read Tier 1 row: the
    /// architecture end to end, minus the PIR layer.
    #[test]
    fn reconstructs_an_exclusion_path_to_the_published_root() {
        let depth = 13;
        let split = TierSplit::derive(depth, 8);
        let empty = precompute_empty_hashes(CIRCUIT_DEPTH);

        let nullifiers = with_sentinels(&random_sorted_nullifiers(4_000));
        let ranges = build_punctured_ranges(&nullifiers);
        verify_punctured_range_spans(&ranges).expect("spans bounded");
        assert!(ranges.len() <= 1 << depth);

        let leaves = commit_punctured_ranges(&ranges);
        let (root, levels) = build_levels(leaves, &empty, depth);
        let tier0 = export_tier0(&levels, &ranges, &empty, &split);
        let tier1 = export_tier1(&ranges, &split);

        assert_eq!(tier0.bytes(), split.tier0_bytes());
        assert_eq!(tier1.len(), split.tier1_rows());
        assert_eq!(tier1[0].len(), split.tier1_row_bytes());

        let mut checked = 0;
        let rng = fastrand::Rng::new();
        while checked < 40 {
            let mut probe = [0u8; 32];
            rng.clone().fill(&mut probe);
            canonicalize(&mut probe);
            if nullifiers.binary_search(&probe).is_ok() {
                continue;
            }
            // Only values inside the covered interval are provable.
            if find_punctured_range_for_value(&ranges, &probe).is_none() {
                continue;
            }

            let row = tier0.row_for_value(&probe).expect("row covers the probe");
            let row_ranges = parse_tier1_row(&tier1[row], &split);
            let leaf_in_row = find_leaf_in_row(&row_ranges, &probe).expect("leaf covers probe");

            // The recovered range genuinely excludes the probe.
            let range = row_ranges[leaf_in_row];
            assert!(range[0] < probe && probe < range[2] && range[1] != probe);

            let (subtree_siblings, subtree_root) =
                rebuild_subtree_path(&row_ranges, leaf_in_row, &split);
            assert_eq!(subtree_root, tier0.subtree_roots[row]);

            let mut path = subtree_siblings;
            path.extend(tier0.siblings_for_row(row));
            assert_eq!(path.len(), depth);

            let global_leaf = row * split.tier1_leaves() + leaf_in_row;
            let mut hasher3 = poseidon3_hasher();
            let leaf_hash = poseidon3(&mut hasher3, &range);
            assert_eq!(root_from_path(leaf_hash, global_leaf, &path), root);

            // Padded out, the path is the length the circuit expects.
            path.extend(padding_siblings(&empty, &split));
            assert_eq!(path.len(), CIRCUIT_DEPTH);
            assert_eq!(path.len(), split.path_len());

            checked += 1;
        }
    }
}
