//! Per-height parameters: the Spiral parameter set shared by every sub-database and the cuckoo
//! table shape for keyword PIR.
//!
//! Heights 20, 22, 24, 26 and 28 are the ones the paper evaluates: one Spiral set per height
//! (sub-databases of 4 MB, 17 MB, 67 MB, 268 MB and 1 GB), shared by keyword PIR and TreePIR so a
//! client's public parameters serve both rounds, and a cuckoo shape that fills more than 95% of
//! its Spiral sub-database. The heights in between (21 to 27) exist so a database can be rescaled
//! one level at a time; 19 is the depth the Zcash nullifier-PIR comparison uses (zcash-pir/); its
//! shape is our choice, following height 20 with the table halved. Heights 10, 11 (n = 1) and 12
//! (n = 2) are small sets for the tests.
//!
//! A Spiral item is `n * n` polynomials of `poly_len` one-byte coefficients, concatenated
//! row-major (polynomial `p` is matrix entry `(p / n, p % n)`); Merkle hashes and cuckoo buckets
//! run continuously across the polynomials of an item, as in the prototype.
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

fn spiral_json(n: usize, nu_1: usize, nu_2: usize) -> String {
  format!(
    r#"{{"n": {n}, "nu_1": {nu_1}, "nu_2": {nu_2}, "p": 256, "q2_bits": 20, "t_gsw": 8, "t_conv": 4, "t_exp_left": 8, "t_exp_right": 56, "instances": 1}}"#
  )
}

/// Height used by most unit tests (n = 1): small enough to build in well under a second.
pub const TEST_HEIGHT: u8 = 10;
/// Small height with an n = 2 Spiral set, so the multi-polynomial item path is tested quickly.
pub const TEST_HEIGHT_N2: u8 = 12;
/// Height the deployment runs by default (`TREE_DEPTH` in e2e/merkle.js and the Vega circuit).
pub const PROD_HEIGHT: u8 = 20;
/// Heights the paper evaluates.
pub const PAPER_HEIGHTS: [u8; 5] = [20, 22, 24, 26, 28];
/// Every supported height.
pub const HEIGHTS: [u8; 13] = [TEST_HEIGHT, 11, TEST_HEIGHT_N2, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28];

fn cuckoo(height: u8, table_size: u32, bucket_size: u16, stash_size: u16, max_attempts: u16, fingerprint_bits: u8) -> CuckooParams {
  CuckooParams { height, num_tables: 11, table_size, bucket_size, stash_size, max_attempts, fingerprint_bits }
}

fn build(height: u8) -> Option<PirConfig> {
  // (n, nu_1, nu_2) and the cuckoo shape (table size, bucket size, stash, attempts, fingerprint).
  let ((n, nu_1, nu_2), cuckoo) = match height {
    TEST_HEIGHT => ((1, 6, 3), cuckoo(height, 16, 8, 4, 50, 20)),
    // What TEST_HEIGHT rescales to.
    11 => ((1, 6, 3), cuckoo(height, 32, 8, 4, 50, 20)),
    // 8 buckets of 8 × 289-bit entries straddle the four 2048-byte polynomials of an item.
    TEST_HEIGHT_N2 => ((2, 5, 2), cuckoo(height, 64, 8, 0, 100, 20)),
    19 => ((1, 7, 3), cuckoo(height, 1 << 10, 55, 0, 100, 20)),
    20 => ((1, 7, 4), cuckoo(height, 1 << 11, 55, 0, 100, 20)),
    21 => ((1, 7, 5), cuckoo(height, 1 << 12, 54, 0, 100, 20)),
    22 => ((1, 8, 5), cuckoo(height, 1 << 13, 54, 0, 100, 20)),
    23 => ((1, 8, 6), cuckoo(height, 1 << 14, 54, 0, 100, 20)),
    24 => ((1, 9, 6), cuckoo(height, 1 << 15, 54, 0, 100, 20)),
    25 => ((2, 8, 6), cuckoo(height, 1 << 14, 214, 0, 100, 24)),
    26 => ((2, 9, 6), cuckoo(height, 1 << 15, 213, 0, 100, 24)),
    27 => ((2, 10, 6), cuckoo(height, 1 << 16, 212, 0, 100, 24)),
    28 => ((2, 10, 7), cuckoo(height, 1 << 17, 212, 0, 100, 24)),
    _ => return None,
  };
  let spiral = params_from_json(&spiral_json(n, nu_1, nu_2));
  Some(PirConfig { height, spiral, cuckoo })
}

static CONFIGS: [OnceLock<Option<PirConfig>>; 32] = [const { OnceLock::new() }; 32];

