//! The dense depth-`height` Merkle tree over the same Poseidon (P-256 base field, from
//! `vega/core`) and the same empty-leaf convention as `e2e/merkle.js`, so roots agree bit for bit.
//!
//! Nodes are stored in 1-based heap order (`nodes[0]` unused): root 1, children of `i` at `2i`
//! and `2i + 1`, leaf `l` at `(1 << height) + l`. Empty subtrees hold the per-level zero hash,
//! exactly what merkle.js substitutes for unpopulated nodes, so a sparse build and a dense build
//! give the same hashes.

use crate::coloring::node_of_leaf;
use pop_vega::poseidon::{self, scalar_from_be_bytes, scalar_to_be_bytes};
use rayon::prelude::*;

pub type Hash = [u8; 32];
pub const EMPTY_LEAF: Hash = [0u8; 32];

fn scalar(h: &Hash) -> pop_vega::Scalar {
  scalar_from_be_bytes(h).expect("Merkle hashes are field elements")
}

/// `H(left, right)` for internal nodes.
pub fn node_hash(left: &Hash, right: &Hash) -> Hash {
  scalar_to_be_bytes(&poseidon::node(scalar(left), scalar(right)))
}

/// The leaf for a P-256 public key, or `None` if a coordinate is not below the field modulus
/// (which cannot happen for a point on the curve).
pub fn leaf_hash(x: &[u8; 32], y: &[u8; 32]) -> Option<Hash> {
  Some(scalar_to_be_bytes(&poseidon::commitment(scalar_from_be_bytes(x)?, scalar_from_be_bytes(y)?)))
}

/// `zeros[d]` is the hash of an empty subtree of depth `d` (`zeros[0]` = empty leaf).
pub fn zero_hashes(height: u8) -> Vec<Hash> {
  let mut z = Vec::with_capacity(height as usize + 1);
  z.push(EMPTY_LEAF);
  for d in 1..=height as usize {
    let below = z[d - 1];
    z.push(node_hash(&below, &below));
  }
  z
}

pub struct DenseMerkleTree {
  height: u8,
  nodes: Vec<Hash>,
}

/// One node that changed in a `set_leaf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeChange {
  pub node: usize,
  pub old: Hash,
  pub new: Hash,
}

impl DenseMerkleTree {
  /// An empty tree.
  pub fn new(height: u8) -> Self {
    let zeros = zero_hashes(height);
    let mut nodes = vec![EMPTY_LEAF; 1usize << (height as usize + 1)];
    for level in 0..=height as usize {
      let depth = height as usize - level;
      let (start, end) = (1usize << level, 1usize << (level + 1));
      nodes[start..end].fill(zeros[depth]);
    }
    DenseMerkleTree { height, nodes }
  }

  /// Builds a tree with the given leaves set (indices must be distinct and in range), hashing
  /// only the ancestors of populated leaves, level by level in parallel.
  pub fn from_leaves(height: u8, leaves: &[(u32, Hash)]) -> Self {
    let mut tree = Self::new(height);
    for &(leaf, hash) in leaves {
      let n = node_of_leaf(leaf, height);
      tree.nodes[n] = hash;
    }
    let mut dirty: Vec<usize> = leaves.iter().map(|&(leaf, _)| node_of_leaf(leaf, height) >> 1).collect();
    dirty.par_sort_unstable();
    dirty.dedup();
    while !dirty.is_empty() {
      let nodes = &tree.nodes;
      let hashed: Vec<(usize, Hash)> = dirty.par_iter().map(|&n| (n, node_hash(&nodes[2 * n], &nodes[2 * n + 1]))).collect();
      for (n, h) in hashed {
        tree.nodes[n] = h;
      }
      if dirty[0] == 1 {
        break;
      }
      let mut parents: Vec<usize> = dirty.iter().map(|n| n >> 1).collect();
      parents.dedup();
      dirty = parents;
    }
    tree
  }

