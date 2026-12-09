//! Keyword-PIR database: the cuckoo table plus one Spiral sub-database per cuckoo table, with
//! the packed plaintext of every item kept alongside so updates are sparse deltas.

use crate::config::PirConfig;
use crate::cuckoo::{CuckooTable, Digest, Slot, TableUpdate};
use crate::error::PirError;
use crate::kpir::{entry_byte_range, pack_standalone, write_entry};
use crate::spiral_db::SpiralDb;
use rayon::prelude::*;
use spiral_rs::client::{PublicParameters, Query};

pub struct KeywordPirDatabase {
  cfg: &'static PirConfig,
  table: CuckooTable,
  /// Per cuckoo table: `num_items * item_bytes` packed plaintext.
  plain: Vec<Vec<u8>>,
  sub_dbs: Vec<SpiralDb>,
}

impl KeywordPirDatabase {
  /// Builds the table from slots (digests and leaves must be distinct).
  pub fn from_slots(cfg: &'static PirConfig, slots: impl IntoIterator<Item = Slot>) -> Result<Self, PirError> {
    Self::build(cfg, slots, None, std::iter::empty())
  }

  /// Builds the table from real slots plus, with `synthetic_seed`, the synthetic entries of
  /// `synthetic_leaves` (leaves without a real slot).
  pub fn build(
    cfg: &'static PirConfig,
    slots: impl IntoIterator<Item = Slot>,
    synthetic_seed: Option<u64>,
    synthetic_leaves: impl IntoIterator<Item = u32>,
  ) -> Result<Self, PirError> {
    let mut table = CuckooTable::new(cfg.cuckoo);
    for s in slots {
      table.insert(s)?;
    }
    if let Some(seed) = synthetic_seed {
      table.enable_synthetic(seed);
      for leaf in synthetic_leaves {
        table.insert_synthetic(leaf, None)?;
      }
    }
    Ok(Self::from_table(cfg, table))
  }

  /// Packs a cuckoo table into its plaintext and Spiral sub-databases.
  fn from_table(cfg: &'static PirConfig, table: CuckooTable) -> Self {
    let tables = cfg.cuckoo.num_tables as usize;
    let item_bytes = cfg.item_bytes();
    let plain: Vec<Vec<u8>> = (0..tables)
      .into_par_iter()
      .map(|t| {
        let mut buf = vec![0u8; cfg.num_items() * item_bytes + 8];
        Self::pack_table(cfg, &table, t, &mut buf);
        buf.truncate(cfg.num_items() * item_bytes);
        buf
      })
      .collect();
    let sub_dbs = plain
      .iter()
      .map(|p| {
        SpiralDb::from_items(&cfg.spiral, |item, buf| {
          let src = &p[item * item_bytes..(item + 1) * item_bytes];
          if src.iter().all(|&b| b == 0) {
            return false;
          }
          buf.copy_from_slice(src);
          true
        })
      })
      .collect();
    KeywordPirDatabase { cfg, table, plain, sub_dbs }
  }

  /// Rescales to another height's parameters: rehashes every entry into a cuckoo table of the
  /// new shape and rebuilds the Spiral sub-databases from it. The old sub-databases are freed
  /// before the new ones are built. On an error (an entry found no place, or a leaf is out of
  /// range for the new height) nothing has changed.
  pub fn rehash(&mut self, cfg: &'static PirConfig) -> Result<(), PirError> {
    let table = self.table.rehashed(cfg.cuckoo)?;
    self.sub_dbs = Vec::new();
    self.plain = Vec::new();
    *self = Self::from_table(cfg, table);
    Ok(())
  }

  fn pack_table(cfg: &PirConfig, table: &CuckooTable, t: usize, buf: &mut [u8]) {
    let cp = &cfg.cuckoo;
    let bpi = cfg.buckets_per_item();
    let item_bytes = cfg.item_bytes();
    for bucket in 0..cp.table_size as usize {
      let item = bucket / bpi;
      let in_item = bucket % bpi;
      let item_buf = &mut buf[item * item_bytes..item * item_bytes + item_bytes + 8];
      for idx in 0..cp.bucket_size as usize {
        write_entry(cp, item_buf, in_item, idx, table.slot(t, bucket as u32, idx).as_ref());
      }
    }
  }

  pub fn len(&self) -> usize {
    self.table.len()
  }

  pub fn is_empty(&self) -> bool {
    self.table.is_empty()
  }

  pub fn get(&self, digest: &Digest) -> Option<Slot> {
    self.table.get(digest)
  }

  pub fn stash_len(&self) -> usize {
    self.table.stash_len()
  }

  pub fn contains_leaf(&self, leaf: u32) -> bool {
    self.table.contains_leaf(leaf)
  }

  pub fn is_synthetic(&self, leaf: u32) -> bool {
    self.table.is_synthetic(leaf)
  }

  pub fn synthetic_count(&self) -> usize {
    self.table.synthetic_count()
  }

  pub fn synthetic_seed(&self) -> Option<u64> {
    self.table.synthetic_seed()
  }

