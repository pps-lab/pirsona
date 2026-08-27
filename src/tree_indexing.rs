#[inline(always)]
pub fn arr_idx(node_idx: usize) -> usize {node_idx - 1}

/// Generates the leaf index corresponding to a given node index
#[inline(always)]
pub fn leaf_idx(node_idx: usize, height: usize) -> usize {node_idx - (1 << height)}

/// Generates the node index corresponding to a given leaf index
#[inline(always)]
pub fn node_idx(leaf_idx: usize, height: usize) -> usize {leaf_idx + (1 << height)}

/// Generates node index in the swapped Merkle tree
#[inline(always)]
pub fn swapped_idx(node_idx: usize) -> usize {node_idx ^ 0x1}