  /// Builds the full tree from a function giving every leaf, hashing every level in parallel
  /// (for dense fills; subtrees that are entirely empty reuse the zero hashes).
  pub fn from_leaf_fn<F>(height: u8, leaf: F) -> Self
  where
    F: Fn(u32) -> Hash + Sync,
  {
    let h = height as usize;
    let zeros = zero_hashes(height);
    let mut nodes = vec![EMPTY_LEAF; 1usize << (h + 1)];
    nodes[1usize << h..].par_chunks_mut(4096).enumerate().for_each(|(c, chunk)| {
      for (i, n) in chunk.iter_mut().enumerate() {
        *n = leaf((c * 4096 + i) as u32);
      }
    });
    for level in (0..h).rev() {
      let depth = h - level; // height of the subtrees rooted at this level
      let below = zeros[depth - 1];
      let empty = zeros[depth];
      let (lower, upper) = nodes.split_at_mut(1usize << (level + 1));
      let parents = &mut lower[1usize << level..];
      let children = &upper[..1usize << (level + 1)];
      parents.par_chunks_mut(1024).enumerate().for_each(|(c, chunk)| {
        for (i, p) in chunk.iter_mut().enumerate() {
          let k = c * 1024 + i;
          let (l, r) = (&children[2 * k], &children[2 * k + 1]);
          *p = if *l == below && *r == below { empty } else { node_hash(l, r) };
        }
      });
    }
    DenseMerkleTree { height, nodes }
  }

  /// The tree one level higher with the same leaves: this tree becomes the left subtree of the
  /// new root and the right subtree is empty, so only the new root is hashed.
  pub fn grown(&self) -> Self {
    let h = self.height as usize;
    let zeros = zero_hashes(self.height + 1);
    let mut nodes = vec![EMPTY_LEAF; 1usize << (h + 2)];
    nodes[1] = node_hash(&self.nodes[1], &zeros[h]);
    for level in 1..=h + 1 {
      let half = 1usize << (level - 1);
      let (left, right) = nodes[1usize << level..1usize << (level + 1)].split_at_mut(half);
      left.copy_from_slice(&self.nodes[half..2 * half]);
      right.fill(zeros[h + 1 - level]);
    }
    DenseMerkleTree { height: self.height + 1, nodes }
  }

  pub fn height(&self) -> u8 {
    self.height
  }

  pub fn root(&self) -> Hash {
    self.nodes[1]
  }

  pub fn node(&self, node: usize) -> Hash {
    self.nodes[node]
  }

  pub fn leaf(&self, leaf: u32) -> Hash {
    self.nodes[node_of_leaf(leaf, self.height)]
  }

  /// Sets a leaf and recomputes its ancestors. Returns every node whose hash changed, leaf
  /// first and root last (nodes whose value happened to stay the same are omitted).
  pub fn set_leaf(&mut self, leaf: u32, hash: Hash) -> Vec<NodeChange> {
    let mut changes = Vec::with_capacity(self.height as usize + 1);
    let mut n = node_of_leaf(leaf, self.height);
    let mut new = hash;
    loop {
      let old = self.nodes[n];
      if old == new {
        break;
      }
      self.nodes[n] = new;
      changes.push(NodeChange { node: n, old, new });
      if n == 1 {
        break;
      }
      n >>= 1;
      new = node_hash(&self.nodes[2 * n], &self.nodes[2 * n + 1]);
    }
    changes
  }

  /// Sibling hashes from the leaf up to the root's children.
  pub fn path(&self, leaf: u32) -> Vec<Hash> {
    let mut n = node_of_leaf(leaf, self.height);
    let mut out = Vec::with_capacity(self.height as usize);
    while n > 1 {
      out.push(self.nodes[n ^ 1]);
      n >>= 1;
    }
    out
  }

  /// Recomputes the root from a leaf and its path (leaf-first), for checks.
  pub fn root_from_path(height: u8, leaf: u32, leaf_hash: &Hash, path: &[Hash]) -> Hash {
    let mut cur = *leaf_hash;
    for (i, sib) in path.iter().enumerate().take(height as usize) {
      cur = if (leaf >> i) & 1 == 0 { node_hash(&cur, sib) } else { node_hash(sib, &cur) };
    }
    cur
  }
}

