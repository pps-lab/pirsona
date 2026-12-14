//! `PIR_FILL`: an opt-in fill for measurements against a full credential set. The service adds
//! generated P-256 credentials on every leaf below the target that Node's credentials leave
//! free, through the ordinary database path. Node's credentials keep their leaves and replace
//! the generated ones there.
//!
//! With a fill the served tree is not Node's tree, so the service keeps Node's credentials on
//! their own (`Registered`): their root is what a snapshot's `root` is checked against and what
//! Node compares with its own (`credentialRoot`), while `root` stays the served tree's root, the
//! one paths verify against. Without `PIR_FILL` none of this exists and the two roots are one.

use p256::elliptic_curve::sec1::ToEncodedPoint;
use pop_pir::PirError;
use pop_pir::database::{Diff, Entry};
use pop_pir::merkle::{EMPTY_LEAF, Hash, SparseMerkleTree, leaf_hash};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// The generated credential of a leaf: the key of the secret scalar `2^248 + leaf`, a valid
/// scalar for every leaf, so a fill is the same on every start.
pub fn entry(leaf: u32) -> Entry {
  let mut scalar = [0u8; 32];
  scalar[0] = 1;
  scalar[28..].copy_from_slice(&leaf.to_be_bytes());
  let point = p256::SecretKey::from_slice(&scalar).expect("valid scalar").public_key().to_encoded_point(false);
  let mut credential_id = b"pirsona generated credential".to_vec();
  credential_id.extend_from_slice(&leaf.to_be_bytes());
  Entry { leaf_index: leaf, credential_id, key: (point.x().unwrap()[..].try_into().unwrap(), point.y().unwrap()[..].try_into().unwrap()) }
}

/// The generated credentials of leaves `0..target` that `taken` leaves free.
pub fn entries(target: u32, taken: &HashSet<u32>) -> impl ParallelIterator<Item = Entry> + '_ {
  (0..target).into_par_iter().filter(|leaf| !taken.contains(leaf)).map(entry)
}

/// Node's credentials alone, next to a filled database.
pub struct Registered {
  tree: SparseMerkleTree,
  entries: HashMap<u32, Entry>,
}

impl Registered {
  pub fn new(height: u8) -> Self {
    Registered { tree: SparseMerkleTree::new(height), entries: HashMap::new() }
  }

  /// From a snapshot's entries; fails as the database would on a leaf out of range or a bad key.
  pub fn from_entries(height: u8, entries: &[Entry]) -> Result<Self, PirError> {
    let leaves = entries
      .par_iter()
      .map(|e| {
        if height < 32 && e.leaf_index >> height != 0 {
          return Err(PirError::IndexOutOfRange(e.leaf_index));
        }
        leaf_hash(&e.key.0, &e.key.1).map(|h| (e.leaf_index, h)).ok_or(PirError::InvalidKey)
      })
      .collect::<Result<Vec<_>, _>>()?;
    Ok(Registered { tree: SparseMerkleTree::from_leaves(height, &leaves), entries: entries.iter().map(|e| (e.leaf_index, e.clone())).collect() })
  }

  /// Root of the tree over Node's credentials alone: Node's root.
  pub fn root(&self) -> Hash {
    self.tree.root()
  }

  pub fn len(&self) -> usize {
    self.entries.len()
  }

  pub fn is_empty(&self) -> bool {
    self.entries.is_empty()
  }

  pub fn leaves(&self) -> HashSet<u32> {
    self.entries.keys().copied().collect()
  }

  /// What a snapshot changes in the database: its new, moved or re-keyed entries, and the
  /// leaves of credentials it no longer has. Generated credentials are not part of it.
  pub fn diff(&self, snapshot: &[Entry]) -> Diff {
    let seen: HashSet<u32> = snapshot.iter().map(|e| e.leaf_index).collect();
    let upserts = snapshot.iter().filter(|e| self.entries.get(&e.leaf_index) != Some(e)).cloned().collect();
    let mut removals: Vec<u32> = self.entries.keys().copied().filter(|leaf| !seen.contains(leaf)).collect();
    removals.sort_unstable();
    Diff { upserts, removals }
  }

  /// After the database took the same upsert.
  pub fn upsert(&mut self, e: Entry) {
    let Some(hash) = leaf_hash(&e.key.0, &e.key.1) else { return };
    // The same credential at another leaf: Node moved it.
    let moved: Vec<u32> = self.entries.iter().filter(|(leaf, old)| **leaf != e.leaf_index && old.credential_id == e.credential_id).map(|(leaf, _)| *leaf).collect();
    for leaf in moved {
      self.remove(leaf);
    }
    self.tree.set_leaf(e.leaf_index, hash);
    self.entries.insert(e.leaf_index, e);
  }

  /// After the database took the same removal.
  pub fn remove(&mut self, leaf: u32) {
    if self.entries.remove(&leaf).is_some() {
      self.tree.set_leaf(leaf, EMPTY_LEAF);
    }
  }
}
