//! Cuckoo hash table keyed by the SHA-256 digest of a credential id.
//!
//! Hashing is SipHash-1-3 with fixed keys, so a wasm32 client and an x86_64 server land on the
//! same buckets (the prototype used FxHasher, whose output depends on the pointer width).
//! A table position holds a `u32` handle, the entry's leaf index (each leaf has at most one
//! entry); the entry itself lives in a map for real credentials, or is recomputed from the leaf
//! index for synthetic benchmark fills (`crate::synthetic`), which then cost one bit per leaf
//! instead of a 76-byte slot (23 GB at height 28).
//!
//! Building a table from many entries, and rehashing one into another shape, places the entries
//! in parallel (`place_registered`): every entry claims a position in the first of its buckets
//! with room, through an atomic counter per bucket, and the few that find all their buckets full
//! are inserted one by one afterwards, with evictions. Where an entry lands then depends on the
//! order the threads ran in; lookups do not.

use crate::config::{CuckooParams, KEY_BYTES};
use crate::error::PirError;
use crate::synthetic;
use std::collections::HashMap;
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

const EMPTY: u32 = u32::MAX;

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

/// The leaves whose bit is set in word `w` of a synthetic bitmap.
fn leaves_of_word(w: usize, word: u64) -> impl Iterator<Item = u32> {
  let mut bits = word;
  std::iter::from_fn(move || {
    (bits != 0).then(|| {
      let leaf = (w * 64) as u32 + bits.trailing_zeros();
      bits &= bits - 1;
      leaf
    })
  })
}

struct Synthetic {
  seed: u64,
  bits: Vec<u64>,
  count: usize,
}

impl Synthetic {
  #[inline]
  fn has(&self, leaf: u32) -> bool {
    (self.bits[leaf as usize / 64] >> (leaf % 64)) & 1 == 1
  }
  fn set(&mut self, leaf: u32, on: bool) {
    let w = &mut self.bits[leaf as usize / 64];
    let m = 1u64 << (leaf % 64);
    if on && *w & m == 0 {
      *w |= m;
      self.count += 1;
    } else if !on && *w & m != 0 {
      *w &= !m;
      self.count -= 1;
    }
  }
}

pub struct CuckooTable {
  params: CuckooParams,
  /// Leaf index of the entry at each position, `EMPTY` if none.
  slots: Vec<u32>,
  bucket_len: Vec<u16>,
  stash: Vec<u32>,
  rng: SmallRng,
  /// Real entries by leaf index.
  real: HashMap<u32, Slot>,
  synthetic: Option<Synthetic>,
}

