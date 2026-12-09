//! Deterministic pseudo-random credentials for benchmark fills (`PIR_SYNTHETIC_FILL`): a leaf
//! hash for the Merkle tree and a keyword-PIR slot (digest, x, parity; the fingerprint follows
//! from the digest) per leaf index, all derived from a 64-bit seed with SipHash-1-3, so nothing
//! per synthetic leaf has to be stored beyond one bit.
//!
//! The x coordinates are not curve points: a client that happens to match a synthetic
//! fingerprint drops the entry when it fails to decompress, as for any spurious candidate.

use crate::cuckoo::Slot;
use siphasher::sip::SipHasher13;
use std::hash::Hasher;

/// Seed used when `PIR_SYNTHETIC_SEED` is not set.
pub const DEFAULT_SEED: u64 = 0x7069_7273_6f6e_6131; // "pirsona1"

const DOMAIN_DIGEST: u64 = 1;
const DOMAIN_KEY: u64 = 2;
const DOMAIN_LEAF: u64 = 3;

fn words(seed: u64, domain: u64, leaf: u32, out: &mut [u8]) {
  for (i, chunk) in out.chunks_mut(8).enumerate() {
    let mut h = SipHasher13::new_with_keys(seed, domain);
    h.write_u32(leaf);
    h.write_u64(i as u64);
    let w = h.finish().to_le_bytes();
    chunk.copy_from_slice(&w[..chunk.len()]);
  }
}

/// The keyword (credential digest) of synthetic leaf `leaf`.
pub fn digest(seed: u64, leaf: u32) -> [u8; 32] {
  let mut digest = [0u8; 32];
  words(seed, DOMAIN_DIGEST, leaf, &mut digest);
  digest
}

/// The keyword-PIR slot of synthetic leaf `leaf`.
pub fn slot(seed: u64, leaf: u32) -> Slot {
  let digest = digest(seed, leaf);
  let mut key = [0u8; 33];
  words(seed, DOMAIN_KEY, leaf, &mut key);
  key[32] &= 1;
  Slot { digest, leaf, key }
}

/// The Merkle leaf of synthetic leaf `leaf`: 32 pseudo-random bytes (big-endian) with the top
/// bit cleared, so it is below the P-256 base-field modulus like any Poseidon output.
pub fn leaf_hash(seed: u64, leaf: u32) -> [u8; 32] {
  let mut h = [0u8; 32];
  words(seed, DOMAIN_LEAF, leaf, &mut h);
  h[0] &= 0x7f;
  if h == [0u8; 32] {
    h[31] = 1; // never the empty leaf
  }
  h
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn deterministic_and_distinct() {
    assert_eq!(slot(1, 5), slot(1, 5));
    assert_ne!(slot(1, 5).digest, slot(1, 6).digest);
    assert_ne!(slot(1, 5).digest, slot(2, 5).digest);
    assert_eq!(slot(1, 5).leaf, 5);
    assert!(slot(1, 5).key[32] <= 1);
    assert_eq!(leaf_hash(1, 9), leaf_hash(1, 9));
    assert!(leaf_hash(1, 9)[0] < 0x80);
    assert_ne!(leaf_hash(1, 9), leaf_hash(1, 10));
  }
}