/// A Merkle tree that stores only its non-empty nodes: the root over the real credentials alone
/// (what the Node app computes) while the served tree also holds a synthetic fill.
pub struct SparseMerkleTree {
  height: u8,
  zeros: Vec<Hash>,
  nodes: std::collections::HashMap<usize, Hash>,
}

impl SparseMerkleTree {
  pub fn new(height: u8) -> Self {
    SparseMerkleTree { height, zeros: zero_hashes(height), nodes: Default::default() }
  }

  /// Builds the tree from leaves (distinct indices), hashing each level's populated nodes in
  /// parallel.
  pub fn from_leaves(height: u8, leaves: &[(u32, Hash)]) -> Self {
    let mut t = Self::new(height);
    let mut dirty: Vec<usize> = Vec::with_capacity(leaves.len());
    for &(leaf, hash) in leaves {
      let n = node_of_leaf(leaf, height);
      if hash != EMPTY_LEAF {
        t.nodes.insert(n, hash);
      }
      dirty.push(n >> 1);
    }
    dirty.par_sort_unstable();
    dirty.dedup();
    let mut depth = 1;
    while !dirty.is_empty() {
      let tr = &t;
      let hashed: Vec<(usize, Hash)> = dirty.par_iter().map(|&n| (n, node_hash(&tr.get(2 * n), &tr.get(2 * n + 1)))).collect();
      for (n, h) in hashed {
        if h == t.zeros[depth] {
          t.nodes.remove(&n);
        } else {
          t.nodes.insert(n, h);
        }
      }
      if dirty[0] == 1 {
        break;
      }
      let mut parents: Vec<usize> = dirty.iter().map(|n| n >> 1).collect();
      parents.dedup();
      dirty = parents;
      depth += 1;
    }
    t
  }

  /// The tree one level higher with the same leaves (see `DenseMerkleTree::grown`).
  pub fn grown(&self) -> Self {
    let zeros = zero_hashes(self.height + 1);
    let mut nodes: std::collections::HashMap<usize, Hash> = self
      .nodes
      .iter()
      .map(|(&n, &h)| {
        let level = usize::BITS as usize - 1 - n.leading_zeros() as usize;
        (n + (1usize << level), h)
      })
      .collect();
    if let Some(root) = self.nodes.get(&1) {
      nodes.insert(1, node_hash(root, &zeros[self.height as usize]));
    }
    SparseMerkleTree { height: self.height + 1, zeros, nodes }
  }

  fn get(&self, node: usize) -> Hash {
    let level = usize::BITS as usize - 1 - node.leading_zeros() as usize;
    self.nodes.get(&node).copied().unwrap_or(self.zeros[self.height as usize - level])
  }

  pub fn root(&self) -> Hash {
    self.get(1)
  }

