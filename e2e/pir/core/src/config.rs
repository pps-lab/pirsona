//! Per-height parameters: the Spiral parameter set shared by every sub-database and the cuckoo
//! table shape for keyword PIR. The deployment runs height 20; height 10 exists for tests.
//!
//! `Params` are built once per height into a `OnceLock`, so every spiral-rs type that borrows
//! them is `'static` and no self-referential wrapper is needed anywhere.

use crate::error::PirError;
use spiral_rs::params::Params;
use spiral_rs::util::params_from_json;
use std::sync::OnceLock;

/// Bits of a stored compressed key: the 32-byte x coordinate plus the parity of y.
pub const KEY_BITS: usize = 256 + 1;
/// Bytes of a compressed key as handled in memory: x followed by one byte holding the parity bit.
pub const KEY_BYTES: usize = 33;
/// Merkle hashes per Spiral item (2048 plaintext bytes at p = 256, 32-byte hashes).
pub const HASHES_PER_ITEM: usize = 64;

/// Shape of the cuckoo hash table behind keyword PIR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuckooParams {
  pub height: u8,
  pub num_tables: u8,
  /// Buckets per table; a power of two.
  pub table_size: u32,
  pub bucket_size: u16,
  pub stash_size: u16,
  pub max_attempts: u16,
  /// Bits of the credential digest stored next to each entry so the client can recognise its own.
  pub fingerprint_bits: u8,
}

impl CuckooParams {
  pub fn entry_bits(&self) -> usize {
    KEY_BITS + self.fingerprint_bits as usize + self.height as usize
  }
  pub fn entry_bytes(&self) -> usize {
    self.entry_bits().div_ceil(8)
  }
  pub fn bucket_bits(&self) -> usize {
    self.bucket_size as usize * self.entry_bits()
  }
  /// Buckets packed into one Spiral item; a bucket never straddles two items.
  pub fn buckets_per_item(&self, item_bytes: usize) -> usize {
    item_bytes * 8 / self.bucket_bits()
  }
  pub fn slots(&self) -> usize {
    self.num_tables as usize * self.table_size as usize * self.bucket_size as usize
  }
}

/// Everything that depends on the height.
#[derive(Debug)]
pub struct PirConfig {
  pub height: u8,
  pub spiral: Params,
  pub cuckoo: CuckooParams,
}

const SPIRAL_MB_1: &str = r#"{"n": 1, "nu_1": 6, "nu_2": 3, "p": 256, "q2_bits": 20, "t_gsw": 8, "t_conv": 4, "t_exp_left": 8, "t_exp_right": 56, "instances": 1}"#;
const SPIRAL_MB_4: &str = r#"{"n": 1, "nu_1": 7, "nu_2": 4, "p": 256, "q2_bits": 20, "t_gsw": 8, "t_conv": 4, "t_exp_left": 8, "t_exp_right": 56, "instances": 1}"#;

/// Height used by the unit tests: small enough to build in well under a second.
pub const TEST_HEIGHT: u8 = 10;
/// Height the deployment runs (`TREE_DEPTH` in merkle.js and the Vega circuit).
pub const PROD_HEIGHT: u8 = 20;

fn build(height: u8) -> Option<PirConfig> {
  let (spiral, cuckoo) = match height {
    TEST_HEIGHT => (
      SPIRAL_MB_1,
      CuckooParams { height, num_tables: 11, table_size: 16, bucket_size: 8, stash_size: 4, max_attempts: 50, fingerprint_bits: 20 },
    ),
    PROD_HEIGHT => (
      SPIRAL_MB_4,
      CuckooParams { height, num_tables: 11, table_size: 1 << 11, bucket_size: 55, stash_size: 16, max_attempts: 100, fingerprint_bits: 20 },
    ),
    _ => return None,
  };
  let spiral = params_from_json(spiral);
  Some(PirConfig { height, spiral, cuckoo })
}

static CONFIGS: [OnceLock<Option<PirConfig>>; 2] = [OnceLock::new(), OnceLock::new()];

