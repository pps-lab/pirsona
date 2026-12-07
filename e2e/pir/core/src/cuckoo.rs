//! Cuckoo hash table keyed by the SHA-256 digest of a credential id.
//!
//! Hashing is SipHash-1-3 with fixed keys, so a wasm32 client and an x86_64 server land on the
//! same buckets (the prototype used FxHasher, whose output depends on the pointer width).
//! Slots are inline and fixed-size: no heap allocation per entry.

use crate::config::{CuckooParams, KEY_BYTES};
use crate::error::PirError;
use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use sha2::{Digest as _, Sha256};
use siphasher::sip::SipHasher13;
use std::hash::Hasher;

pub type Digest = [u8; 32];
/// x coordinate followed by one byte whose low bit is the parity of y.
pub type CompressedKey = [u8; KEY_BYTES];

const SIP_K0: u64 = 0x5665_7265_6e61_5049; // "PirsonaPI"
const SIP_K1_BASE: u64 = 0x5200_0000_0000_0000;
const FINGERPRINT_TABLE: u32 = u32::MAX;

/// The keyword: a fixed-size digest of the raw credential id bytes.
pub fn digest(credential_id: &[u8]) -> Digest {
  Sha256::digest(credential_id).into()
}

/// Bucket of `digest` in `table`, in `0..bound` (`bound` a power of two).
pub fn cuckoo_hash(table: u32, digest: &Digest, bound: u32) -> u32 {
  debug_assert!(bound.is_power_of_two());
  let mut h = SipHasher13::new_with_keys(SIP_K0, SIP_K1_BASE | table as u64);
  h.write(digest);
  (h.finish() & (bound as u64 - 1)) as u32
}

/// The bits of the digest stored beside an entry so a client can pick out its own.
pub fn fingerprint(digest: &Digest, bits: u8) -> u32 {
  cuckoo_hash(FINGERPRINT_TABLE, digest, 1u32 << bits)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
  pub digest: Digest,
  pub leaf: u32,
  pub key: CompressedKey,
}

/// One changed table position; `value == None` means the position is now empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableUpdate {
  pub table: u8,
  pub bucket: u32,
  pub idx: u16,
  pub value: Option<Slot>,
}

pub struct CuckooTable {
  params: CuckooParams,
  slots: Vec<Option<Slot>>,
  bucket_len: Vec<u16>,
  stash: Vec<Slot>,
  rng: SmallRng,
}

impl CuckooTable {
  pub fn new(params: CuckooParams) -> Self {
    let buckets = params.num_tables as usize * params.table_size as usize;
    CuckooTable {
      params,
      slots: vec![None; params.slots()],
      bucket_len: vec![0; buckets],
      stash: Vec::with_capacity(params.stash_size as usize),
      rng: SmallRng::seed_from_u64(0x6375_636b_6f6f),
    }
  }

  pub fn params(&self) -> &CuckooParams {
    &self.params
  }

  #[inline]
  fn bucket_no(&self, table: usize, bucket: u32) -> usize {
    table * self.params.table_size as usize + bucket as usize
  }

  #[inline]
  fn slot_no(&self, table: usize, bucket: u32, idx: usize) -> usize {
    self.bucket_no(table, bucket) * self.params.bucket_size as usize + idx
  }

  pub fn slot(&self, table: usize, bucket: u32, idx: usize) -> Option<&Slot> {
    self.slots[self.slot_no(table, bucket, idx)].as_ref()
  }

  pub fn stash(&self) -> &[Slot] {
    &self.stash
  }

  pub fn len(&self) -> usize {
    self.bucket_len.iter().map(|&l| l as usize).sum::<usize>() + self.stash.len()
  }

  pub fn is_empty(&self) -> bool {
    self.len() == 0
  }

  pub fn get(&self, digest: &Digest) -> Option<Slot> {
    for table in 0..self.params.num_tables as usize {
      let bucket = cuckoo_hash(table as u32, digest, self.params.table_size);
      let len = self.bucket_len[self.bucket_no(table, bucket)] as usize;
      let start = self.slot_no(table, bucket, 0);
      for s in &self.slots[start..start + len] {
        if let Some(s) = s
          && &s.digest == digest
        {
          return Some(*s);
        }
      }
    }
    self.stash.iter().find(|s| &s.digest == digest).copied()
  }

