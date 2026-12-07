//! Keyword-PIR entry layout inside a Spiral item, shared by the server (packing) and the client
//! (unpacking). All bit offsets are LSB-first within little-endian bytes.
//!
//! Item = `buckets_per_item` buckets; bucket = `bucket_size` entries; entry =
//! `x[32] || parity(1 bit) || fingerprint(fp bits) || leaf(height bits)`. Empty positions are
//! all-zero bits.

use crate::config::CuckooParams;
use crate::cuckoo::{CompressedKey, Slot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KpirEntry {
  pub leaf: u32,
  pub fingerprint: u32,
  pub key: CompressedKey,
}

/// Writes the low `nbits` bits of `val` at `bit_offs`, touching at most 9 bytes.
pub fn write_bits(buf: &mut [u8], bit_offs: usize, val: u64, nbits: usize) {
  debug_assert!(nbits <= 56);
  let byte = bit_offs / 8;
  let shift = bit_offs % 8;
  let nbytes = (shift + nbits).div_ceil(8);
  let mask: u128 = ((1u128 << nbits) - 1) << shift;
  let mut cur: u128 = 0;
  for i in 0..nbytes {
    cur |= (buf[byte + i] as u128) << (8 * i);
  }
  cur = (cur & !mask) | (((val as u128) << shift) & mask);
  for i in 0..nbytes {
    buf[byte + i] = (cur >> (8 * i)) as u8;
  }
}

/// Reads `nbits` bits at `bit_offs`.
pub fn read_bits(buf: &[u8], bit_offs: usize, nbits: usize) -> u64 {
  debug_assert!(nbits <= 56);
  let byte = bit_offs / 8;
  let shift = bit_offs % 8;
  let nbytes = (shift + nbits).div_ceil(8);
  let mut cur: u128 = 0;
  for i in 0..nbytes {
    cur |= (buf[byte + i] as u128) << (8 * i);
  }
  ((cur >> shift) & ((1u128 << nbits) - 1)) as u64
}

/// Copies `nbits` bits from `src` (starting at bit 0) to `dst` at `dst_bit_offs`.
fn copy_bits(dst: &mut [u8], dst_bit_offs: usize, src: &[u8], nbits: usize) {
  let mut done = 0;
  while done < nbits {
    let n = (nbits - done).min(56);
    write_bits(dst, dst_bit_offs + done, read_bits(src, done, n), n);
    done += n;
  }
}

/// Bit offset of entry `idx` of the bucket that sits at `bucket_in_item` within its item.
pub fn entry_bit_offset(params: &CuckooParams, bucket_in_item: usize, idx: usize) -> usize {
  bucket_in_item * params.bucket_bits() + idx * params.entry_bits()
}

/// Byte range of an entry within its item (for sparse updates).
pub fn entry_byte_range(params: &CuckooParams, bucket_in_item: usize, idx: usize) -> std::ops::Range<usize> {
  let start = entry_bit_offset(params, bucket_in_item, idx);
  let end = start + params.entry_bits();
  start / 8..end.div_ceil(8)
}

/// Writes an entry (or zeros for `None`) into an item buffer.
pub fn write_entry(params: &CuckooParams, item: &mut [u8], bucket_in_item: usize, idx: usize, slot: Option<&Slot>) {
  let offs = entry_bit_offset(params, bucket_in_item, idx);
  let fp_bits = params.fingerprint_bits as usize;
  let h = params.height as usize;
  match slot {
    Some(s) => {
      copy_bits(item, offs, &s.key[..32], 256);
      write_bits(item, offs + 256, (s.key[32] & 1) as u64, 1);
      let fp = crate::cuckoo::fingerprint(&s.digest, params.fingerprint_bits) as u64;
      write_bits(item, offs + 257, fp, fp_bits);
      write_bits(item, offs + 257 + fp_bits, s.leaf as u64, h);
    }
    None => {
      let mut done = 0;
      let total = params.entry_bits();
      while done < total {
        let n = (total - done).min(56);
        write_bits(item, offs + done, 0, n);
        done += n;
      }
    }
  }
}

/// Reads an entry from an item buffer.
pub fn read_entry(params: &CuckooParams, item: &[u8], bucket_in_item: usize, idx: usize) -> KpirEntry {
  let offs = entry_bit_offset(params, bucket_in_item, idx);
  let fp_bits = params.fingerprint_bits as usize;
  let h = params.height as usize;
  let mut key = [0u8; 33];
  for (i, chunk) in key[..32].chunks_mut(7).enumerate() {
    let v = read_bits(item, offs + i * 56, chunk.len() * 8);
    for (j, b) in chunk.iter_mut().enumerate() {
      *b = (v >> (8 * j)) as u8;
    }
  }
  key[32] = read_bits(item, offs + 256, 1) as u8;
  KpirEntry {
    fingerprint: read_bits(item, offs + 257, fp_bits) as u32,
    leaf: read_bits(item, offs + 257 + fp_bits, h) as u32,
    key,
  }
}

/// A stash entry on the wire: the same bits as a table entry, in `entry_bytes()` bytes.
pub fn pack_standalone(params: &CuckooParams, slot: &Slot) -> Vec<u8> {
  let mut buf = vec![0u8; params.entry_bytes() + 8];
  write_entry(params, &mut buf, 0, 0, Some(slot));
  buf.truncate(params.entry_bytes());
  buf
}

pub fn unpack_standalone(params: &CuckooParams, bytes: &[u8]) -> KpirEntry {
  let mut buf = vec![0u8; params.entry_bytes() + 8];
  buf[..bytes.len()].copy_from_slice(bytes);
  read_entry(params, &buf, 0, 0)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::{PirConfig, PROD_HEIGHT, TEST_HEIGHT};
  use crate::cuckoo::{digest, fingerprint};

  #[test]
  fn bits_roundtrip() {
    let mut buf = [0u8; 16];
    write_bits(&mut buf, 3, 0xABCDEF, 24);
    write_bits(&mut buf, 27, 0x1F, 5);
    write_bits(&mut buf, 60, u64::MAX, 56);
    assert_eq!(read_bits(&buf, 3, 24), 0xABCDEF);
    assert_eq!(read_bits(&buf, 27, 5), 0x1F);
    assert_eq!(read_bits(&buf, 60, 56), (1u64 << 56) - 1);
    assert_eq!(read_bits(&buf, 0, 3), 0);
  }

  #[test]
  fn entries_roundtrip_at_every_position() {
    for h in [TEST_HEIGHT, PROD_HEIGHT] {
      let cfg = PirConfig::for_height(h).unwrap();
      let p = &cfg.cuckoo;
      let mut item = vec![0u8; cfg.item_bytes() + 8];
      let mut slots = Vec::new();
      for b in 0..cfg.buckets_per_item() {
        for i in 0..p.bucket_size as usize {
          let d = digest(&[b as u8, i as u8, h]);
          let mut key = [0u8; 33];
          key[..32].copy_from_slice(&d);
          key[32] = (i & 1) as u8;
          let s = Slot { digest: d, leaf: ((b * 131 + i * 7) as u32) & (cfg.leaves() - 1), key };
          write_entry(p, &mut item, b, i, Some(&s));
          slots.push((b, i, s));
        }
      }
      assert!(item[cfg.item_bytes()..].iter().all(|&x| x == 0), "wrote past the item");
      for (b, i, s) in &slots {
        let e = read_entry(p, &item, *b, *i);
        assert_eq!(e.key, s.key);
        assert_eq!(e.leaf, s.leaf);
        assert_eq!(e.fingerprint, fingerprint(&s.digest, p.fingerprint_bits));
        assert_eq!(unpack_standalone(p, &pack_standalone(p, s)), e);
      }
      // Clearing an entry leaves its neighbours intact.
      let (b, i, _) = slots[1];
      write_entry(p, &mut item, b, i, None);
      assert_eq!(read_entry(p, &item, b, i).key, [0u8; 33]);
      assert_eq!(read_entry(p, &item, slots[0].0, slots[0].1).key, slots[0].2.key);
      assert_eq!(read_entry(p, &item, slots[2].0, slots[2].1).key, slots[2].2.key);
    }
  }
}
