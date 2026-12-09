//! The heights this machine cannot build whole (26 and 28: 74 and 312 GiB of Spiral data) are
//! checked piece by piece at their exact parameters: one Spiral sub-database (2 and 8 GiB)
//! answered through real encryption and decoded by the client's vendored decoder, and the
//! TreePIR colouring. Ignored by default (memory and minutes):
//!   cargo test --release -p pop-pir --features server --test paper_params -- --ignored --nocapture
use pop_pir::client_decode::DecodeCtx;
use pop_pir::coloring::{path_siblings, path_sub_indices, tree_coloring, unpack};
use pop_pir::config::PirConfig;
use pop_pir::spiral_db::SpiralDb;
use spiral_rs::client::{Client as SpiralClient, Query};
use std::time::Instant;

fn byte(item: usize, z: usize) -> u8 {
  ((item.wrapping_mul(2654435761) >> 7) ^ z.wrapping_mul(40503) ^ (z >> 8)) as u8
}

fn one_sub_db(height: u8) {
  let cfg = PirConfig::for_height(height).unwrap();
  cfg.validate().unwrap();
  let params = &cfg.spiral;
  let ib = cfg.item_bytes();
  let t = Instant::now();
  let db = SpiralDb::from_items(params, |item, buf| {
    for (z, b) in buf.iter_mut().enumerate() {
      *b = byte(item, z);
    }
    true
  });
  println!("height {height}: n = {}, one sub-database of {} items × {ib} B ({:.1} GiB) built in {:.1} s", cfg.n(), cfg.num_items(), db.words() as f64 * 8.0 / (1u64 << 30) as f64, t.elapsed().as_secs_f64());
  let mut client = SpiralClient::init(params);
  let seed = [9u8; 32];
  let pp = client.generate_keys_from_seed(seed);
  let pp_bytes = pp.serialize();
  assert_eq!(pp_bytes.len(), cfg.setup_bytes());
  let pp = spiral_rs::client::PublicParameters::deserialize(params, &pp_bytes);
  let ctx = DecodeCtx::new(cfg, seed);
  for target in [0usize, 12345 % cfg.num_items(), cfg.num_items() - 1] {
    let q = client.generate_query(target).serialize();
    assert_eq!(q.len(), cfg.query_bytes());
    let t = Instant::now();
    let resp = db.answer(params, &pp, &Query::deserialize(params, &q));
    let ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(resp.len(), cfg.response_bytes());
    let want: Vec<u8> = (0..ib).map(|z| byte(target, z)).collect();
    assert_eq!(ctx.decode(&resp), want, "height {height} item {target}");
    assert_eq!(&client.decode_response(&resp)[..ib], &want[..]);
    println!("  item {target}: answer {ms:.0} ms, response {} B, decoded correctly", resp.len());
  }
}

#[test]
#[ignore]
fn height26_sub_db() {
  one_sub_db(26);
}

#[test]
#[ignore]
fn height28_sub_db() {
  one_sub_db(28);
}

#[test]
#[ignore]
fn height28_coloring() {
  let h = 28u8;
  let cfg = PirConfig::for_height(h).unwrap();
  let t = Instant::now();
  let col = tree_coloring(h);
  let mut counts = vec![0usize; h as usize];
  for &p in &col {
    counts[unpack(p).color as usize] += 1;
  }
  let max = *counts.iter().max().unwrap();
  println!("height 28 colouring in {:.1} s, largest colour {max} nodes = {} items", t.elapsed().as_secs_f64(), max.div_ceil(cfg.hashes_per_item()));
  assert!(max.div_ceil(cfg.hashes_per_item()) <= cfg.tree_items());
  assert!(max - counts.iter().min().unwrap() <= 1);
  for leaf in [0u32, 1, 12_345_678, (1 << 28) - 1, (1 << 27) + 3] {
    for (s, n) in path_sub_indices(h, leaf).iter().zip(path_siblings(h, leaf)) {
      assert_eq!(unpack(col[n - 2]), *s, "leaf {leaf}");
    }
  }
}
