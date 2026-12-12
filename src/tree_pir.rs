//! TreePIR database: the Merkle tree, its colouring and one Spiral sub-database per colour,
//! each holding the hashes of that colour's nodes `hashes_per_item` per item (64 at n = 1, 256
//! at n = 2, running across the item's polynomials) in colour-index order.

use crate::coloring::{self, PackedColor, SubDbIdx, unpack};
use crate::config::PirConfig;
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
  let hpi = cfg.hashes_per_item();
  SpiralDb::from_items(&cfg.spiral, |item, buf| {
    let start = item * hpi;
    if start >= nodes.len() {
      return false;
    }
    for (k, &n) in nodes[start..(start + hpi).min(nodes.len())].iter().enumerate() {
      buf[k * 32..k * 32 + 32].copy_from_slice(&tree.node(n as usize));
    }
    true
  })
}

impl TreePirDatabase {
  pub fn from_tree(cfg: &'static PirConfig, tree: DenseMerkleTree) -> Self {
    let coloring = coloring::tree_coloring(cfg.height);
    let sub_dbs = nodes_by_color(cfg.height, &coloring).par_iter().map(|nodes| build_sub_db(cfg, &tree, nodes)).collect();
    TreePirDatabase { cfg, tree, coloring, sub_dbs }
  }

  /// Rescales to a tree one level higher (`cfg` is that height's configuration): the leaves
  /// keep their indices, the tree is recoloured and every sub-database rebuilt with the new
  /// Spiral parameters. The old sub-databases are freed first.
  pub fn grow(&mut self, cfg: &'static PirConfig) {
    assert_eq!(cfg.height, self.cfg.height + 1, "a tree grows one level at a time");
    self.sub_dbs = Vec::new();
    *self = Self::from_tree(cfg, self.tree.grown());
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
    let hpi = self.cfg.hashes_per_item();
    let mut by_color: Vec<Vec<&NodeChange>> = vec![Vec::new(); self.cfg.height as usize];
    for c in changes.iter().filter(|c| c.node != 1) {
      by_color[unpack(coloring[c.node - 2]).color as usize].push(c);
    }
    self.sub_dbs.par_iter_mut().zip(by_color).for_each(|(db, changes)| {
      for c in changes {
        let s = unpack(coloring[c.node - 2]);
        let item = s.idx as usize / hpi;
        let offset = (s.idx as usize % hpi) * 32;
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
  use crate::config::{TEST_HEIGHT, TEST_HEIGHT_N2};

  fn leaf(i: u32) -> Hash {
    let mut h = [0u8; 32];
    h[28..].copy_from_slice(&i.to_be_bytes());
    h[0] = 1;
    h
  }

  #[test]
  fn incremental_updates_match_rebuild() {
    for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let last = cfg.leaves() - 1;
      let initial: Vec<(u32, Hash)> = (0..300).map(|i| (i * 3 % cfg.leaves(), leaf(i))).collect();
      let mut db = TreePirDatabase::from_tree(cfg, DenseMerkleTree::from_leaves(cfg.height, &initial));
      for i in 300..340 {
        db.set_leaf(i, leaf(i));
      }
      for i in 0..20 {
        db.set_leaf(i * 3, crate::merkle::EMPTY_LEAF);
      }
      db.set_leaf(last, leaf(9999));
      for c in 0..cfg.height as usize {
        assert!(db.sub_db(c) == &db.rebuild_sub_db(c), "height {h} colour {c} drifted");
      }
      // Every path node's hash sits where the client will look for it.
      for l in [0u32, 7, 301, last] {
        let subs = coloring::path_sub_indices(cfg.height, l);
        let sibs = coloring::path_siblings(cfg.height, l);
        for (s, n) in subs.iter().zip(sibs) {
          let item = db.sub_db(s.color as usize).read_item(&cfg.spiral, s.idx as usize / cfg.hashes_per_item());
          let at = (s.idx as usize % cfg.hashes_per_item()) * 32;
          assert_eq!(&item[at..at + 32], &db.tree().node(n));
        }
      }
    }
  }
}