impl PirConfig {
  /// The configuration for a height, built on first use.
  pub fn for_height(height: u8) -> Result<&'static PirConfig, PirError> {
    let slot = match height {
      TEST_HEIGHT => &CONFIGS[0],
      PROD_HEIGHT => &CONFIGS[1],
      _ => return Err(PirError::Config(height)),
    };
    slot.get_or_init(|| build(height)).as_ref().ok_or(PirError::Config(height))
  }

  pub fn leaves(&self) -> u32 {
    1u32 << self.height
  }
  /// Plaintext bytes per Spiral item: one byte per coefficient at p = 256.
  pub fn item_bytes(&self) -> usize {
    self.spiral.item_size()
  }
  pub fn num_items(&self) -> usize {
    self.spiral.num_items()
  }
  pub fn query_bytes(&self) -> usize {
    self.spiral.query_bytes()
  }
  pub fn setup_bytes(&self) -> usize {
    self.spiral.setup_bytes()
  }
  /// Bytes of one encoded Spiral response (`spiral_rs::server::encode`).
  pub fn response_bytes(&self) -> usize {
    let p = &self.spiral;
    let q1_bits = spiral_rs::arith::log2_ceil(4 * p.pt_modulus) as usize;
    let q2_bits = p.q2_bits as usize;
    let bits = p.instances * (q2_bits * p.n * p.poly_len + q1_bits * p.n * p.n * p.poly_len);
    bits.div_ceil(64) * 8
  }
  pub fn buckets_per_item(&self) -> usize {
    self.cuckoo.buckets_per_item(self.item_bytes())
  }
  /// Spiral items needed to hold one cuckoo table.
  pub fn kpir_items(&self) -> usize {
    (self.cuckoo.table_size as usize).div_ceil(self.buckets_per_item())
  }
  /// Spiral items needed by the largest TreePIR colour class.
  pub fn tree_items(&self) -> usize {
    let nodes = (1usize << (self.height as usize + 1)) - 2;
    nodes.div_ceil(self.height as usize).div_ceil(HASHES_PER_ITEM)
  }

  /// Checks the assumptions the rest of the crate makes about a parameter set.
  pub fn validate(&self) -> Result<(), String> {
    let p = &self.spiral;
    if p.n != 1 || p.instances != 1 {
      return Err("only n = 1, instances = 1 parameter sets are supported".into());
    }
    if p.pt_modulus != 256 {
      return Err("plaintext modulus must be 256 (one byte per coefficient)".into());
    }
    if p.crt_count != 2 || p.moduli[0] >= 1 << 32 || p.moduli[1] >= 1 << 32 {
      return Err("expected two sub-32-bit CRT moduli".into());
    }
    if !p.expand_queries {
      return Err("query expansion must be on".into());
    }
    if self.item_bytes() != p.poly_len || self.item_bytes() % 32 != 0 {
      return Err("item must be exactly one polynomial of whole hashes".into());
    }
    if !self.cuckoo.table_size.is_power_of_two() {
      return Err("cuckoo table size must be a power of two".into());
    }
    if self.cuckoo.slots() as u64 + self.cuckoo.stash_size as u64 <= self.leaves() as u64 {
      return Err("cuckoo table cannot hold a full tree".into());
    }
    if self.buckets_per_item() == 0 {
      return Err("a bucket does not fit in one item".into());
    }
    if self.kpir_items() > self.num_items() || self.tree_items() > self.num_items() {
      return Err("Spiral database too small for this height".into());
    }
    if self.cuckoo.fingerprint_bits > 32 || self.height > 27 {
      return Err("fingerprint and leaf index must fit u32".into());
    }
    let retrieved = self.cuckoo.num_tables as f64 * self.cuckoo.bucket_size as f64 + self.cuckoo.stash_size as f64;
    if (retrieved - 1.0) / (1u64 << self.cuckoo.fingerprint_bits) as f64 >= 0.05 {
      return Err("fingerprint too short: too many spurious candidates".into());
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn both_heights_validate() {
    for h in [TEST_HEIGHT, PROD_HEIGHT] {
      let cfg = PirConfig::for_height(h).unwrap();
      cfg.validate().unwrap();
      assert_eq!(cfg.query_bytes(), 32 + 2048 * 8);
      assert_eq!(cfg.response_bytes(), 7680);
      assert_eq!(cfg.item_bytes(), 2048);
    }
    assert!(PirConfig::for_height(13).is_err());
  }

  #[test]
  fn prod_params_match_the_paper() {
    let cfg = PirConfig::for_height(PROD_HEIGHT).unwrap();
    assert_eq!(cfg.cuckoo.entry_bits(), 297);
    assert_eq!(cfg.buckets_per_item(), 1);
    assert_eq!(cfg.kpir_items(), 2048);
    assert_eq!(cfg.setup_bytes(), 32 + 412 * 2048 * 8);
    // The utilisation checks the prototype's compatible_params made.
    let used = cfg.cuckoo.bucket_bits() * cfg.cuckoo.table_size as usize;
    let total = cfg.item_bytes() * 8 * cfg.num_items();
    assert!(used as f64 / total as f64 > 0.95);
  }
}
