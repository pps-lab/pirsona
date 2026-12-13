//! Cuckoo hash table keyed by the SHA-256 digest of a credential id.
//!
//! Hashing is SipHash-1-3 with fixed keys, so a wasm32 client and an x86_64 server land on the
//! same buckets (the prototype used FxHasher, whose output depends on the pointer width).
//! Each bucket stores its slots directly. A compact leaf-to-position index supports
//! duplicate checks and removal by leaf without storing credentials a second time.
//!
//! Building a table from many entries, and rehashing one into another shape, places the entries
//! in parallel (`place_slots`): every entry claims a position in the first of its buckets
//! with room, through an atomic counter per bucket, and the few that find all their buckets full
//! are inserted one by one afterwards, with evictions. Where an entry lands then depends on the
//! order the threads ran in; lookups do not.

use crate::config::{CuckooParams, KEY_BYTES};
use crate::error::PirError;
use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use sha2::{Digest as _, Sha256};
use siphasher::sip::SipHasher13;
use std::hash::Hasher;
#[cfg(feature = "server")]
use rayon::prelude::*;
#[cfg(feature = "server")]
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};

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

// Positions below slots.len() refer to buckets; later positions refer to the stash.
const EMPTY: u32 = u32::MAX;
#[cfg(feature = "server")]
const RESERVED: u32 = u32::MAX - 1;

/// Exclusive writes to positions reserved by bucket counters during parallel construction.
#[cfg(feature = "server")]
struct SlotWriter(*mut Option<Slot>);
#[cfg(feature = "server")]
// SAFETY: workers only use write after reserving distinct positions. The owning Vec remains
// exclusively borrowed throughout placement, and the parallel iterator joins before reads.
unsafe impl Sync for SlotWriter {}
#[cfg(feature = "server")]
impl SlotWriter {
  unsafe fn write(&self, index: usize, slot: Slot) {
    // SAFETY: the caller owns this position, and no reader accesses slots until Rayon joins.
    unsafe { self.0.add(index).write(Some(slot)); }
  }
}

/// The slice as atomics, for the parallel placement.
#[cfg(feature = "server")]
fn atomic_u32s(v: &mut [u32]) -> &[AtomicU32] {
  // SAFETY: AtomicU32 has the size, alignment and bit validity of u32, and the exclusive borrow
  // of `v` lasts as long as the shared view, so nothing else reads or writes it meanwhile.
  unsafe { &*(v as *mut [u32] as *const [AtomicU32]) }
}

#[cfg(feature = "server")]
fn atomic_u16s(v: &mut [u16]) -> &[AtomicU16] {
  // SAFETY: as for `atomic_u32s`.
  unsafe { &*(v as *mut [u16] as *const [AtomicU16]) }
}

pub struct CuckooTable {
  params: CuckooParams,
  slots: Vec<Option<Slot>>,
  bucket_len: Vec<u16>,
  stash: Vec<Slot>,
  rng: SmallRng,
  /// Bucket/stash position by leaf index; EMPTY for an unoccupied leaf.
  positions: Vec<u32>,
}

