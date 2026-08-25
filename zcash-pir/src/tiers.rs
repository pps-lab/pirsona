//! Tier geometry for the Zcash nullifier-PIR tree.
//!
//! Mirrors `docs/pir-tree-spec.md` and `docs/params.md` from
//! <https://github.com/valargroup/vote-nullifier-pir>.
//!
//! The deployed configuration is a depth-19 tree split 12 + 7: the top 12
//! layers are published in the clear as "Tier 0" and the bottom 7 are served
//! by a single PIR query over "Tier 1", whose rows each hold one entire
//! depth-7 subtree worth of leaf records.
//!
//! That 12 + 7 split was chosen for the ~31,000-nullifier Ironwood pool. This
//! module derives the split for an arbitrary height so the architecture can be
//! benchmarked at its own optimum across the height range Pirsona sweeps,
//! rather than being pinned to a split chosen for a much smaller tree.

/// Bytes per Tier 1 leaf record: the punctured range `[nf_lo, nf_mid, nf_hi]`,
/// three canonical 32-byte field elements.
pub const LEAF_BYTES: usize = 96;

/// Bytes per internal Merkle node hash.
pub const HASH_BYTES: usize = 32;

/// Depth the delegation circuit expects. The exporter builds a `PIR_DEPTH`
/// root and extends it with fixed empty-subtree hashes up to this depth, so
/// that growth past the current tree size does not force new verifying keys.
pub const CIRCUIT_DEPTH: usize = 29;

/// YPIR requires at least 2^11 database rows.
pub const YPIR_MIN_ROWS: usize = 1 << 11;

/// YPIR requires at least `2048 * 14` bits per item.
pub const YPIR_MIN_ITEM_BITS: usize = 2048 * 14;

/// The geometry of one (tier0_layers, tier1_layers) split of a height-`h` tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierSplit {
    /// Total PIR tree depth, `log2` of the leaf capacity.
    pub depth: usize,
    /// Layers published in the clear.
    pub tier0_layers: usize,
    /// Layers served by PIR.
    pub tier1_layers: usize,
}

impl TierSplit {
    /// Derives the geometry of a `tier0_layers`-over-`tier1_layers` split.
    ///
    /// Panics if the split is degenerate; use [`TierSplit::try_derive`] to test
    /// a candidate without panicking.
    pub fn derive(depth: usize, tier0_layers: usize) -> Self {
        Self::try_derive(depth, tier0_layers)
            .expect("tier0_layers must be strictly between 0 and depth")
    }

    pub fn try_derive(depth: usize, tier0_layers: usize) -> Option<Self> {
        if tier0_layers == 0 || tier0_layers >= depth || depth >= usize::BITS as usize {
            return None;
        }
        Some(TierSplit {
            depth,
            tier0_layers,
            tier1_layers: depth - tier0_layers,
        })
    }

    /// Number of Tier 1 rows: one per depth-`tier0_layers` subtree.
    pub fn tier1_rows(&self) -> usize {
        1 << self.tier0_layers
    }

    /// Leaf records packed into a single Tier 1 row.
    pub fn tier1_leaves(&self) -> usize {
        1 << self.tier1_layers
    }

    /// Bytes per Tier 1 row. This is also the PIR response payload: one query
    /// retrieves an entire row.
    pub fn tier1_row_bytes(&self) -> usize {
        self.tier1_leaves() * LEAF_BYTES
    }

    /// Bits per PIR database item, as YPIR counts them.
    pub fn tier1_item_bits(&self) -> usize {
        self.tier1_row_bytes() * 8
    }

    /// Total Tier 1 database size. Independent of where the split falls.
    pub fn tier1_bytes(&self) -> usize {
        self.tier1_rows() * self.tier1_row_bytes()
    }

    /// Bytes of the plaintext Tier 0 payload: every internal hash above the
    /// split, plus one record per Tier 1 row giving that subtree's key range.
    pub fn tier0_bytes(&self) -> usize {
        let internal_nodes = (1 << self.tier0_layers) - 1;
        internal_nodes * HASH_BYTES + self.tier1_rows() * (2 * HASH_BYTES)
    }