  pub fn set_leaf(&mut self, leaf: u32, hash: Hash) {
    let mut n = node_of_leaf(leaf, self.height);
    let mut new = hash;
    let mut depth = 0;
    loop {
      if new == self.zeros[depth] {
        self.nodes.remove(&n);
      } else {
        self.nodes.insert(n, new);
      }
      if n == 1 {
        break;
      }
      n >>= 1;
      depth += 1;
      new = node_hash(&self.get(2 * n), &self.get(2 * n + 1));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn sparse_build_matches_incremental() {
    let h = 6u8;
    let leaves: Vec<(u32, Hash)> = [3u32, 17, 18, 40, 63].iter().map(|&l| (l, { let mut x = [0u8; 32]; x[31] = l as u8; x[0] = 1; x })).collect();
    let built = DenseMerkleTree::from_leaves(h, &leaves);
    let mut inc = DenseMerkleTree::new(h);
    for &(l, hash) in &leaves {
      let changes = inc.set_leaf(l, hash);
      assert_eq!(changes.last().unwrap().node, 1);
    }
    assert_eq!(built.nodes, inc.nodes);
    for &(l, hash) in &leaves {
      assert_eq!(DenseMerkleTree::root_from_path(h, l, &hash, &built.path(l)), built.root());
    }
    // Clearing a leaf restores the empty-tree hashes along its path.
    let empty = DenseMerkleTree::new(h);
    let mut cleared = DenseMerkleTree::from_leaves(h, &leaves[..1]);
    cleared.set_leaf(leaves[0].0, EMPTY_LEAF);
    assert_eq!(cleared.nodes, empty.nodes);
    assert!(cleared.set_leaf(5, EMPTY_LEAF).is_empty());
  }

  #[test]
  fn dense_and_sparse_builds_agree() {
    let h = 7u8;
    let leaves: Vec<(u32, Hash)> = [0u32, 5, 64, 127].iter().map(|&l| (l, { let mut x = [0u8; 32]; x[31] = l as u8 + 1; x })).collect();
    let sparse = DenseMerkleTree::from_leaves(h, &leaves);
    let dense = DenseMerkleTree::from_leaf_fn(h, |l| leaves.iter().find(|(i, _)| *i == l).map_or(EMPTY_LEAF, |(_, x)| *x));
    assert_eq!(sparse.nodes, dense.nodes);
    let full = DenseMerkleTree::from_leaf_fn(h, |l| { let mut x = [0u8; 32]; x[30] = 1; x[31] = l as u8; x });
    let mut inc = DenseMerkleTree::new(h);
    for l in 0..128u32 {
      inc.set_leaf(l, full.leaf(l));
    }
    assert_eq!(inc.nodes, full.nodes);
    let mut sm = SparseMerkleTree::new(h);
    assert_eq!(sm.root(), DenseMerkleTree::new(h).root());
    for &(l, x) in &leaves {
      sm.set_leaf(l, x);
    }
    assert_eq!(sm.root(), sparse.root());
    assert_eq!(SparseMerkleTree::from_leaves(h, &leaves).root(), sparse.root());
    sm.set_leaf(5, EMPTY_LEAF);
    let mut s2 = DenseMerkleTree::from_leaves(h, &leaves);
    s2.set_leaf(5, EMPTY_LEAF);
    assert_eq!(sm.root(), s2.root());
    for &(l, _) in &leaves {
      sm.set_leaf(l, EMPTY_LEAF);
    }
    assert!(sm.nodes.is_empty());
  }

  #[test]
  fn matches_merkle_js_vector() {
    // Generated by e2e/test/gen-pir-merkle-vector.js with e2e/merkle.js (see tests/vectors).
    let v: serde_json::Value = serde_json::from_str(include_str!("../tests/vectors/merkle.json")).unwrap();
    let h = v["depth"].as_u64().unwrap() as u8;
    let hx = |s: &str| -> Hash { hex::decode(s.trim_start_matches("0x")).unwrap().try_into().unwrap() };
    let leaves: Vec<(u32, Hash)> = v["leaves"]
      .as_array()
      .unwrap()
      .iter()
      .map(|l| {
        let idx = l["index"].as_u64().unwrap() as u32;
        let hash = match (l["x"].as_str(), l["y"].as_str()) {
          (Some(x), Some(y)) => leaf_hash(&hx(x), &hx(y)).unwrap(),
          _ => EMPTY_LEAF,
        };
        assert_eq!(hash, hx(l["leaf"].as_str().unwrap()));
        (idx, hash)
      })
      .collect();
    let tree = DenseMerkleTree::from_leaves(h, &leaves);
    assert_eq!(tree.root(), hx(v["root"].as_str().unwrap()));
    let zeros = zero_hashes(h);
    for (i, z) in v["zeros"].as_array().unwrap().iter().enumerate() {
      assert_eq!(zeros[i], hx(z.as_str().unwrap()));
    }
    let proof = &v["proof"];
    let leaf = proof["index"].as_u64().unwrap() as u32;
    let path: Vec<Hash> = proof["pathElements"].as_array().unwrap().iter().map(|e| hx(e.as_str().unwrap())).collect();
    assert_eq!(tree.path(leaf), path);
    let indices: Vec<u64> = proof["pathIndices"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect();
    assert_eq!(indices, (0..h).map(|i| ((leaf >> i) & 1) as u64).collect::<Vec<_>>());
  }
}