impl CuckooTable {
  pub fn new(params: CuckooParams) -> Self {
    let buckets = params.num_tables as usize * params.table_size as usize;
    assert!(params.slots() + (params.stash_size as usize) < (u32::MAX - 1) as usize);
    CuckooTable {
      params,
      slots: vec![None; params.slots()],
      bucket_len: vec![0; buckets],
      stash: Vec::with_capacity(params.stash_size as usize),
      rng: SmallRng::seed_from_u64(0x6375_636b_6f6f),
      positions: vec![EMPTY; 1usize << params.height],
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

  pub fn slot(&self, table: usize, bucket: u32, idx: usize) -> Option<Slot> {
    self.slots[self.slot_no(table, bucket, idx)]
  }

  pub fn get_leaf(&self, leaf: u32) -> Option<Slot> {
    let position = *self.positions.get(leaf as usize)?;
    if position == EMPTY { return None; }
    let n = position as usize;
    if n < self.slots.len() { self.slots[n] } else { self.stash.get(n - self.slots.len()).copied() }
  }

  pub fn entries(&self) -> impl Iterator<Item = &Slot> {
    self.slots.iter().flatten().chain(self.stash.iter())
  }

  pub fn stash(&self) -> Vec<Slot> {
    self.stash.clone()
  }

  pub fn stash_len(&self) -> usize {
    self.stash.len()
  }

  pub fn len(&self) -> usize {
    self.bucket_len.iter().map(|&l| l as usize).sum::<usize>() + self.stash.len()
  }

  pub fn is_empty(&self) -> bool {
    self.len() == 0
  }

  /// Whether leaf `leaf` has an entry.
  pub fn contains_leaf(&self, leaf: u32) -> bool {
    self.positions.get(leaf as usize).is_some_and(|&position| position != EMPTY)
  }

  /// Builds a table from slots with distinct leaf indices. Server builds validate and place
  /// the slots in parallel; collecting an arbitrary input iterator is the only serial input pass.
  pub fn build(params: CuckooParams, slots: impl IntoIterator<Item = Slot>) -> Result<Self, PirError> {
    let mut out = Self::new(params);
    let slots: Vec<Slot> = slots.into_iter().collect();
    out.place_slots(slots)?;
    Ok(out)
  }

  /// Rehashes slots directly from the old buckets and stash. The original table stays intact,
  /// including on failure, and there is no credential map to clone.
  pub fn rehashed(&self, params: CuckooParams) -> Result<Self, PirError> {
    let mut out = Self::new(params);
    #[cfg(feature = "server")]
    out.place_slots(self.slots.par_iter().filter_map(|&s| s).chain(self.stash.par_iter().copied()))?;
    #[cfg(not(feature = "server"))]
    out.place_slots(self.slots.iter().flatten().copied().chain(self.stash.iter().copied()))?;
    Ok(out)
  }

  /// Each worker claims a leaf and bucket position before writing a complete slot. Only the
  /// entries whose candidate buckets are all full need the sequential eviction pass.
  #[cfg(feature = "server")]
  fn place_slots(&mut self, input: impl IntoParallelIterator<Item = Slot>) -> Result<(), PirError> {
    let params = self.params;
    let (table_size, bucket_size) = (params.table_size, params.bucket_size);
    // The slot vector remains exclusive to this build. Atomic counters assign disjoint writes;
    // neither slots nor the leaf positions are read non-atomically until all workers join.
    let writer = SlotWriter(self.slots.as_mut_ptr());
    let lens = atomic_u16s(&mut self.bucket_len);
    let positions = atomic_u32s(&mut self.positions);
    let place = |slot: Slot| -> Result<Option<Slot>, PirError> {
      let position = positions.get(slot.leaf as usize).ok_or(PirError::IndexOutOfRange(slot.leaf))?;
      if position.compare_exchange(EMPTY, RESERVED, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return Err(PirError::State("leaf already has a keyword entry"));
      }
      for table in 0..params.num_tables as usize {
        let b = table * table_size as usize + cuckoo_hash(table as u32, &slot.digest, table_size) as usize;
        let mut len = lens[b].load(Ordering::Relaxed);
        while len < bucket_size {
          match lens[b].compare_exchange_weak(len, len + 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
              let index = b * bucket_size as usize + len as usize;
              // SAFETY: this worker alone won the reservation for index. No reads occur
              // before the parallel iterator completes, even if another worker returns Err.
              unsafe { writer.write(index, slot); }
              position.store(index as u32, Ordering::Relaxed);
              return Ok(None);
            }
            Err(now) => len = now,
          }
        }
      }
      Ok(Some(slot))
    };
    let mut left = input.into_par_iter().map(place).try_fold(Vec::new, |mut left, result| {
      if let Some(slot) = result? { left.push(slot); }
      Ok::<_, PirError>(left)
    }).try_reduce(Vec::new, |mut a, mut b| { a.append(&mut b); Ok(a) })?;
    left.sort_unstable_by_key(|s| s.leaf);
    for slot in left {
      self.insert_slot(slot, None)?;
    }
    Ok(())
  }

  #[cfg(not(feature = "server"))]
  fn place_slots(&mut self, input: impl IntoIterator<Item = Slot>) -> Result<(), PirError> {
    for slot in input {
      self.insert(slot)?;
    }
    Ok(())
  }

  fn find(&self, digest: &Digest) -> Option<(usize, u32, usize)> {
    for table in 0..self.params.num_tables as usize {
      let bucket = cuckoo_hash(table as u32, digest, self.params.table_size);
      let len = self.bucket_len[self.bucket_no(table, bucket)] as usize;
      let start = self.slot_no(table, bucket, 0);
      for (idx, slot) in self.slots[start..start + len].iter().enumerate() {
        if &slot.as_ref().expect("occupied bucket position").digest == digest {
          return Some((table, bucket, idx));
        }
      }
    }
    None
  }

  pub fn get(&self, digest: &Digest) -> Option<Slot> {
    if let Some((t, b, i)) = self.find(digest) {
      return self.slot(t, b, i);
    }
    self.stash.iter().find(|s| &s.digest == digest).copied()
  }

  /// Inserts an entry. Its digest must not be present and its leaf must be empty.
  /// On CuckooFull, all bucket positions and leaf locations are restored.
  pub fn insert(&mut self, slot: Slot) -> Result<Vec<TableUpdate>, PirError> {
    if slot.leaf as usize >= self.positions.len() {
      return Err(PirError::IndexOutOfRange(slot.leaf));
    }
    if self.contains_leaf(slot.leaf) {
      return Err(PirError::State("leaf already has a keyword entry"));
    }
    let mut updates = Vec::new();
    self.insert_slot(slot, Some(&mut updates))?;
    Ok(updates)
  }

  fn insert_slot(&mut self, mut slot: Slot, mut updates: Option<&mut Vec<TableUpdate>>) -> Result<(), PirError> {
    let incoming_leaf = slot.leaf;
    let tables = self.params.num_tables as usize;
    let bucket_size = self.params.bucket_size as usize;
    let mut swaps: Vec<(usize, Slot)> = Vec::new();
    for _ in 0..self.params.max_attempts {
      for table in 0..tables {
        let bucket = cuckoo_hash(table as u32, &slot.digest, self.params.table_size);
        let b = self.bucket_no(table, bucket);
        let len = self.bucket_len[b] as usize;
        if len < bucket_size {
          let n = self.slot_no(table, bucket, len);
          self.slots[n] = Some(slot);
          self.positions[slot.leaf as usize] = n as u32;
          self.bucket_len[b] = (len + 1) as u16;
          if let Some(u) = updates.as_deref_mut() {
            u.push(TableUpdate { table: table as u8, bucket, idx: len as u16, value: Some(slot) });
          }
          return Ok(());
        }
      }
      let table = self.rng.gen_range(0..tables);
      let bucket = cuckoo_hash(table as u32, &slot.digest, self.params.table_size);
      let idx = self.rng.gen_range(0..bucket_size);
      let n = self.slot_no(table, bucket, idx);
      let evicted = self.slots[n].replace(slot).expect("full bucket position");
      self.positions[slot.leaf as usize] = n as u32;
      swaps.push((n, evicted));
      if let Some(u) = updates.as_deref_mut() {
        u.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: Some(slot) });
      }
      slot = evicted;
    }
    if self.stash.len() < self.params.stash_size as usize {
      self.positions[slot.leaf as usize] = (self.slots.len() + self.stash.len()) as u32;
      self.stash.push(slot);
      return Ok(());
    }
    for (n, prev) in swaps.into_iter().rev() {
      self.slots[n] = Some(prev);
      self.positions[prev.leaf as usize] = n as u32;
    }
    self.positions[incoming_leaf as usize] = EMPTY;
    if let Some(u) = updates { u.clear(); }
    Err(PirError::CuckooFull)
  }

  pub fn remove(&mut self, digest: &Digest) -> (Vec<TableUpdate>, Option<Slot>) {
    if let Some((table, bucket, idx)) = self.find(digest) {
      return self.remove_at(table, bucket, idx);
    }
    if let Some(pos) = self.stash.iter().position(|s| &s.digest == digest) {
      return (Vec::new(), Some(self.remove_stash(pos)));
    }
    (Vec::new(), None)
  }

  fn remove_at(&mut self, table: usize, bucket: u32, idx: usize) -> (Vec<TableUpdate>, Option<Slot>) {
    let b = self.bucket_no(table, bucket);
    let start = self.slot_no(table, bucket, 0);
    let removed = self.slots[start + idx].take().expect("occupied bucket position");
    let last = self.bucket_len[b] as usize - 1;
    let mut updates = Vec::with_capacity(2);
    if idx != last {
      let moved = self.slots[start + last].take().expect("occupied bucket tail");
      self.slots[start + idx] = Some(moved);
      self.positions[moved.leaf as usize] = (start + idx) as u32;
      updates.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: Some(moved) });
    }
    updates.push(TableUpdate { table: table as u8, bucket, idx: last as u16, value: None });
    self.bucket_len[b] = last as u16;
    self.positions[removed.leaf as usize] = EMPTY;
    (updates, Some(removed))
  }

  fn remove_stash(&mut self, pos: usize) -> Slot {
    let removed = self.stash.swap_remove(pos);
    self.positions[removed.leaf as usize] = EMPTY;
    if let Some(moved) = self.stash.get(pos) {
      self.positions[moved.leaf as usize] = (self.slots.len() + pos) as u32;
    }
    removed
  }

  /// Removes a leaf directly through its bucket/stash position.
  pub fn remove_leaf(&mut self, leaf: u32) -> (Vec<TableUpdate>, Option<Slot>) {
    let Some(&position) = self.positions.get(leaf as usize).filter(|&&p| p != EMPTY) else {
      return (Vec::new(), None);
    };
    let n = position as usize;
    if n >= self.slots.len() {
      return (Vec::new(), Some(self.remove_stash(n - self.slots.len())));
    }
    let b = n / self.params.bucket_size as usize;
    self.remove_at(b / self.params.table_size as usize, (b % self.params.table_size as usize) as u32, n % self.params.bucket_size as usize)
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

  /// Every position below a bucket's length holds an entry, every one above is empty, and the
  /// lengths add up to the entries outside the stash.
  fn assert_consistent(t: &CuckooTable) {
    let p = t.params;
    for table in 0..p.num_tables as usize {
      for bucket in 0..p.table_size {
        let len = t.bucket_len[t.bucket_no(table, bucket)] as usize;
        assert!(len <= p.bucket_size as usize);
        for idx in 0..p.bucket_size as usize {
          assert_eq!(t.slots[t.slot_no(table, bucket, idx)].is_some(), idx < len);
        }
      }
    }
    let mut leaves: Vec<u32> = t.slots.iter().flatten().chain(t.stash.iter()).map(|s| s.leaf).collect();
    assert_eq!(leaves.len(), t.len());
    leaves.sort_unstable();
    leaves.dedup();
    assert_eq!(leaves.len(), t.len(), "an entry is stored twice");
    for (position, slot) in t.slots.iter().enumerate() {
      if let Some(slot) = slot {
        assert_eq!(t.positions[slot.leaf as usize], position as u32);
        let b = position / p.bucket_size as usize;
        let table = b / p.table_size as usize;
        assert_eq!(cuckoo_hash(table as u32, &slot.digest, p.table_size), (b % p.table_size as usize) as u32);
      }
    }
    for (i, slot) in t.stash.iter().enumerate() {
      assert_eq!(t.positions[slot.leaf as usize] as usize, t.slots.len() + i);
    }
    assert_eq!(t.positions.iter().filter(|&&p| p != EMPTY).count(), t.len());
  }

  #[test]
  fn parallel_build_and_rehash_keep_every_entry() {
    // A full table of credential entries, built in parallel, then rehashed into its own
    // shape and, where the next height has parameters, into that one: every entry is found each
    // time.
    for h in [TEST_HEIGHT, crate::config::TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let n = cfg.leaves();
      let built = CuckooTable::build(cfg.cuckoo, (0..n).map(slot)).unwrap();
      let again = built.rehashed(cfg.cuckoo).unwrap();
      let grown = PirConfig::for_height(h + 1).ok().map(|next| built.rehashed(next.cuckoo).unwrap());
      assert_eq!(grown.is_some(), h == TEST_HEIGHT);
      for t in [Some(&built), Some(&again), grown.as_ref()].into_iter().flatten() {
        assert_eq!(t.len(), n as usize);
        assert_consistent(t);
        for i in 0..300 {
          assert_eq!(t.get(&slot(i).digest), Some(slot(i)));
        }
        for leaf in (300..n).step_by(7) {
          let s = slot(leaf);
          assert_eq!(t.get(&s.digest), Some(s));
        }
      }
      // Inserting and removing still work on a table placed in parallel.
      let mut t = built;
      let (_, removed) = t.remove_leaf(n - 1);
      assert_eq!(removed, Some(slot(n - 1)));
      t.insert(slot(n - 1)).unwrap();
      assert_eq!(t.get(&slot(n - 1).digest), Some(slot(n - 1)));
      assert_consistent(&t);
    }
  }

  #[test]
  fn build_rejects_bad_input_and_too_many_entries() {
    let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
    let n = cfg.leaves();
    let mut empty = CuckooTable::new(cfg.cuckoo);
    assert!(matches!(empty.insert(slot(n)), Err(PirError::IndexOutOfRange(_))));
    assert_consistent(&empty);
    assert!(matches!(CuckooTable::build(cfg.cuckoo, [slot(1), slot(1)]), Err(PirError::State(_))));
    assert!(matches!(CuckooTable::build(cfg.cuckoo, [slot(n)]), Err(PirError::IndexOutOfRange(_))));
    // A table too small for its entries: the parallel pass fills it, the rest finds no place.
    let params = CuckooParams { height: 6, num_tables: 2, table_size: 2, bucket_size: 2, stash_size: 1, max_attempts: 5, fingerprint_bits: 8 };
    assert!(matches!(CuckooTable::build(params, (0..40).map(slot)), Err(PirError::CuckooFull)));
    let small = CuckooTable::build(params, (0..6).map(slot)).unwrap();
    assert_eq!(small.len(), 6);
    assert_consistent(&small);
    let cramped = CuckooParams { table_size: 1, bucket_size: 1, stash_size: 0, ..params };
    assert!(matches!(small.rehashed(cramped), Err(PirError::CuckooFull)));
    assert_consistent(&small);
    for i in 0..6 { assert_eq!(small.get(&slot(i).digest), Some(slot(i))); }
    // Rehashing into a shape too low for a leaf is refused.
    let higher = PirConfig::for_height(TEST_HEIGHT + 1).unwrap().cuckoo;
    let big = CuckooTable::build(higher, [slot(n)]).unwrap();
    assert!(matches!(big.rehashed(cfg.cuckoo), Err(PirError::IndexOutOfRange(_))));
  }

  #[test]
  fn full_table_is_an_error() {
    let params = CuckooParams { height: 6, num_tables: 2, table_size: 2, bucket_size: 2, stash_size: 1, max_attempts: 5, fingerprint_bits: 8 };
    let mut t = CuckooTable::new(params);
    let mut failures = 0;
    for i in 0..40 {
      let before = (t.slots.clone(), t.stash.clone(), t.positions.clone(), t.bucket_len.clone());
      if matches!(t.insert(slot(i)), Err(PirError::CuckooFull)) {
        failures += 1;
        assert_eq!((&t.slots, &t.stash, &t.positions, &t.bucket_len), (&before.0, &before.1, &before.2, &before.3));
      }
      assert_consistent(&t);
    }
    assert!(failures > 0);
    assert!(t.len() <= params.slots() + params.stash_size as usize);
    // A failed insert loses nothing that was stored: every successful insert is still there.
    assert_eq!(t.len(), 40 - failures);
    let stored = (0..40).filter(|&i| t.get(&slot(i).digest) == Some(slot(i))).count();
    assert_eq!(stored, 40 - failures);
    let leaves: Vec<_> = t.slots.iter().flatten().chain(t.stash.iter()).map(|s| s.leaf).collect();
    for leaf in leaves {
      assert_eq!(t.remove_leaf(leaf).1, Some(slot(leaf)));
      assert!(!t.contains_leaf(leaf));
      assert_consistent(&t);
    }
    assert!(t.is_empty());
  }
}
