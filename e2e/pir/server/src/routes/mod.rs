pub mod internal;
pub mod public;

use pop_pir::merkle::Hash;

pub fn hex_root(h: &Hash) -> String {
  format!("0x{}", hex::encode(h))
}