impl CuckooTable {
  pub fn new(params: CuckooParams) -> Self {
    let buckets = params.num_tables as usize * params.table_size as usize;
    CuckooTable {
      params,
      slots: vec![EMPTY; params.slots()],
      bucket_len: vec![0; buckets],
      stash: Vec::with_capacity(params.stash_size as usize),
      rng: SmallRng::seed_from_u64(0x6375_636b_6f6f),
      real: HashMap::new(),
      synthetic: None,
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

  #[inline]
  fn is_synthetic_handle(&self, h: u32) -> bool {
    self.synthetic.as_ref().is_some_and(|s| s.has(h))
  }

  /// The entry behind a handle.
  fn resolve(&self, h: u32) -> Slot {
    match &self.synthetic {
      Some(s) if s.has(h) => synthetic::slot(s.seed, h),
      _ => self.real[&h],
    }
  }

  fn digest_of(&self, h: u32) -> Digest {
    match &self.synthetic {
      Some(s) if s.has(h) => synthetic::digest(s.seed, h),
      _ => self.real[&h].digest,
    }
  }

  pub fn slot(&self, table: usize, bucket: u32, idx: usize) -> Option<Slot> {
    let h = self.slots[self.slot_no(table, bucket, idx)];
    (h != EMPTY).then(|| self.resolve(h))
  }

  pub fn stash(&self) -> Vec<Slot> {
    self.stash.iter().map(|&h| self.resolve(h)).collect()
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

  /// Whether leaf `leaf` has an entry (real or synthetic).
  pub fn contains_leaf(&self, leaf: u32) -> bool {
    self.real.contains_key(&leaf) || self.is_synthetic_handle(leaf)
  }

  /// Whether leaf `leaf` holds a synthetic entry.
  pub fn is_synthetic(&self, leaf: u32) -> bool {
    self.is_synthetic_handle(leaf)
  }

  pub fn synthetic_count(&self) -> usize {
    self.synthetic.as_ref().map_or(0, |s| s.count)
  }

  pub fn synthetic_seed(&self) -> Option<u64> {
    self.synthetic.as_ref().map(|s| s.seed)
  }

  /// Turns on synthetic entries derived from `seed` (no entries yet).
  pub fn enable_synthetic(&mut self, seed: u64) {
    let words = (1usize << self.params.height).div_ceil(64);
    self.synthetic = Some(Synthetic { seed, bits: vec![0; words], count: 0 });
  }

  /// A table holding `slots` (distinct digests and leaves) and, with `synthetic_seed`, the
  /// synthetic entries of `synthetic_leaves` (leaves without a real slot), placed in parallel.
  pub fn build(
    params: CuckooParams,
    slots: impl IntoIterator<Item = Slot>,
    synthetic_seed: Option<u64>,
    synthetic_leaves: impl IntoIterator<Item = u32>,
  ) -> Result<CuckooTable, PirError> {
    let mut out = CuckooTable::new(params);
    for s in slots {
      if s.leaf >> params.height != 0 {
        return Err(PirError::IndexOutOfRange(s.leaf));
      }
      if out.real.insert(s.leaf, s).is_some() {
        return Err(PirError::State("leaf already has a keyword entry"));
      }
    }
    if let Some(seed) = synthetic_seed {
      out.enable_synthetic(seed);
      for leaf in synthetic_leaves {
        if leaf >> params.height != 0 {
          return Err(PirError::IndexOutOfRange(leaf));
        }
        if out.contains_leaf(leaf) {
          return Err(PirError::State("leaf already has a keyword entry"));
        }
        out.synthetic.as_mut().unwrap().set(leaf, true);
      }
    }
    out.place_registered()?;
    Ok(out)
  }

  /// The same entries in a table of another shape (rescaling to a new tree height): every
  /// entry, real and synthetic, is hashed into the new table, in parallel.
  pub fn rehashed(&self, params: CuckooParams) -> Result<CuckooTable, PirError> {
    let mut out = CuckooTable::new(params);
    if let Some(&leaf) = self.real.keys().find(|&&leaf| leaf >> params.height != 0) {
      return Err(PirError::IndexOutOfRange(leaf));
    }
    out.real = self.real.clone();
    if let Some(s) = &self.synthetic {
      out.enable_synthetic(s.seed);
      let bits = &mut out.synthetic.as_mut().unwrap().bits;
      if let Some(w) = (bits.len()..s.bits.len()).find(|&w| s.bits[w] != 0) {
        return Err(PirError::IndexOutOfRange((w * 64) as u32 + s.bits[w].trailing_zeros()));
      }
      let words = bits.len().min(s.bits.len());
      bits[..words].copy_from_slice(&s.bits[..words]);
      out.synthetic.as_mut().unwrap().count = s.count;
    }
    out.place_registered()?;
    Ok(out)
  }

  /// Places every registered entry (the real map and the synthetic bitmap) into the table, which
  /// holds none of them yet.
  ///
  /// In parallel, each entry takes a position in the first of its buckets with room: the bucket's
  /// length is an atomic counter, and the entry that moves it from `i` to `i + 1` owns position
  /// `i`. An entry whose buckets are all full is kept back and inserted afterwards, one by one,
  /// with the eviction walk of `insert_handle`.
  #[cfg(feature = "server")]
  fn place_registered(&mut self) -> Result<(), PirError> {
    let CuckooTable { params, slots, bucket_len, real, synthetic, .. } = self;
    let (tables, table_size, bucket_size) = (params.num_tables as usize, params.table_size, params.bucket_size);
    let digest_of = |h: u32| match synthetic.as_ref() {
      Some(s) if s.has(h) => synthetic::digest(s.seed, h),
      _ => real[&h].digest,
    };
    let (slots, lens) = (atomic_u32s(slots), atomic_u16s(bucket_len));
    let place = |h: &u32| {
      let digest = digest_of(*h);
      for table in 0..tables {
        let b = table * table_size as usize + cuckoo_hash(table as u32, &digest, table_size) as usize;
        // Take the bucket's next position, unless the bucket is full.
        let mut len = lens[b].load(Ordering::Relaxed);
        while len < bucket_size {
          match lens[b].compare_exchange_weak(len, len + 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
              slots[b * bucket_size as usize + len as usize].store(*h, Ordering::Relaxed);
              return false;
            }
            Err(now) => len = now,
          }
        }
      }
      true // every bucket full: left for the sequential pass
    };
    let real_leaves: Vec<u32> = real.keys().copied().collect();
    let mut left: Vec<u32> = real_leaves.into_par_iter().filter(place).collect();
    if let Some(s) = synthetic.as_ref() {
      let rest: Vec<u32> = s.bits.par_iter().enumerate().flat_map_iter(|(w, &word)| leaves_of_word(w, word)).filter(place).collect();
      left.extend(rest);
    }
    // In leaf order, so the eviction walks do not depend on how the threads were scheduled.
    left.sort_unstable();
    for h in left {
      self.insert_handle(h, None)?;
    }
    Ok(())
  }

  /// Without rayon (client builds): the same, one entry after the other in leaf order.
  #[cfg(not(feature = "server"))]
  fn place_registered(&mut self) -> Result<(), PirError> {
    let mut leaves: Vec<u32> = self.real.keys().copied().collect();
    leaves.sort_unstable();
    if let Some(s) = &self.synthetic {
      leaves.extend(s.bits.iter().enumerate().flat_map(|(w, &word)| leaves_of_word(w, word)));
    }
    for leaf in leaves {
      self.insert_handle(leaf, None)?;
    }
    Ok(())
  }

  fn find(&self, digest: &Digest) -> Option<(usize, u32, usize)> {
    for table in 0..self.params.num_tables as usize {
      let bucket = cuckoo_hash(table as u32, digest, self.params.table_size);
      let len = self.bucket_len[self.bucket_no(table, bucket)] as usize;
      let start = self.slot_no(table, bucket, 0);
      for (idx, &h) in self.slots[start..start + len].iter().enumerate() {
        if &self.digest_of(h) == digest {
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
    self.stash.iter().map(|&h| self.resolve(h)).find(|s| &s.digest == digest)
  }

  /// Inserts a real entry. Its digest must not be present yet and its leaf must have no entry.
  /// Returns the table positions that changed, in order. On `CuckooFull` the table is left as
  /// it was (the eviction walk is undone).
  pub fn insert(&mut self, slot: Slot) -> Result<Vec<TableUpdate>, PirError> {
    if self.contains_leaf(slot.leaf) {
      return Err(PirError::State("leaf already has a keyword entry"));
    }
    self.real.insert(slot.leaf, slot);
    let mut updates = Vec::new();
    let res = self.insert_handle(slot.leaf, Some(&mut updates));
    if res.is_err() {
      self.real.remove(&slot.leaf);
    }
    res.map(|_| updates)
  }

  /// Inserts the synthetic entry of `leaf` (after `enable_synthetic`). `updates` collects the
  /// changed positions if given (bulk builds pass `None`).
  pub fn insert_synthetic(&mut self, leaf: u32, updates: Option<&mut Vec<TableUpdate>>) -> Result<(), PirError> {
    if self.contains_leaf(leaf) {
      return Err(PirError::State("leaf already has a keyword entry"));
    }
    self.synthetic.as_mut().ok_or(PirError::State("synthetic entries are not enabled"))?.set(leaf, true);
    let res = self.insert_handle(leaf, updates);
    if res.is_err() {
      self.synthetic.as_mut().unwrap().set(leaf, false);
    }
    res
  }

  /// Places a handle, evicting along a random walk when every candidate bucket is full.
  fn insert_handle(&mut self, handle: u32, mut updates: Option<&mut Vec<TableUpdate>>) -> Result<(), PirError> {
    let tables = self.params.num_tables as usize;
    let bucket_size = self.params.bucket_size as usize;
    let mut h = handle;
    let mut digest = self.digest_of(h);
    // (position, previous handle) of every swap, to undo a failed walk.
    let mut swaps: Vec<(usize, u32)> = Vec::new();
    for _ in 0..self.params.max_attempts {
      for table in 0..tables {
        let bucket = cuckoo_hash(table as u32, &digest, self.params.table_size);
        let b = self.bucket_no(table, bucket);
        let len = self.bucket_len[b] as usize;
        if len < bucket_size {
          let n = self.slot_no(table, bucket, len);
          self.slots[n] = h;
          self.bucket_len[b] = (len + 1) as u16;
          if let Some(u) = updates.as_deref_mut() {
            u.push(TableUpdate { table: table as u8, bucket, idx: len as u16, value: Some(self.resolve(h)) });
          }
          return Ok(());
        }
      }
      // Every bucket is full: swap with a random occupant and keep walking.
      let table = self.rng.gen_range(0..tables);
      let bucket = cuckoo_hash(table as u32, &digest, self.params.table_size);
      let idx = self.rng.gen_range(0..bucket_size);
      let n = self.slot_no(table, bucket, idx);
      let evicted = std::mem::replace(&mut self.slots[n], h);
      debug_assert_ne!(evicted, EMPTY, "full bucket has no empty slot");
      swaps.push((n, evicted));
      if let Some(u) = updates.as_deref_mut() {
        u.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: Some(self.resolve(h)) });
      }
      h = evicted;
      digest = self.digest_of(h);
    }
    if self.stash.len() < self.params.stash_size as usize {
      self.stash.push(h);
      return Ok(());
    }
    // No home for `h`: put every evicted entry back so nothing already stored is lost.
    for (n, prev) in swaps.into_iter().rev() {
      self.slots[n] = prev;
    }
    if let Some(u) = updates {
      u.clear();
    }
    Err(PirError::CuckooFull)
  }

  /// Removes a digest. Returns the changed positions (the moved last entry and the cleared
  /// tail) and the removed slot, if it was present.
  pub fn remove(&mut self, digest: &Digest) -> (Vec<TableUpdate>, Option<Slot>) {
    if let Some((table, bucket, idx)) = self.find(digest) {
      let b = self.bucket_no(table, bucket);
      let start = self.slot_no(table, bucket, 0);
      let len = self.bucket_len[b] as usize;
      let h = self.slots[start + idx];
      let removed = self.resolve(h);
      let last = len - 1;
      let mut updates = Vec::with_capacity(2);
      if idx != last {
        let moved = std::mem::replace(&mut self.slots[start + last], EMPTY);
        self.slots[start + idx] = moved;
        updates.push(TableUpdate { table: table as u8, bucket, idx: idx as u16, value: Some(self.resolve(moved)) });
      } else {
        self.slots[start + idx] = EMPTY;
      }
      updates.push(TableUpdate { table: table as u8, bucket, idx: last as u16, value: None });
      self.bucket_len[b] = last as u16;
      self.forget(h);
      return (updates, Some(removed));
    }
    if let Some(pos) = self.stash.iter().position(|&h| &self.digest_of(h) == digest) {
      let h = self.stash.swap_remove(pos);
      let removed = self.resolve(h);
      self.forget(h);
      return (Vec::new(), Some(removed));
    }
    (Vec::new(), None)
  }

  /// Removes whatever entry leaf `leaf` has.
  pub fn remove_leaf(&mut self, leaf: u32) -> (Vec<TableUpdate>, Option<Slot>) {
    if !self.contains_leaf(leaf) {
      return (Vec::new(), None);
    }
    let d = self.digest_of(leaf);
    self.remove(&d)
  }

  fn forget(&mut self, h: u32) {
    if self.is_synthetic_handle(h) {
      self.synthetic.as_mut().unwrap().set(h, false);
    } else {
      self.real.remove(&h);
    }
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
  fn synthetic_and_real_entries_mix() {
    let cfg = PirConfig::for_height(crate::config::TEST_HEIGHT_N2).unwrap();
    assert_eq!(cfg.cuckoo.stash_size, 0);
    let mut t = CuckooTable::new(cfg.cuckoo);
    t.enable_synthetic(42);
    let n = cfg.leaves();
    for i in 0..100 {
      t.insert(slot(i)).unwrap();
    }
    for leaf in 100..n {
      t.insert_synthetic(leaf, None).unwrap();
    }
    assert_eq!(t.len(), n as usize);
    assert_eq!(t.synthetic_count(), (n - 100) as usize);
    assert_eq!(t.stash_len(), 0);
    for i in 0..100 {
      assert_eq!(t.get(&slot(i).digest), Some(slot(i)));
    }
    let s = crate::synthetic::slot(42, 3000);
    assert_eq!(t.get(&s.digest), Some(s));
    // A real entry replaces a synthetic one at its leaf.
    assert!(t.insert(slot(3000)).is_err());
    let (_, removed) = t.remove_leaf(3000);
    assert_eq!(removed, Some(s));
    assert!(!t.is_synthetic(3000));
    t.insert(slot(3000)).unwrap();
    assert_eq!(t.get(&slot(3000).digest), Some(slot(3000)));
    assert_eq!(t.get(&s.digest), None);
    assert_eq!(t.len(), n as usize);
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
          assert_eq!(t.slots[t.slot_no(table, bucket, idx)] != EMPTY, idx < len);
        }
      }
    }
    let mut handles: Vec<u32> = t.slots.iter().copied().filter(|&h| h != EMPTY).chain(t.stash.iter().copied()).collect();
    assert_eq!(handles.len(), t.len());
    handles.sort_unstable();
    handles.dedup();
    assert_eq!(handles.len(), t.len(), "an entry is stored twice");
  }

  #[test]
  fn parallel_build_and_rehash_keep_every_entry() {
    // A full table (real and synthetic entries), built in parallel, then rehashed into its own
    // shape and, where the next height has parameters, into that one: every entry is found each
    // time.
    for h in [TEST_HEIGHT, crate::config::TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let n = cfg.leaves();
      let built = CuckooTable::build(cfg.cuckoo, (0..300).map(slot), Some(42), 300..n).unwrap();
      let again = built.rehashed(cfg.cuckoo).unwrap();
      let grown = PirConfig::for_height(h + 1).ok().map(|next| built.rehashed(next.cuckoo).unwrap());
      assert_eq!(grown.is_some(), h == TEST_HEIGHT);
      for t in [Some(&built), Some(&again), grown.as_ref()].into_iter().flatten() {
        assert_eq!(t.len(), n as usize);
        assert_eq!(t.synthetic_count(), (n - 300) as usize);
        assert_consistent(t);
        for i in 0..300 {
          assert_eq!(t.get(&slot(i).digest), Some(slot(i)));
        }
        for leaf in (300..n).step_by(7) {
          let s = crate::synthetic::slot(42, leaf);
          assert_eq!(t.get(&s.digest), Some(s));
        }
      }
      // Inserting and removing still work on a table placed in parallel.
      let mut t = built;
      let (_, removed) = t.remove_leaf(n - 1);
      assert_eq!(removed, Some(crate::synthetic::slot(42, n - 1)));
      t.insert(slot(n - 1)).unwrap();
      assert_eq!(t.get(&slot(n - 1).digest), Some(slot(n - 1)));
      assert_consistent(&t);
    }
  }

  #[test]
  fn build_rejects_bad_input_and_too_many_entries() {
    let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
    let n = cfg.leaves();
    assert!(matches!(CuckooTable::build(cfg.cuckoo, [slot(1), slot(1)], None, []), Err(PirError::State(_))));
    assert!(matches!(CuckooTable::build(cfg.cuckoo, [slot(1)], Some(1), [1]), Err(PirError::State(_))));
    assert!(matches!(CuckooTable::build(cfg.cuckoo, [slot(n)], None, []), Err(PirError::IndexOutOfRange(_))));
    // A table too small for its entries: the parallel pass fills it, the rest finds no place.
    let params = CuckooParams { height: 6, num_tables: 2, table_size: 2, bucket_size: 2, stash_size: 1, max_attempts: 5, fingerprint_bits: 8 };
    assert!(matches!(CuckooTable::build(params, (0..40).map(slot), None, []), Err(PirError::CuckooFull)));
    let small = CuckooTable::build(params, (0..6).map(slot), None, []).unwrap();
    assert_eq!(small.len(), 6);
    assert_consistent(&small);
    // Rehashing into a shape too low for a leaf is refused.
    let higher = PirConfig::for_height(TEST_HEIGHT + 1).unwrap().cuckoo;
    for (real, synthetic) in [(vec![slot(n)], vec![]), (vec![], vec![n + 70])] {
      let big = CuckooTable::build(higher, real, Some(3), synthetic).unwrap();
      assert!(matches!(big.rehashed(cfg.cuckoo), Err(PirError::IndexOutOfRange(_))));
    }
  }

  #[test]
  fn full_table_is_an_error() {
    let params = CuckooParams { height: 6, num_tables: 2, table_size: 2, bucket_size: 2, stash_size: 1, max_attempts: 5, fingerprint_bits: 8 };
    let mut t = CuckooTable::new(params);
    let mut failures = 0;
    for i in 0..40 {
      if matches!(t.insert(slot(i)), Err(PirError::CuckooFull)) {
        failures += 1;
      }
    }
    assert!(failures > 0);
    assert!(t.len() <= params.slots() + params.stash_size as usize);
    // A failed insert loses nothing that was stored: every successful insert is still there.
    assert_eq!(t.len(), 40 - failures);
    let stored = (0..40).filter(|&i| t.get(&slot(i).digest) == Some(slot(i))).count();
    assert_eq!(stored, 40 - failures);
  }
}