    /// Poseidon invocations the client performs to rebuild its subtree: one
    /// 3-input hash per leaf record, one 2-input hash per internal node.
    pub fn client_hashes(&self) -> (usize, usize) {
        (self.tier1_leaves(), self.tier1_leaves() - 1)
    }

    /// Authentication path length delivered to the circuit: siblings rebuilt
    /// from the Tier 1 subtree, siblings read out of Tier 0, and fixed
    /// empty-subtree hashes padding up to [`CIRCUIT_DEPTH`].
    pub fn path_len(&self) -> usize {
        self.tier1_layers + self.tier0_layers + self.padding_layers()
    }

    pub fn padding_layers(&self) -> usize {
        CIRCUIT_DEPTH.saturating_sub(self.depth)
    }

    /// Whether this split satisfies YPIR's database-shape floors.
    pub fn meets_ypir_floors(&self) -> bool {
        self.tier1_rows() >= YPIR_MIN_ROWS && self.tier1_item_bits() >= YPIR_MIN_ITEM_BITS
    }
}

/// Every split of a height-`depth` tree that YPIR can actually serve.
pub fn feasible_splits(depth: usize) -> Vec<TierSplit> {
    (1..depth)
        .filter_map(|t| TierSplit::try_derive(depth, t))
        .filter(TierSplit::meets_ypir_floors)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fidelity anchor. At the deployed configuration our derivation must
    /// reproduce `docs/params.md` byte for byte; a mismatch means the port has
    /// drifted from the spec.
    #[test]
    fn matches_deployed_depth_19_configuration() {
        let split = TierSplit::derive(19, 12);

        assert_eq!(split.tier1_layers, 7);
        assert_eq!(split.tier1_rows(), 4_096);
        assert_eq!(split.tier1_leaves(), 128);
        assert_eq!(split.tier1_row_bytes(), 12_288);
        assert_eq!(split.tier1_item_bits(), 98_304);
        assert_eq!(split.tier1_bytes(), 50_331_648);
        assert_eq!(split.tier0_bytes(), 393_184);

        // "7 + 12 + 10 = 29"
        assert_eq!(split.padding_layers(), 10);
        assert_eq!(split.path_len(), CIRCUIT_DEPTH);

        // "4,096 rows is at least the 2,048-row minimum" and
        // "98,304 item bits is at least the 28,672-bit minimum"
        assert!(split.meets_ypir_floors());

        // Tier 0 breakdown: 4,095 * 32 = 131,040 and 4,096 * 64 = 262,144.
        assert_eq!(4_095 * HASH_BYTES + 4_096 * 2 * HASH_BYTES, 393_184);

        // Client rebuild: "at most 128 Poseidon3 leaves and 126 internal
        // Poseidon2 nodes". We count 127 internal nodes for a full 128-leaf
        // subtree; the spec's 126 excludes the subtree root, which is the
        // value Tier 0 already published.
        let (leaf_hashes, internal_hashes) = split.client_hashes();
        assert_eq!(leaf_hashes, 128);
        assert_eq!(internal_hashes - 1, 126);
    }

    #[test]
    fn tier1_total_is_split_invariant() {
        for t in 12..=16 {
            let split = TierSplit::derive(20, t);
            assert_eq!(split.tier1_bytes(), (1usize << 20) * LEAF_BYTES);
        }
    }

    #[test]
    fn feasible_splits_respect_ypir_floors() {
        for depth in [19usize, 20, 22, 24, 26, 28] {
            let splits = feasible_splits(depth);
            assert!(!splits.is_empty(), "no feasible split at depth {depth}");
            for split in splits {
                assert!(split.tier1_rows() >= YPIR_MIN_ROWS);
                assert!(split.tier1_item_bits() >= YPIR_MIN_ITEM_BITS);
            }
        }
    }
}
