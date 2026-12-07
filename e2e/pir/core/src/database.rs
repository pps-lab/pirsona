//! The whole PIR database: tree + keyword table, keyed by leaf index, with an epoch that
//! advances on every mutation.

use crate::config::PirConfig;
use crate::cuckoo::{Digest, Slot, digest};
use crate::error::PirError;
use crate::kpir_db::KeywordPirDatabase;
use crate::merkle::{DenseMerkleTree, EMPTY_LEAF, Hash, leaf_hash};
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

pub struct PirDatabase {
  cfg: &'static PirConfig,
  tree: TreePirDatabase,
  kpir: KeywordPirDatabase,
  /// Digest of the credential at each leaf, if any.
  by_index: Vec<Option<Digest>>,
  count: usize,
  epoch: u64,
}

impl PirDatabase {
  pub fn from_entries(cfg: &'static PirConfig, entries: impl IntoIterator<Item = Entry>) -> Result<Self, PirError> {
    let mut by_index: Vec<Option<Digest>> = vec![None; cfg.leaves() as usize];
    let mut leaves: Vec<(u32, Hash)> = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    let mut count = 0;
    for e in entries {
      if e.leaf_index >= cfg.leaves() {
        return Err(PirError::IndexOutOfRange(e.leaf_index));
      }
      if by_index[e.leaf_index as usize].is_some() {
        return Err(PirError::State("duplicate leaf index in snapshot"));
      }
      let d = digest(&e.credential_id);
      by_index[e.leaf_index as usize] = Some(d);
      count += 1;
      if let Some((x, y)) = &e.key {
        let hash = leaf_hash(x, y).ok_or(PirError::InvalidKey)?;
        leaves.push((e.leaf_index, hash));
        slots.push(Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) });
      }
    }
    let (tree, kpir) = rayon::join(
      || TreePirDatabase::from_tree(cfg, DenseMerkleTree::from_leaves(cfg.height, &leaves)),
      || KeywordPirDatabase::from_slots(cfg, slots),
    );
    Ok(PirDatabase { cfg, tree, kpir: kpir?, by_index, count, epoch: 0 })
  }

  pub fn empty(cfg: &'static PirConfig) -> Self {
    Self::from_entries(cfg, std::iter::empty()).expect("empty database")
  }

  pub fn cfg(&self) -> &'static PirConfig {
    self.cfg
  }
  pub fn root(&self) -> Hash {
    self.tree.root()
  }
  pub fn epoch(&self) -> u64 {
    self.epoch
  }
  pub fn leaf_count(&self) -> usize {
    self.count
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
    let new_hash = match &e.key {
      Some((x, y)) => leaf_hash(x, y).ok_or(PirError::InvalidKey)?,
      None => EMPTY_LEAF,
    };
    let slot = e.key.as_ref().map(|(x, y)| Slot { digest: d, leaf: e.leaf_index, key: compress(x, y) });
    // Clear whatever was at this index (and this digest, if it sits elsewhere) first.
    if let Some(old) = self.by_index[e.leaf_index as usize] {
      self.kpir.remove(&old);
    } else {
      self.count += 1;
    }
    if let Some(prev) = self.kpir.remove(&d) {
      // Same credential at another index: Node moved it. Clear the old leaf.
      self.tree.set_leaf(prev.leaf, EMPTY_LEAF);
      self.by_index[prev.leaf as usize] = None;
      self.count -= 1;
    }
    let (_, kpir_res) = rayon::join(
      || self.tree.set_leaf(e.leaf_index, new_hash),
      || match slot {
        Some(s) => self.kpir.insert(s),
        None => Ok(()),
      },
    );
    self.by_index[e.leaf_index as usize] = Some(d);
    self.epoch += 1;
    kpir_res
  }

  /// Removes the credential at a leaf index; true if there was one.
  pub fn remove(&mut self, leaf_index: u32) -> Result<bool, PirError> {
    if leaf_index >= self.cfg.leaves() {
      return Err(PirError::IndexOutOfRange(leaf_index));
    }
    let Some(d) = self.by_index[leaf_index as usize].take() else {
      return Ok(false);
    };
    rayon::join(|| self.tree.set_leaf(leaf_index, EMPTY_LEAF), || self.kpir.remove(&d));
    self.count -= 1;
    self.epoch += 1;
    Ok(true)
  }

  /// What a snapshot would change: entries to upsert (new, moved or re-keyed) and leaf indices
  /// to remove. Compares digests and leaf hashes, so an identical snapshot yields no changes.
  pub fn diff(&self, entries: &[Entry]) -> Diff {
    let mut seen = vec![false; self.by_index.len()];
    let mut upserts = Vec::new();
    for e in entries {
      if e.leaf_index >= self.cfg.leaves() {
        upserts.push(e.clone()); // let upsert report the error
        continue;
      }
      seen[e.leaf_index as usize] = true;
      let d = digest(&e.credential_id);
      let same_id = self.by_index[e.leaf_index as usize] == Some(d);
      let want_hash = e.key.as_ref().and_then(|(x, y)| leaf_hash(x, y)).unwrap_or(EMPTY_LEAF);
      if !same_id || self.tree.tree().leaf(e.leaf_index) != want_hash {
        upserts.push(e.clone());
      }
    }
    let removals = self.by_index.iter().enumerate().filter(|(i, d)| d.is_some() && !seen[*i]).map(|(i, _)| i as u32).collect();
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

  #[cfg(test)]
  pub(crate) fn tree(&self) -> &DenseMerkleTree {
    self.tree.tree()
  }
}
