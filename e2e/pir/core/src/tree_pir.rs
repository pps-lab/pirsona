//! TreePIR database: the Merkle tree, its colouring and one Spiral sub-database per colour,
//! each holding the hashes of that colour's nodes 64 per item in colour-index order.

use crate::coloring::{self, PackedColor, SubDbIdx, unpack};
use crate::config::{HASHES_PER_ITEM, PirConfig};
use crate::merkle::{DenseMerkleTree, Hash, NodeChange};
use crate::spiral_db::SpiralDb;
use rayon::prelude::*;
use spiral_rs::client::{PublicParameters, Query};

pub struct TreePirDatabase {
  cfg: &'static PirConfig,
  tree: DenseMerkleTree,
  /// `(color, idx)` of node `n` at `coloring[n - 2]`.
  coloring: Vec<PackedColor>,
  sub_dbs: Vec<SpiralDb>,
}

/// Per colour, the node at each colour index.
fn nodes_by_color(height: u8, coloring: &[PackedColor]) -> Vec<Vec<u32>> {
  let mut counts = vec![0usize; height as usize];
  for &p in coloring {
    counts[unpack(p).color as usize] += 1;
  }
  let mut out: Vec<Vec<u32>> = counts.iter().map(|&c| vec![0u32; c]).collect();
  for (i, &p) in coloring.iter().enumerate() {
    let c = unpack(p);
    out[c.color as usize][c.idx as usize] = (i + 2) as u32;
  }
  out
}

fn build_sub_db(cfg: &PirConfig, tree: &DenseMerkleTree, nodes: &[u32]) -> SpiralDb {
  SpiralDb::from_items(&cfg.spiral, |item, buf| {
    let start = item * HASHES_PER_ITEM;
    if start >= nodes.len() {
      return false;
    }
    for (k, &n) in nodes[start..(start + HASHES_PER_ITEM).min(nodes.len())].iter().enumerate() {
      buf[k * 32..k * 32 + 32].copy_from_slice(&tree.node(n as usize));
    }
    true
  })
}

impl TreePirDatabase {
  pub fn from_tree(cfg: &'static PirConfig, tree: DenseMerkleTree) -> Self {
    let coloring = coloring::tree_coloring(cfg.height);
    let sub_dbs = nodes_by_color(cfg.height, &coloring).iter().map(|nodes| build_sub_db(cfg, &tree, nodes)).collect();
    TreePirDatabase { cfg, tree, coloring, sub_dbs }
  }

  pub fn tree(&self) -> &DenseMerkleTree {
    &self.tree
  }

  pub fn root(&self) -> Hash {
    self.tree.root()
  }

  pub fn sub_idx(&self, node: usize) -> SubDbIdx {
    unpack(self.coloring[node - 2])
  }

  /// Sets a leaf and pushes every changed non-root node into its sub-database. The siblings
  /// of a path have distinct colours, but the path nodes themselves need not, so a
  /// sub-database may take several patches; they are applied in order, sub-databases in
  /// parallel.
  pub fn set_leaf(&mut self, leaf: u32, hash: Hash) -> Vec<NodeChange> {
    let changes = self.tree.set_leaf(leaf, hash);
    let spiral = &self.cfg.spiral;
    let coloring = &self.coloring;
    let mut by_color: Vec<Vec<&NodeChange>> = vec![Vec::new(); self.cfg.height as usize];
    for c in changes.iter().filter(|c| c.node != 1) {
      by_color[unpack(coloring[c.node - 2]).color as usize].push(c);
    }
    self.sub_dbs.par_iter_mut().zip(by_color).for_each(|(db, changes)| {
      for c in changes {
        let s = unpack(coloring[c.node - 2]);
        let item = s.idx as usize / HASHES_PER_ITEM;
        let offset = (s.idx as usize % HASHES_PER_ITEM) * 32;
        db.apply_patch(spiral, item, offset, &c.old, &c.new);
      }
    });
    changes
  }

  /// Answers the path round: one response per colour.
  pub fn answer(&self, pub_params: &PublicParameters, queries: &[Query]) -> Vec<Vec<u8>> {
    let spiral = &self.cfg.spiral;
    self.sub_dbs.par_iter().zip(queries).map(|(db, q)| db.answer(spiral, pub_params, q)).collect()
  }

  #[cfg(test)]
  pub(crate) fn sub_db(&self, color: usize) -> &SpiralDb {
    &self.sub_dbs[color]
  }

  #[cfg(test)]
  pub(crate) fn rebuild_sub_db(&self, color: usize) -> SpiralDb {
    build_sub_db(self.cfg, &self.tree, &nodes_by_color(self.cfg.height, &self.coloring)[color])
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::TEST_HEIGHT;

  fn leaf(i: u32) -> Hash {
    let mut h = [0u8; 32];
    h[28..].copy_from_slice(&i.to_be_bytes());
    h[0] = 1;
    h
  }

  #[test]
  fn incremental_updates_match_rebuild() {
    let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
    let initial: Vec<(u32, Hash)> = (0..300).map(|i| (i * 3 % 1024, leaf(i))).collect();
    let mut db = TreePirDatabase::from_tree(cfg, DenseMerkleTree::from_leaves(cfg.height, &initial));
    for i in 300..340 {
      db.set_leaf(i, leaf(i));
    }
    for i in 0..20 {
      db.set_leaf(i * 3, crate::merkle::EMPTY_LEAF);
    }
    db.set_leaf(1023, leaf(9999));
    for c in 0..cfg.height as usize {
      assert!(db.sub_db(c) == &db.rebuild_sub_db(c), "colour {c} drifted");
    }
    // Every path node's hash sits where the client will look for it.
    for l in [0u32, 7, 301, 1023] {
      let subs = coloring::path_sub_indices(cfg.height, l);
      let sibs = coloring::path_siblings(cfg.height, l);
      for (s, n) in subs.iter().zip(sibs) {
        let item = db.sub_db(s.color as usize).read_item(&cfg.spiral, s.idx as usize / HASHES_PER_ITEM);
        let at = (s.idx as usize % HASHES_PER_ITEM) * 32;
        assert_eq!(&item[at..at + 32], &db.tree().node(n));
      }
    }
  }
}
