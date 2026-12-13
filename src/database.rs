//! The whole PIR database: tree + keyword table, keyed by leaf index, with an epoch that
//! advances on every mutation.

use crate::config::PirConfig;
use crate::cuckoo::{Slot, digest};
use crate::error::PirError;
use crate::kpir_db::KeywordPirDatabase;
use crate::merkle::{DenseMerkleTree, EMPTY_LEAF, Hash, leaf_hash};
use std::collections::HashSet;
use crate::tree_pir::TreePirDatabase;
use crate::wire::{LookupRequest, LookupResponse, PathRequest, PathResponse};
use spiral_rs::client::{PublicParameters, Query};
use rayon::prelude::*;

/// A P-256 credential as Node sends it. Both public-key coordinates are required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
  pub leaf_index: u32,
  pub credential_id: Vec<u8>,
  pub key: ([u8; 32], [u8; 32]),
}

fn compress(x: &[u8; 32], y: &[u8; 32]) -> [u8; 33] {
  let mut k = [0u8; 33];
  k[..32].copy_from_slice(x);
  k[32] = y[31] & 1;
  k
}

fn credential_leaf(x: &[u8; 32], y: &[u8; 32]) -> Result<Hash, PirError> {
  let mut point = [4u8; 65];
  point[1..33].copy_from_slice(x);
  point[33..].copy_from_slice(y);
  p256::PublicKey::from_sec1_bytes(&point).map_err(|_| PirError::InvalidKey)?;
  leaf_hash(x, y).ok_or(PirError::InvalidKey)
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

pub struct PirDatabase {
  cfg: &'static PirConfig,
  tree: TreePirDatabase,
  kpir: KeywordPirDatabase,
  epoch: u64,
}

impl PirDatabase {
  /// Builds from ordinary input, collecting it before parallel credential preprocessing.
  /// Use from_par_entries when generating credentials to parallelize the producer as well.
  pub fn from_entries(cfg: &'static PirConfig, entries: impl IntoIterator<Item = Entry>) -> Result<Self, PirError> {
    Self::from_par_entries(cfg, entries.into_iter().collect::<Vec<_>>())
  }

  /// Validates and hashes credentials in parallel, then builds the tree and keyword databases.
  pub fn from_par_entries(cfg: &'static PirConfig, entries: impl IntoParallelIterator<Item = Entry>) -> Result<Self, PirError> {
    let (leaves, slots): (Vec<(u32, Hash)>, Vec<Slot>) = entries.into_par_iter().map(|e| {
      if e.leaf_index >= cfg.leaves() {
        return Err(PirError::IndexOutOfRange(e.leaf_index));
      }
      let d = digest(&e.credential_id);
      let (x, y) = &e.key;
      let hash = credential_leaf(x, y)?;
      Ok(((e.leaf_index, hash), Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) }))
    }).collect::<Result<_, PirError>>()?;
    let (tree, kpir) = rayon::join(
      || TreePirDatabase::from_tree(cfg, DenseMerkleTree::from_leaves(cfg.height, &leaves)),
      || KeywordPirDatabase::from_slots(cfg, slots),
    );
    Ok(PirDatabase { cfg, tree, kpir: kpir?, epoch: 0 })
  }

  pub fn empty(cfg: &'static PirConfig) -> Self {
    Self::from_entries(cfg, std::iter::empty()).expect("empty database")
  }

  pub fn cfg(&self) -> &'static PirConfig {
    self.cfg
  }
  /// Root of the credential tree.
  pub fn root(&self) -> Hash {
    self.tree.root()
  }
  pub fn epoch(&self) -> u64 {
    self.epoch
  }
  /// Occupied credential indices.
  pub fn leaf_count(&self) -> usize {
    self.kpir.len()
  }
  pub fn stash_len(&self) -> usize {
    self.kpir.stash_len()
  }

  /// Inserts or replaces the credential at a leaf index.
  pub fn upsert(&mut self, e: Entry) -> Result<(), PirError> {
    if e.leaf_index >= self.cfg.leaves() {
      return Err(PirError::IndexOutOfRange(e.leaf_index));
    }
    let d = digest(&e.credential_id);
    let (x, y) = &e.key;
    let new_hash = credential_leaf(x, y)?;
    let slot = Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) };
    self.kpir.remove_leaf(e.leaf_index);
    if let Some(prev) = self.kpir.remove(&d) {
      // Same credential at another index: Node moved it. Clear the old leaf.
      self.tree.set_leaf(prev.leaf, EMPTY_LEAF);
    }
    let (_, kpir_res) = rayon::join(
      || self.tree.set_leaf(e.leaf_index, new_hash),
      || self.kpir.insert(slot),
    );
    self.epoch += 1;
    kpir_res
  }

  /// Removes the credential at a leaf index; true if there was one.
  pub fn remove(&mut self, leaf_index: u32) -> Result<bool, PirError> {
    if leaf_index >= self.cfg.leaves() {
      return Err(PirError::IndexOutOfRange(leaf_index));
    }
    if !self.kpir.contains_leaf(leaf_index) { return Ok(false); }
    rayon::join(|| self.tree.set_leaf(leaf_index, EMPTY_LEAF), || self.kpir.remove_leaf(leaf_index));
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

    self.cfg = cfg;
    self.epoch += 1;
    Ok(())
  }

  /// What a snapshot would change: entries to upsert (new, moved, or re-keyed) and indices
  /// to remove. Compares digests and leaf hashes, so an identical snapshot yields no changes.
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
      let same_id = self.kpir.get_leaf(e.leaf_index).is_some_and(|s| s.digest == d);
      let want_hash = leaf_hash(&e.key.0, &e.key.1).unwrap_or(EMPTY_LEAF);
      if !same_id || self.tree.tree().leaf(e.leaf_index) != want_hash {
        upserts.push(e.clone());
      }
    }
    let mut removals: Vec<u32> = self.kpir.entries().map(|s| s.leaf).filter(|i| !seen.contains(i)).collect();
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
