//! One Spiral sub-database: `num_items` plaintext items of `n * n * poly_len` bytes (one byte per
//! coefficient at p = 256), each stored as `n * n` polynomials in NTT form in the layout
//! `spiral_rs::server::process_query` scans.
//!
//! Layout (instances = 1, as `spiral_rs::server::load_db_from_seek`): polynomial `t` of every
//! item (matrix entry `(t / n, t % n)`, bytes `t * poly_len..(t + 1) * poly_len` of the item)
//! lives in slab `t` of `num_items * poly_len` words; within a slab, word
//! `z * num_items + pos(item)` holds coefficient `z` of the item's NTT polynomial, both CRT
//! residues packed as `lo | hi << 32`, where `pos(item) = (item % num_per) * dim0 + item / num_per`.
//!
//! Updates are sparse deltas: the forward NTT of `new - old` is added into each stored
//! polynomial the change touches, so a changed hash costs one NTT and one strided pass, not an
//! inverse NTT, a patch, a forward NTT and two strided passes.

use rayon::prelude::*;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::arith::recenter_mod;
use spiral_rs::client::{PublicParameters, Query};
use spiral_rs::params::Params;
use spiral_rs::poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, to_ntt};
use spiral_rs::server::PACKED_OFFSET_2;

// One query on one core (spiral-rs as published), or spread over the cores with `parallel-query`.
#[cfg(feature = "parallel-query")]
use crate::parallel_query::process_query;
#[cfg(not(feature = "parallel-query"))]
use spiral_rs::server::process_query;

/// Items per parallel build task: 8 words per cache line, so 64 positions are 8 whole lines.
const BUILD_CHUNK: usize = 64;

pub struct SpiralDb {
  data: AlignedMemory64,
}

struct SyncPtr(*mut u64);
unsafe impl Send for SyncPtr {}
unsafe impl Sync for SyncPtr {}

#[inline]
fn pos(params: &Params, item: usize) -> usize {
  let dim0 = 1 << params.db_dim_1;
  let num_per = 1 << params.db_dim_2;
  (item % num_per) * dim0 + item / num_per
}

#[inline]
fn item_at_pos(params: &Params, p: usize) -> usize {
  let dim0 = 1 << params.db_dim_1;
  let num_per = 1 << params.db_dim_2;
  (p % dim0) * num_per + p / dim0
}

#[inline]
fn polys(params: &Params) -> usize {
  params.n * params.n
}

/// Plaintext bytes → centred coefficients mod q, as spiral-rs encodes a database.
fn raw_from_bytes(params: &Params, bytes: &[u8], raw: &mut PolyMatrixRaw) {
  for (z, b) in bytes.iter().enumerate() {
    raw.data[z] = recenter_mod(*b as u64, params.pt_modulus, params.modulus);
  }
}

impl SpiralDb {
  pub fn empty(params: &Params) -> Self {
    SpiralDb { data: AlignedMemory64::new(polys(params) * params.num_items() * params.poly_len) }
  }

  pub fn words(&self) -> usize {
    self.data.len()
  }

  pub fn as_slice(&self) -> &[u64] {
    self.data.as_slice()
  }

