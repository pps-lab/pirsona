//! Timings at one height with a sizeable credential set, in process. Ignored by default:
//!   PIR_BENCH_HEIGHT=22 PIR_BENCH_N=100000 \
//!   cargo test --release --test heights -- --ignored --nocapture
//! `PIR_BENCH_HEIGHT` (20) picks the height; `PIR_BENCH_N` (100000) sets the entry count.
use pirsona::client::Client;
use pirsona::config::{PirConfig, PROD_HEIGHT};
use pirsona::database::{Entry, PirDatabase};
use pirsona::wire;
use std::time::Instant;
use rayon::prelude::*;

fn entry(i: u32) -> Entry {
  let mut scalar = [0u8; 32];
  scalar[28..].copy_from_slice(&(i as u64 + 1).to_be_bytes()[4..]);
  let key = p256::ecdsa::SigningKey::from_bytes(&scalar.into()).unwrap();
  let p = key.verifying_key().to_encoded_point(false);
  Entry { leaf_index: i, credential_id: format!("cred-{i}").into_bytes(), key: (p.x().unwrap()[..].try_into().unwrap(), p.y().unwrap()[..].try_into().unwrap()) }
}

#[test]
#[ignore]
fn timings() {
  let height: u8 = std::env::var("PIR_BENCH_HEIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(PROD_HEIGHT);
  let cfg = PirConfig::for_height(height).unwrap();
  let n: u32 = std::env::var("PIR_BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000).min(cfg.leaves() / 2);
  let t = Instant::now();
  let mut db = PirDatabase::from_par_entries(cfg, (0..n).into_par_iter().map(entry)).unwrap();
  println!("height {height} (n = {}): build {n} entries in {:.1} s", cfg.n(), t.elapsed().as_secs_f64());

  let t = Instant::now();
  for i in n..n + 100 {
    db.upsert(entry(i)).unwrap();
  }
  println!("upsert: {:.2} ms each", t.elapsed().as_secs_f64() * 10.0);
  let t = Instant::now();
  for i in 0..100 {
    db.remove(i).unwrap();
  }
  println!("remove: {:.2} ms each", t.elapsed().as_secs_f64() * 10.0);

  let t = Instant::now();
  let mut client = Client::new(height).unwrap();
  println!("client keygen: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  let target = n / 2;
  let t = Instant::now();
  let req = client.lookup_request(&entry(target).credential_id, true);
  println!("lookup request: {:.0} ms, {} bytes", t.elapsed().as_secs_f64() * 1000.0, req.len());
  let lr = wire::decode_lookup_request(cfg, &req).unwrap();
  let t = Instant::now();
  let pp = db.deserialize_pub_params(lr.pub_params.as_ref().unwrap());
  println!("deserialize public params: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  let t = Instant::now();
  let resp = db.lookup(&pp, &lr);
  println!("lookup answer: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  let bytes = wire::encode_lookup_response(height, &resp, cfg.cuckoo.entry_bytes());
  let t = Instant::now();
  let cands = client.finish_lookup(&bytes).unwrap();
  println!("lookup decode: {:.0} ms, {} candidate(s)", t.elapsed().as_secs_f64() * 1000.0, cands.len());
  assert!(cands.iter().any(|c| c.leaf == target), "requested credential must decompress");

  let t = Instant::now();
  let req = client.path_request(target, false).unwrap();
  println!("path request: {:.0} ms, {} bytes", t.elapsed().as_secs_f64() * 1000.0, req.len());
  let pr = wire::decode_path_request(cfg, &req).unwrap();
  let t = Instant::now();
  let resp = db.path(&pp, &pr);
  println!("path answer: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  let bytes = wire::encode_path_response(height, &resp);
  let t = Instant::now();
  let path = client.finish_path(&bytes).unwrap();
  println!("path decode: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  assert_eq!(path.root, db.root());
  let leaf = pirsona::merkle::leaf_hash(&entry(target).key.0, &entry(target).key.1).unwrap();
  assert_eq!(pirsona::merkle::DenseMerkleTree::root_from_path(height, target, &leaf, &path.elements), db.root());
}
