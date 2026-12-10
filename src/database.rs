//! The whole PIR database: tree + keyword table, keyed by leaf index, with an epoch that
//! advances on every mutation.

use crate::config::PirConfig;
use crate::cuckoo::{Digest, Slot, digest};
use crate::error::PirError;
use crate::kpir_db::KeywordPirDatabase;
use crate::merkle::{DenseMerkleTree, EMPTY_LEAF, Hash, SparseMerkleTree, leaf_hash};
use crate::synthetic;
use std::collections::{HashMap, HashSet};
use crate::tree_pir::TreePirDatabase;
use crate::wire::{LookupRequest, LookupResponse, PathRequest, PathResponse};
use spiral_rs::client::{PublicParameters, Query};

/// A credential as Node sends it. `key` is `None` for credentials that are not P-256 (they keep
/// their leaf index but have an empty leaf and no keyword entry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
  pub leaf_index: u32,
  pub credential_id: Vec<u8>,
  pub key: Option<([u8; 32], [u8; 32])>,
}

fn compress(x: &[u8; 32], y: &[u8; 32]) -> [u8; 33] {
  let mut k = [0u8; 33];
  k[..32].copy_from_slice(x);
  k[32] = y[31] & 1;
  k
}

/// The changes between the installed database and a snapshot (see `PirDatabase::diff`).
#[derive(Debug, Default)]
pub struct Diff {
  pub upserts: Vec<Entry>,
  pub removals: Vec<u32>,
}

impl Diff {
  pub fn len(&self) -> usize {
    self.upserts.len() + self.removals.len()
  }
  pub fn is_empty(&self) -> bool {
    self.len() == 0
  }
}

/// Benchmark fill: pseudo-random leaves (and matching keyword entries) so the tree holds
/// `target` leaves in all, the real ones included. Synthetic leaves take the highest free leaf
/// indices, so the Node app's next indices stay free until the fill reaches them; an upsert at a
/// synthetic leaf replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntheticFill {
  pub target: u64,
  pub seed: u64,
}

pub struct PirDatabase {
  cfg: &'static PirConfig,
  tree: TreePirDatabase,
  kpir: KeywordPirDatabase,
  /// Digest of the real credential at each occupied leaf (synthetic leaves are tracked by the
  /// keyword table, one bit each).
  by_index: HashMap<u32, Digest>,
  /// With a synthetic fill: the tree over the real credentials alone, i.e. Node's root.
  real_tree: Option<SparseMerkleTree>,
  epoch: u64,
}

impl PirDatabase {
  pub fn from_entries(cfg: &'static PirConfig, entries: impl IntoIterator<Item = Entry>) -> Result<Self, PirError> {
    Self::from_entries_with_fill(cfg, entries, None)
  }