  fn apply_updates(&mut self, updates: &[TableUpdate]) {
    let cfg = self.cfg;
    let cp = &cfg.cuckoo;
    let bpi = cfg.buckets_per_item();
    let item_bytes = cfg.item_bytes();
    // Group by table so sub-databases update in parallel; within a table keep order, since
    // several updates may hit one polynomial.
    let mut by_table: Vec<Vec<&TableUpdate>> = vec![Vec::new(); cp.num_tables as usize];
    for u in updates {
      by_table[u.table as usize].push(u);
    }
    let spiral = &cfg.spiral;
    self.sub_dbs.par_iter_mut().zip(self.plain.par_iter_mut()).zip(by_table).for_each(|((db, plain), ups)| {
      for u in ups {
        let item = u.bucket as usize / bpi;
        let in_item = u.bucket as usize % bpi;
        let range = entry_byte_range(cp, in_item, u.idx as usize);
        let base = item * item_bytes;
        let old: Vec<u8> = plain[base + range.start..base + range.end].to_vec();
        // write_entry reads/writes whole words past the entry's last byte within the item, so
        // work on a copy of the item with slack and copy the entry's bytes back.
        let mut copy = vec![0u8; item_bytes + 8];
        copy[..item_bytes].copy_from_slice(&plain[base..base + item_bytes]);
        write_entry(cp, &mut copy, in_item, u.idx as usize, u.value.as_ref());
        let new = &copy[range.start..range.end];
        db.apply_patch(spiral, item, range.start, &old, new);
        plain[base + range.start..base + range.end].copy_from_slice(new);
      }
    });
  }

  /// Inserts a slot whose digest is not yet present.
  pub fn insert(&mut self, slot: Slot) -> Result<(), PirError> {
    let updates = self.table.insert(slot)?;
    self.apply_updates(&updates);
    Ok(())
  }

  /// Removes whatever entry (real or synthetic) leaf `leaf` has.
  pub fn remove_leaf(&mut self, leaf: u32) -> Option<Slot> {
    let (updates, removed) = self.table.remove_leaf(leaf);
    self.apply_updates(&updates);
    removed
  }

  /// Removes a digest; returns the removed slot if it was present.
  pub fn remove(&mut self, digest: &Digest) -> Option<Slot> {
    let (updates, removed) = self.table.remove(digest);
    self.apply_updates(&updates);
    removed
  }

  /// Answers the keyword round: one response per table plus the stash in the clear.
  pub fn answer(&self, pub_params: &PublicParameters, queries: &[Query]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let spiral = &self.cfg.spiral;
    let responses = self.sub_dbs.par_iter().zip(queries).map(|(db, q)| db.answer(spiral, pub_params, q)).collect();
    let stash = self.table.stash().iter().map(|s| pack_standalone(&self.cfg.cuckoo, s)).collect();
    (responses, stash)
  }

  #[cfg(test)]
  pub(crate) fn sub_db(&self, t: usize) -> &SpiralDb {
    &self.sub_dbs[t]
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::{TEST_HEIGHT, TEST_HEIGHT_N2};
  use crate::cuckoo::digest;

  fn slot(i: u32) -> Slot {
    let d = digest(&i.to_be_bytes());
    let mut key = [0u8; 33];
    key[..32].copy_from_slice(&d);
    key[32] = (i & 1) as u8;
    Slot { digest: d, leaf: i, key }
  }

  #[test]
  fn incremental_updates_match_rebuild() {
    for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let mut db = KeywordPirDatabase::from_slots(cfg, (0..200).map(slot)).unwrap();
      for i in 200..260 {
        db.insert(slot(i)).unwrap();
      }
      for i in (0..100).step_by(3) {
        assert_eq!(db.remove(&slot(i).digest), Some(slot(i)));
      }
      assert_eq!(db.remove(&slot(5000).digest), None);
      let expected: Vec<Slot> = (0..260).filter(|i| !(i < &100 && i % 3 == 0)).map(slot).collect();
      for s in &expected {
        assert_eq!(db.get(&s.digest), Some(*s));
      }
      // The sparse patches kept every sub-database equal to its plaintext.
      for t in 0..cfg.cuckoo.num_tables as usize {
        let rebuilt = SpiralDb::from_items(&cfg.spiral, |item, buf| {
          let ib = cfg.item_bytes();
          buf.copy_from_slice(&db.plain[t][item * ib..(item + 1) * ib]);
          true
        });
        assert!(db.sub_db(t) == &rebuilt, "height {h} table {t} drifted from its plaintext");
      }
      // And the plaintext equals a fresh packing of the table.
      for t in 0..cfg.cuckoo.num_tables as usize {
        let mut buf = vec![0u8; cfg.num_items() * cfg.item_bytes() + 8];
        KeywordPirDatabase::pack_table(cfg, &db.table, t, &mut buf);
        assert_eq!(&buf[..cfg.num_items() * cfg.item_bytes()], &db.plain[t][..], "height {h} table {t}");
      }
    }
  }

  #[test]
  fn synthetic_build_then_replace() {
    let cfg = PirConfig::for_height(TEST_HEIGHT_N2).unwrap();
    let n = cfg.leaves();
    let mut db = KeywordPirDatabase::build(cfg, (0..10).map(slot), Some(7), 10..n).unwrap();
    assert_eq!(db.len(), n as usize);
    assert_eq!(db.synthetic_count(), (n - 10) as usize);
    assert!(db.is_synthetic(10) && !db.is_synthetic(9));
    let s = crate::synthetic::slot(7, 20);
    assert_eq!(db.remove_leaf(20), Some(s));
    db.insert(slot(20)).unwrap();
    assert_eq!(db.get(&slot(20).digest), Some(slot(20)));
    for t in 0..cfg.cuckoo.num_tables as usize {
      let mut buf = vec![0u8; cfg.num_items() * cfg.item_bytes() + 8];
      KeywordPirDatabase::pack_table(cfg, &db.table, t, &mut buf);
      assert_eq!(&buf[..cfg.num_items() * cfg.item_bytes()], &db.plain[t][..], "table {t}");
    }
  }
}