impl PirConfig {
  /// The configuration for a height, built on first use.
  pub fn for_height(height: u8) -> Result<&'static PirConfig, PirError> {
    if !HEIGHTS.contains(&height) {
      return Err(PirError::Config(height));
    }
    CONFIGS[height as usize].get_or_init(|| build(height)).as_ref().ok_or(PirError::Config(height))
  }

  pub fn leaves(&self) -> u32 {
    1u32 << self.height
  }
  /// Spiral's `n`: an item is `n * n` polynomials and a response packs `n * n` of them.
  pub fn n(&self) -> usize {
    self.spiral.n
  }
  /// Polynomials per item (`n * n`).
  pub fn polys_per_item(&self) -> usize {
    self.spiral.n * self.spiral.n
  }
  /// Plaintext bytes per Spiral item: one byte per coefficient at p = 256, `n * n` polynomials.
  pub fn item_bytes(&self) -> usize {
    self.spiral.item_size()
  }
  /// Merkle hashes (32 B) per Spiral item: 64 at n = 1, 256 at n = 2.
  pub fn hashes_per_item(&self) -> usize {
    self.item_bytes() / 32
  }
  /// Words of one Spiral sub-database in memory.
  pub fn sub_db_words(&self) -> usize {
    self.polys_per_item() * self.num_items() * self.spiral.poly_len
  }
  /// Spiral sub-databases: one per cuckoo table plus one per tree level.
  pub fn sub_dbs(&self) -> usize {
    self.cuckoo.num_tables as usize + self.height as usize
  }
  /// Bytes of all Spiral sub-databases.
  pub fn spiral_bytes(&self) -> usize {
    self.sub_dbs() * self.sub_db_words() * 8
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
    nodes.div_ceil(self.height as usize).div_ceil(self.hashes_per_item())
  }

  /// Checks the assumptions the rest of the crate makes about a parameter set.
  pub fn validate(&self) -> Result<(), String> {
    let p = &self.spiral;
    if !(1..=2).contains(&p.n) || p.instances != 1 {
      return Err("only n = 1 or 2, instances = 1 parameter sets are supported".into());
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
    if self.item_bytes() != self.polys_per_item() * p.poly_len || p.poly_len % 32 != 0 {
      return Err("item must be n * n polynomials, each of whole hashes".into());
    }
    if p.db_item_size != self.item_bytes() {
      return Err("db_item_size must equal n * n * poly_len".into());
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
    // Fingerprint and leaf are read as separate fields (each at most 56 bits wide); the leaf
    // index is a u32, the TreePIR colouring packs `color << 27 | idx`.
    if self.cuckoo.fingerprint_bits > 32 || self.height > 31 {
      return Err("fingerprint and leaf index must each fit u32".into());
    }
    let max_color_idx = ((1usize << (self.height as usize + 1)) - 2).div_ceil(self.height as usize);
    if self.height as usize > 1 << 5 || max_color_idx >= 1 << 27 {
      return Err("TreePIR colour index does not fit the packed colouring".into());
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

  /// (height, item bytes, response bytes, setup bytes, kpir items, tree items).
  const EXPECTED: [(u8, usize, usize, usize, usize, usize); 7] = [
    (TEST_HEIGHT, 2048, 7680, 32 + 404 * 2048 * 8, 3, 4),
    (TEST_HEIGHT_N2, 8192, 20480, 32 + 352 * 2048 * 8, 3, 3),
    (20, 2048, 7680, 32 + 412 * 2048 * 8, 2048, 1639),
    (22, 2048, 7680, 32 + 476 * 2048 * 8, 8192, 5958),
    (24, 2048, 7680, 32 + 484 * 2048 * 8, 32768, 21846),
    (26, 8192, 20480, 32 + 496 * 2048 * 8, 32768, 20165),
    (28, 8192, 20480, 32 + 504 * 2048 * 8, 131072, 74899),
  ];

  #[test]
  fn every_height_validates() {
    for (h, item, resp, setup, kpir, tree) in EXPECTED {
      let cfg = PirConfig::for_height(h).unwrap();
      cfg.validate().unwrap_or_else(|e| panic!("height {h}: {e}"));
      assert_eq!(cfg.query_bytes(), 32 + 2048 * 8, "height {h}");
      assert_eq!(cfg.item_bytes(), item, "height {h}");
      assert_eq!(cfg.hashes_per_item(), item / 32, "height {h}");
      assert_eq!(cfg.response_bytes(), resp, "height {h}");
      assert_eq!(cfg.setup_bytes(), setup, "height {h}");
      assert_eq!(cfg.kpir_items(), kpir, "height {h}");
      assert_eq!(cfg.tree_items(), tree, "height {h}");
    }
    for h in HEIGHTS {
      PirConfig::for_height(h).unwrap().validate().unwrap_or_else(|e| panic!("height {h}: {e}"));
    }
    assert!(PirConfig::for_height(13).is_err());
    assert!(PirConfig::for_height(29).is_err());
  }

  /// Message sizes per height, in the form scripts/full_protocol_to_latex.py reads:
  ///   cargo test find_server_network_costs -- --nocapture
  /// The public parameters travel once (with round 1 or ahead of it); the "additional queries"
  /// are what each round sends besides them, message header included.
  #[test]
  fn find_server_network_costs() {
    use crate::wire::{self, LookupRequest, LookupResponse, PathRequest, PathResponse};
    for height in [19u8, 20, 22, 24, 26, 28] {
      let cfg = PirConfig::for_height(height).unwrap();
      let c = &cfg.cuckoo;
      let param_id = [0u8; 32];
      let queries = |n: usize| vec![vec![0u8; cfg.query_bytes()]; n];
      let responses = |n: usize| vec![vec![0u8; cfg.response_bytes()]; n];
      let kpir_query = wire::encode_lookup_request(height, &LookupRequest { param_id, pub_params: None, queries: queries(c.num_tables as usize) }).len();
      let treepir_query = wire::encode_path_request(height, &PathRequest { param_id, pub_params: None, queries: queries(height as usize) }).len();
      let stash = vec![vec![0u8; c.entry_bytes()]; c.stash_size as usize];
      let kpir_response =
        wire::encode_lookup_response(height, &LookupResponse { param_id, epoch: 0, responses: responses(c.num_tables as usize), stash }, c.entry_bytes()).len();
      let treepir_response = wire::encode_path_response(height, &PathResponse { param_id, epoch: 0, root: [0; 32], responses: responses(height as usize) }).len();
      println!("height {height}:");
      println!("  public parameters: {} bytes", cfg.setup_bytes());
      println!("  KPIR additional queries: {kpir_query} bytes");
      println!("  KPIR response (maximum): {kpir_response} bytes");
      println!("  TreePIR additional queries: {treepir_query} bytes");
      println!("  TreePIR response: {treepir_response} bytes");
    }
  }

  #[test]
  fn paper_params() {
    // (height, n, nu_1, nu_2, table_size, bucket_size, fingerprint bits, entry bits)
    let want = [
      (20u8, 1usize, 7usize, 4usize, 1u32 << 11, 55u16, 20u8, 297usize),
      (22, 1, 8, 5, 1 << 13, 54, 20, 299),
      (24, 1, 9, 6, 1 << 15, 54, 20, 301),
      (26, 2, 9, 6, 1 << 15, 213, 24, 307),
      (28, 2, 10, 7, 1 << 17, 212, 24, 309),
    ];
    for (h, n, nu_1, nu_2, ts, bs, fp, eb) in want {
      let cfg = PirConfig::for_height(h).unwrap();
      let p = &cfg.spiral;
      assert_eq!((p.n, p.db_dim_1, p.db_dim_2, p.pt_modulus, p.q2_bits, p.t_gsw, p.t_conv, p.t_exp_left, p.t_exp_right), (n, nu_1, nu_2, 256, 20, 8, 4, 8, 56));
      let c = &cfg.cuckoo;
      assert_eq!((c.num_tables, c.table_size, c.bucket_size, c.stash_size, c.max_attempts, c.fingerprint_bits), (11, ts, bs, 0, 100, fp));
      assert_eq!(c.entry_bits(), eb);
      assert_eq!(cfg.buckets_per_item(), 1);
      // The cuckoo table fills its Spiral sub-database.
      let used = c.bucket_bits() * c.table_size as usize;
      let total = cfg.item_bytes() * 8 * cfg.num_items();
      assert!(used as f64 / total as f64 > 0.95, "height {h}");
    }
    assert_eq!(PirConfig::for_height(28).unwrap().spiral_bytes(), 39 * 8 << 30);
  }

  #[test]
  fn n2_test_height_straddles_polynomials() {
    let cfg = PirConfig::for_height(TEST_HEIGHT_N2).unwrap();
    assert_eq!(cfg.n(), 2);
    assert_eq!(cfg.buckets_per_item(), 28);
    assert!(cfg.cuckoo.bucket_bits() * cfg.buckets_per_item() > 2 * 2048 * 8);
  }
}