  /// Builds the database from the real entries and, with `fill`, a synthetic fill of the
  /// remaining leaves (see `SyntheticFill`).
  pub fn from_entries_with_fill(cfg: &'static PirConfig, entries: impl IntoIterator<Item = Entry>, fill: Option<SyntheticFill>) -> Result<Self, PirError> {
    let mut by_index: HashMap<u32, Digest> = HashMap::new();
    let mut leaves: Vec<(u32, Hash)> = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    for e in entries {
      if e.leaf_index >= cfg.leaves() {
        return Err(PirError::IndexOutOfRange(e.leaf_index));
      }
      let d = digest(&e.credential_id);
      if by_index.insert(e.leaf_index, d).is_some() {
        return Err(PirError::State("duplicate leaf index in snapshot"));
      }
      if let Some((x, y)) = &e.key {
        let hash = leaf_hash(x, y).ok_or(PirError::InvalidKey)?;
        leaves.push((e.leaf_index, hash));
        slots.push(Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) });
      }
    }
    let Some(fill) = fill else {
      let (tree, kpir) = rayon::join(
        || TreePirDatabase::from_tree(cfg, DenseMerkleTree::from_leaves(cfg.height, &leaves)),
        || KeywordPirDatabase::from_slots(cfg, slots),
      );
      return Ok(PirDatabase { cfg, tree, kpir: kpir?, by_index, real_tree: None, epoch: 0 });
    };

    let real_tree = SparseMerkleTree::from_leaves(cfg.height, &leaves);
    // Synthetic leaves: every free leaf at or above `first`, chosen so that real + synthetic
    // reaches the target.
    let total = fill.target.min(cfg.leaves() as u64);
    let want = total.saturating_sub(by_index.len() as u64);
    let mut first = cfg.leaves() as u64;
    let mut got = 0u64;
    while got < want {
      first -= 1;
      if !by_index.contains_key(&(first as u32)) {
        got += 1;
      }
    }
    let first = first as u32;
    let real_hashes: HashMap<u32, Hash> = leaves.iter().copied().collect();
    let by_index_ref = &by_index;
    let seed = fill.seed;
    let (tree, kpir) = rayon::join(
      || {
        let dense = DenseMerkleTree::from_leaf_fn(cfg.height, |l| {
          if let Some(h) = real_hashes.get(&l) {
            *h
          } else if l >= first && !by_index_ref.contains_key(&l) {
            synthetic::leaf_hash(seed, l)
          } else {
            EMPTY_LEAF
          }
        });
        drop(real_hashes);
        TreePirDatabase::from_tree(cfg, dense)
      },
      || KeywordPirDatabase::build(cfg, slots, Some(seed), (first..cfg.leaves()).filter(|l| !by_index_ref.contains_key(l))),
    );
    Ok(PirDatabase { cfg, tree, kpir: kpir?, by_index, real_tree: Some(real_tree), epoch: 0 })
  }

  pub fn empty(cfg: &'static PirConfig) -> Self {
    Self::from_entries(cfg, std::iter::empty()).expect("empty database")
  }

  /// A database with a synthetic fill that keeps no tree over the real credentials alone:
  /// `real_root()` is then the served root, and inserting or removing a credential updates the
  /// served tree only, as in a database without a fill. For benchmarks, where the fill stands in
  /// for real credentials.
  pub fn without_real_tree(mut self) -> Self {
    self.real_tree = None;
    self
  }

  pub fn cfg(&self) -> &'static PirConfig {
    self.cfg
  }
  /// Root of the served tree (synthetic leaves included).
  pub fn root(&self) -> Hash {
    self.tree.root()
  }
  /// Root of the tree over the real credentials alone (equals `root()` without a fill).
  pub fn real_root(&self) -> Hash {
    self.real_tree.as_ref().map_or_else(|| self.root(), |t| t.root())
  }
  pub fn epoch(&self) -> u64 {
    self.epoch
  }
  /// Occupied leaves, real and synthetic.
  pub fn leaf_count(&self) -> usize {
    self.by_index.len() + self.kpir.synthetic_count()
  }
  /// Occupied leaves holding real credentials.
  pub fn real_count(&self) -> usize {
    self.by_index.len()
  }
  /// Leaves holding synthetic entries.
  pub fn synthetic_count(&self) -> usize {
    self.kpir.synthetic_count()
  }
  /// The seed of the synthetic fill, if there is one.
  pub fn synthetic_seed(&self) -> Option<u64> {
    self.kpir.synthetic_seed()
  }
  pub fn stash_len(&self) -> usize {
    self.kpir.stash_len()
  }

  fn set_real_leaf(&mut self, leaf: u32, hash: Hash) {
    if let Some(t) = self.real_tree.as_mut() {
      t.set_leaf(leaf, hash);
    }
  }

  /// Inserts or replaces the credential at a leaf index (a synthetic leaf there is replaced).
  pub fn upsert(&mut self, e: Entry) -> Result<(), PirError> {
    if e.leaf_index >= self.cfg.leaves() {
      return Err(PirError::IndexOutOfRange(e.leaf_index));
    }
    let d = digest(&e.credential_id);
    let new_hash = match &e.key {
      Some((x, y)) => leaf_hash(x, y).ok_or(PirError::InvalidKey)?,
      None => EMPTY_LEAF,
    };
    let slot = e.key.as_ref().map(|(x, y)| Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) });
    // Clear whatever was at this index (and this digest, if it sits elsewhere) first.
    if let Some(old) = self.by_index.get(&e.leaf_index).copied() {
      self.kpir.remove(&old);
    } else if self.kpir.is_synthetic(e.leaf_index) {
      self.kpir.remove_leaf(e.leaf_index);
    }
    if let Some(prev) = self.kpir.remove(&d) {
      // Same credential at another index: Node moved it. Clear the old leaf.
      self.tree.set_leaf(prev.leaf, EMPTY_LEAF);
      self.by_index.remove(&prev.leaf);
      self.set_real_leaf(prev.leaf, EMPTY_LEAF);
    }
    let (_, kpir_res) = rayon::join(
      || self.tree.set_leaf(e.leaf_index, new_hash),
      || match slot {
        Some(s) => self.kpir.insert(s),
        None => Ok(()),
      },
    );
    self.by_index.insert(e.leaf_index, d);
    self.set_real_leaf(e.leaf_index, new_hash);
    self.epoch += 1;
    kpir_res
  }

  /// Removes the credential (real or synthetic) at a leaf index; true if there was one.
  pub fn remove(&mut self, leaf_index: u32) -> Result<bool, PirError> {
    if leaf_index >= self.cfg.leaves() {
      return Err(PirError::IndexOutOfRange(leaf_index));
    }
    if let Some(d) = self.by_index.remove(&leaf_index) {
      rayon::join(|| self.tree.set_leaf(leaf_index, EMPTY_LEAF), || self.kpir.remove(&d));
      self.set_real_leaf(leaf_index, EMPTY_LEAF);
    } else if self.kpir.is_synthetic(leaf_index) {
      rayon::join(|| self.tree.set_leaf(leaf_index, EMPTY_LEAF), || self.kpir.remove_leaf(leaf_index));
    } else {
      return Ok(false);
    }
    self.epoch += 1;
    Ok(true)
  }

  /// Rescales the database to a tree one level higher, doubling its capacity. Credentials keep
  /// their leaf indices (the old tree becomes the left half of the new one), the keyword table
  /// is rehashed into the new height's cuckoo shape, and every Spiral sub-database is rebuilt
  /// with the new height's parameters. Clients must use the new height from here on.
  ///
  /// The tree and the keyword table are rebuilt in parallel and in place. If the keyword table
  /// cannot be rehashed (`CuckooFull`; the new table has over twice the room, so this does not
  /// happen in practice) the error is returned with the tree already grown: rebuild the database
  /// from its entries then.
  pub fn grow(&mut self) -> Result<(), PirError> {
    let cfg = PirConfig::for_height(self.cfg.height + 1)?;
    let (_, kpir) = rayon::join(|| self.tree.grow(cfg), || self.kpir.rehash(cfg));
    kpir?;
    if let Some(t) = self.real_tree.as_mut() {
      *t = t.grown();
    }
    self.cfg = cfg;
    self.epoch += 1;
    Ok(())
  }

  /// What a snapshot would change: entries to upsert (new, moved, re-keyed, or landing on a
  /// synthetic leaf) and real leaf indices to remove. Compares digests and leaf hashes, so an
  /// identical snapshot yields no changes. Synthetic leaves are left alone.
  pub fn diff(&self, entries: &[Entry]) -> Diff {
    let mut seen: HashSet<u32> = HashSet::with_capacity(entries.len());
    let mut upserts = Vec::new();
    for e in entries {
      if e.leaf_index >= self.cfg.leaves() {
        upserts.push(e.clone()); // let upsert report the error
        continue;
      }
      seen.insert(e.leaf_index);
      let d = digest(&e.credential_id);
      let same_id = self.by_index.get(&e.leaf_index) == Some(&d);
      let want_hash = e.key.as_ref().and_then(|(x, y)| leaf_hash(x, y)).unwrap_or(EMPTY_LEAF);
      if !same_id || self.tree.tree().leaf(e.leaf_index) != want_hash {
        upserts.push(e.clone());
      }
    }
    let mut removals: Vec<u32> = self.by_index.keys().filter(|i| !seen.contains(i)).copied().collect();
    removals.sort_unstable();
    Diff { upserts, removals }
  }

  /// Applies a diff: removals first (so a credential moving to another leaf is not seen as a
  /// duplicate), then upserts.
  pub fn apply_diff(&mut self, diff: Diff) -> Result<(), PirError> {
    for leaf in diff.removals {
      self.remove(leaf)?;
    }
    for e in diff.upserts {
      self.upsert(e)?;
    }
    Ok(())
  }

  fn queries(&self, raw: &[Vec<u8>]) -> Vec<Query<'static>> {
    raw.iter().map(|q| Query::deserialize(&self.cfg.spiral, q)).collect()
  }

  /// Answers round 1. `pub_params` are the client's deserialized public parameters.
  pub fn lookup(&self, pub_params: &PublicParameters, req: &LookupRequest) -> LookupResponse {
    let queries = self.queries(&req.queries);
    let (responses, stash) = self.kpir.answer(pub_params, &queries);
    LookupResponse { param_id: req.param_id, epoch: self.epoch, responses, stash }
  }

  /// Answers round 2.
  pub fn path(&self, pub_params: &PublicParameters, req: &PathRequest) -> PathResponse {
    let queries = self.queries(&req.queries);
    let responses = self.tree.answer(pub_params, &queries);
    PathResponse { param_id: req.param_id, epoch: self.epoch, root: self.root(), responses }
  }

  pub fn deserialize_pub_params(&self, bytes: &[u8]) -> PublicParameters<'static> {
    PublicParameters::deserialize(&self.cfg.spiral, bytes)
  }

  /// The served tree (for checks).
  pub fn tree(&self) -> &DenseMerkleTree {
    self.tree.tree()
  }
}