  /// Inserts a slot, evicting along a random walk when every candidate bucket is full. The
  /// caller must make sure the digest is not already present. Returns the table positions that
  /// changed, in order.
  pub fn insert(&mut self, mut slot: Slot) -> Result<Vec<TableUpdate>, PirError> {
    let mut updates = Vec::new();
    let tables = self.params.num_tables as usize;
    let bucket_size = self.params.bucket_size as usize;
    for _ in 0..self.params.max_attempts {
      for table in 0..tables {
        let bucket = cuckoo_hash(table as u32, &slot.digest, self.params.table_size);
        let b = self.bucket_no(table, bucket);
        let len = self.bucket_len[b] as usize;
        if len < bucket_size {
          let n = self.slot_no(table, bucket, len);
          self.slots[n] = Some(slot);
          self.bucket_len[b] = (len + 1) as u16;
          updates.push(TableUpdate { table: table as u8, bucket, idx: len as u16, value: Some(slot) });
          return Ok(updates);
        }
      }
      // Every bucket is full: swap with a random occupant and keep walking.
      let table = self.rng.gen_range(0..tables);
      let bucket = cuckoo_hash(table as u32, &slot.digest, self.params.table_size);
      let idx = self.rng.gen_range(0..bucket_size);
      let n = self.slot_no(table, bucket, idx);
      let evicted = self.slots[n].replace(slot).expect("full bucket has no empty slot");
      updates.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: Some(slot) });
      slot = evicted;
    }
    if self.stash.len() >= self.params.stash_size as usize {
      // Undo nothing: the walk left the table consistent, only `slot` has no home.
      return Err(PirError::CuckooFull);
    }
    self.stash.push(slot);
    Ok(updates)
  }

  /// Removes a digest. Returns the changed positions (the moved last entry and the cleared
  /// tail) and the removed slot, if it was present.
  pub fn remove(&mut self, digest: &Digest) -> (Vec<TableUpdate>, Option<Slot>) {
    for table in 0..self.params.num_tables as usize {
      let bucket = cuckoo_hash(table as u32, digest, self.params.table_size);
      let b = self.bucket_no(table, bucket);
      let len = self.bucket_len[b] as usize;
      let start = self.slot_no(table, bucket, 0);
      for idx in 0..len {
        if self.slots[start + idx].as_ref().map(|s| &s.digest) == Some(digest) {
          let removed = self.slots[start + idx].take();
          let last = len - 1;
          let mut updates = Vec::with_capacity(2);
          if idx != last {
            let moved = self.slots[start + last].take();
            self.slots[start + idx] = moved;
            updates.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: moved });
          }
          updates.push(TableUpdate { table: table as u8, bucket, idx: last as u16, value: None });
          self.bucket_len[b] = last as u16;
          return (updates, removed);
        }
      }
    }
    if let Some(pos) = self.stash.iter().position(|s| &s.digest == digest) {
      return (Vec::new(), Some(self.stash.swap_remove(pos)));
    }
    (Vec::new(), None)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::{PirConfig, TEST_HEIGHT};

  fn slot(i: u32) -> Slot {
    let mut key = [0u8; KEY_BYTES];
    key[0] = i as u8;
    key[32] = (i & 1) as u8;
    Slot { digest: digest(&i.to_le_bytes()), leaf: i, key }
  }

  #[test]
  fn hash_is_stable() {
    // Pinned so a change on either side (server or wasm client) is caught by the tests.
    let d = digest(b"credential-id");
    assert_eq!(hex::encode(d), "e5bbb66a41a1cbb92899bbf023b55ce54d0b38f890235442efc0c336f404823c");
    assert_eq!(cuckoo_hash(0, &d, 1 << 11), 1814);
    assert_eq!(cuckoo_hash(1, &d, 1 << 11), 263);
    assert_eq!(cuckoo_hash(10, &d, 1 << 11), 1261);
    assert_eq!(fingerprint(&d, 20), 231_516);
  }

  #[test]
  fn insert_get_remove() {
    let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
    let mut t = CuckooTable::new(cfg.cuckoo);
    let n = cfg.leaves();
    for i in 0..n {
      t.insert(slot(i)).unwrap();
    }
    assert_eq!(t.len(), n as usize);
    for i in 0..n {
      assert_eq!(t.get(&slot(i).digest), Some(slot(i)));
    }
    assert_eq!(t.get(&digest(b"nope")), None);
    // Remove half and re-check.
    for i in (0..n).step_by(2) {
      let (updates, removed) = t.remove(&slot(i).digest);
      assert_eq!(removed, Some(slot(i)));
      assert!(!updates.is_empty() || t.stash().iter().all(|s| s.leaf != i));
    }
    for i in 0..n {
      assert_eq!(t.get(&slot(i).digest).is_some(), i % 2 == 1);
    }
    assert_eq!(t.remove(&slot(0).digest).1, None);
    // Every slot below bucket_len is Some, every slot at or above is None.
    for table in 0..cfg.cuckoo.num_tables as usize {
      for bucket in 0..cfg.cuckoo.table_size {
        let len = t.bucket_len[t.bucket_no(table, bucket)] as usize;
        for idx in 0..cfg.cuckoo.bucket_size as usize {
          assert_eq!(t.slot(table, bucket, idx).is_some(), idx < len);
        }
      }
    }
  }

  #[test]
  fn full_table_is_an_error() {
    let params = CuckooParams { height: 4, num_tables: 2, table_size: 2, bucket_size: 2, stash_size: 1, max_attempts: 5, fingerprint_bits: 8 };
    let mut t = CuckooTable::new(params);
    let mut failures = 0;
    for i in 0..40 {
      if matches!(t.insert(slot(i)), Err(PirError::CuckooFull)) {
        failures += 1;
      }
    }
    assert!(failures > 0);
    assert!(t.len() <= params.slots() + params.stash_size as usize);
  }
}