  /// Builds the database from items. `fill(item, buf)` writes item `item`'s plaintext into
  /// `buf` (`n * n * poly_len` bytes, pre-zeroed) and returns false if the item is empty.
  pub fn from_items<F>(params: &Params, fill: F) -> Self
  where
    F: Fn(usize, &mut [u8]) -> bool + Sync,
  {
    let num_items = params.num_items();
    let poly_len = params.poly_len;
    let polys = polys(params);
    let slab = num_items * poly_len;
    assert_eq!(num_items % BUILD_CHUNK, 0);
    let mut db = Self::empty(params);
    let base = SyncPtr(db.data.as_mut_slice().as_mut_ptr());
    (0..num_items / BUILD_CHUNK).into_par_iter().for_each(|chunk| {
      let mut bytes = vec![0u8; polys * poly_len];
      let mut raw = PolyMatrixRaw::zero(params, 1, 1);
      let mut ntt = PolyMatrixNTT::zero(params, 1, 1);
      // block[t][z * BUILD_CHUNK + k]
      let mut block = vec![0u64; polys * BUILD_CHUNK * poly_len];
      let p0 = chunk * BUILD_CHUNK;
      for k in 0..BUILD_CHUNK {
        let item = item_at_pos(params, p0 + k);
        bytes.fill(0);
        if !fill(item, &mut bytes) {
          continue;
        }
        for t in 0..polys {
          let poly_bytes = &bytes[t * poly_len..(t + 1) * poly_len];
          if poly_bytes.iter().all(|&b| b == 0) {
            continue;
          }
          raw_from_bytes(params, poly_bytes, &mut raw);
          to_ntt(&mut ntt, &raw);
          let blk = &mut block[t * BUILD_CHUNK * poly_len..(t + 1) * BUILD_CHUNK * poly_len];
          for z in 0..poly_len {
            blk[z * BUILD_CHUNK + k] = ntt.data[z] | (ntt.data[poly_len + z] << PACKED_OFFSET_2);
          }
        }
      }
      // Each task writes positions [p0, p0 + BUILD_CHUNK) of every coefficient block of every
      // slab, which are disjoint, cache-line-aligned runs: no two tasks touch the same word or line.
      let base = &base;
      for t in 0..polys {
        for z in 0..poly_len {
          unsafe {
            let dst = base.0.add(t * slab + z * num_items + p0);
            std::ptr::copy_nonoverlapping(block.as_ptr().add((t * poly_len + z) * BUILD_CHUNK), dst, BUILD_CHUNK);
          }
        }
      }
    });
    db
  }

  /// Applies a plaintext change to `item`: bytes `offset..offset + old.len()` were `old` and
  /// become `new`. The range may span several of the item's polynomials.
  pub fn apply_patch(&mut self, params: &Params, item: usize, offset: usize, old: &[u8], new: &[u8]) {
    debug_assert_eq!(old.len(), new.len());
    let poly_len = params.poly_len;
    debug_assert!(offset + new.len() <= polys(params) * poly_len);
    let mut start = 0;
    while start < new.len() {
      let at = offset + start;
      let t = at / poly_len;
      let in_poly = at % poly_len;
      let len = (poly_len - in_poly).min(new.len() - start);
      self.patch_poly(params, item, t, in_poly, &old[start..start + len], &new[start..start + len]);
      start += len;
    }
  }

  fn patch_poly(&mut self, params: &Params, item: usize, t: usize, offset: usize, old: &[u8], new: &[u8]) {
    let poly_len = params.poly_len;
    let q = params.modulus;
    let mut raw = PolyMatrixRaw::zero(params, 1, 1);
    let mut any = false;
    for (i, (o, n)) in old.iter().zip(new).enumerate() {
      if o != n {
        let o = recenter_mod(*o as u64, params.pt_modulus, q);
        let n = recenter_mod(*n as u64, params.pt_modulus, q);
        raw.data[offset + i] = (n + q - o) % q;
        any = true;
      }
    }
    if !any {
      return;
    }
    let mut delta = PolyMatrixNTT::zero(params, 1, 1);
    to_ntt(&mut delta, &raw);
    let (m0, m1) = (params.moduli[0], params.moduli[1]);
    let num_items = params.num_items();
    let mut idx = t * num_items * poly_len + pos(params, item);
    let data = self.data.as_mut_slice();
    for z in 0..poly_len {
      let w = data[idx];
      let mut lo = (w & 0xffff_ffff) + delta.data[z];
      if lo >= m0 {
        lo -= m0;
      }
      let mut hi = (w >> 32) + delta.data[poly_len + z];
      if hi >= m1 {
        hi -= m1;
      }
      data[idx] = lo | (hi << PACKED_OFFSET_2);
      idx += num_items;
    }
  }

  /// Answers one Spiral query.
  pub fn answer(&self, params: &Params, pub_params: &PublicParameters, query: &Query) -> Vec<u8> {
    process_query(params, pub_params, query, self.data.as_slice())
  }

  /// Reads an item back out of NTT form (slow; for tests).
  pub fn read_item(&self, params: &Params, item: usize) -> Vec<u8> {
    let poly_len = params.poly_len;
    let num_items = params.num_items();
    let mask = (1u64 << PACKED_OFFSET_2) - 1;
    let mut out = Vec::with_capacity(polys(params) * poly_len);
    for t in 0..polys(params) {
      let mut ntt = PolyMatrixNTT::zero(params, 1, 1);
      let mut idx = t * num_items * poly_len + pos(params, item);
      for z in 0..poly_len {
        let w = self.data[idx];
        ntt.data[z] = w & mask;
        ntt.data[poly_len + z] = (w >> PACKED_OFFSET_2) & mask;
        idx += num_items;
      }
      let raw = ntt.raw();
      out.extend((0..poly_len).map(|z| {
        let v = raw.data[z];
        let v = if v > params.pt_modulus { v + params.pt_modulus - params.modulus } else { v };
        v as u8
      }));
    }
    out
  }
}

impl PartialEq for SpiralDb {
  fn eq(&self, other: &Self) -> bool {
    self.data.as_slice() == other.data.as_slice()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::client_decode::DecodeCtx;
  use crate::config::{PirConfig, TEST_HEIGHT, TEST_HEIGHT_N2};
  use spiral_rs::client::Client as SpiralClient;

  fn item_bytes(len: usize, item: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|z| ((item * 31 + z * 7 + seed as usize) & 0xff) as u8).collect()
  }

  #[test]
  fn build_read_and_patch() {
    for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let params = &cfg.spiral;
      let ib = cfg.item_bytes();
      let populated = params.num_items() - 3;
      let db = SpiralDb::from_items(params, |item, buf| {
        if item >= populated {
          return false;
        }
        buf.copy_from_slice(&item_bytes(ib, item, 1));
        true
      });
      for item in [0, 1, 63, 64, 100, populated - 1] {
        assert_eq!(db.read_item(params, item), item_bytes(ib, item, 1), "height {h} item {item}");
      }
      assert_eq!(db.read_item(params, populated), vec![0u8; ib]);

      // Patching item 100 in place equals rebuilding with the new content, including a patch
      // that straddles two polynomials (n = 2).
      let mut patched = SpiralDb::from_items(params, |item, buf| {
        buf.copy_from_slice(&item_bytes(ib, item, 1));
        true
      });
      let old = item_bytes(ib, 100, 1);
      let mut new = old.clone();
      new[40..72].copy_from_slice(&[0xAB; 32]);
      new[ib - 1] = 0;
      let straddle = if ib > 2048 { 2048 - 5..2048 + 30 } else { 1000..1003 };
      for b in &mut new[straddle.clone()] {
        *b ^= 0x5A;
      }
      patched.apply_patch(params, 100, 40, &old[40..72], &new[40..72]);
      patched.apply_patch(params, 100, ib - 8, &old[ib - 8..], &new[ib - 8..]);
      patched.apply_patch(params, 100, straddle.start, &old[straddle.clone()], &new[straddle.clone()]);
      let rebuilt = SpiralDb::from_items(params, |item, buf| {
        let v = if item == 100 { new.clone() } else { item_bytes(ib, item, 1) };
        buf.copy_from_slice(&v);
        true
      });
      assert!(patched == rebuilt, "height {h}");
      assert_eq!(patched.read_item(params, 100), new);
    }
  }

  #[test]
  fn query_roundtrip_and_vendored_decode() {
    for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
      let cfg = PirConfig::for_height(h).unwrap();
      let params = &cfg.spiral;
      let ib = cfg.item_bytes();
      let db = SpiralDb::from_items(params, |item, buf| {
        buf.copy_from_slice(&item_bytes(ib, item, 2));
        true
      });
      let mut client = SpiralClient::init(params);
      let seed = [3u8; 32];
      let pub_params = client.generate_keys_from_seed(seed);
      assert_eq!(pub_params.serialize().len(), cfg.setup_bytes());
      let ctx = DecodeCtx::new(cfg, seed);
      for target in [0usize, 5, params.num_items() - 1] {
        let query = client.generate_query(target);
        let ser = query.serialize();
        assert_eq!(ser.len(), cfg.query_bytes());
        let response = db.answer(params, &pub_params, &Query::deserialize(params, &ser));
        assert_eq!(response.len(), cfg.response_bytes());
        let spiral_plain = client.decode_response(&response);
        assert_eq!(&spiral_plain[..ib], &item_bytes(ib, target, 2)[..], "height {h}");
        assert_eq!(ctx.decode(&response), item_bytes(ib, target, 2), "height {h}");
      }
    }
  }
}
