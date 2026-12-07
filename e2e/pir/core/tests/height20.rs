//! Timings at the production height with a sizeable credential set. Ignored by default:
//!   cargo test --release -p pop-pir --features server --test height20 -- --ignored --nocapture
use pop_pir::client::Client;
use pop_pir::config::{PirConfig, PROD_HEIGHT};
use pop_pir::database::{Entry, PirDatabase};
use pop_pir::wire;
use std::time::Instant;

fn entry(i: u32) -> Entry {
  // Not real curve points, but valid field elements: enough to exercise hashing and packing.
  let mut x = [0u8; 32];
  let mut y = [0u8; 32];
  x[..4].copy_from_slice(&i.to_be_bytes());
  y[4..8].copy_from_slice(&i.to_be_bytes());
  x[31] = 1;
  y[31] = 2;
  Entry { leaf_index: i, credential_id: format!("cred-{i}").into_bytes(), key: Some((x, y)) }
}

#[test]
#[ignore]
fn timings() {
  let n: u32 = std::env::var("PIR_BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
  let cfg = PirConfig::for_height(PROD_HEIGHT).unwrap();
  let t = Instant::now();
  let mut db = PirDatabase::from_entries(cfg, (0..n).map(entry)).unwrap();
  println!("build: {n} entries in {:.1} s", t.elapsed().as_secs_f64());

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
  let mut client = Client::new(PROD_HEIGHT).unwrap();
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
  let bytes = wire::encode_lookup_response(PROD_HEIGHT, &resp, cfg.cuckoo.entry_bytes());
  let t = Instant::now();
  let cands = client.finish_lookup(&bytes).unwrap();
  println!("lookup decode: {:.0} ms, {} candidate(s)", t.elapsed().as_secs_f64() * 1000.0, cands.len());
  assert!(cands.iter().any(|c| c.leaf == target) || cands.is_empty(), "synthetic keys may not decompress");

  let t = Instant::now();
  let req = client.path_request(target, false).unwrap();
  println!("path request: {:.0} ms, {} bytes", t.elapsed().as_secs_f64() * 1000.0, req.len());
  let pr = wire::decode_path_request(cfg, &req).unwrap();
  let t = Instant::now();
  let resp = db.path(&pp, &pr);
  println!("path answer: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  let bytes = wire::encode_path_response(PROD_HEIGHT, &resp);
  let t = Instant::now();
  let path = client.finish_path(&bytes).unwrap();
  println!("path decode: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
  assert_eq!(path.root, db.root());
  let leaf = pop_pir::merkle::leaf_hash(&entry(target).key.unwrap().0, &entry(target).key.unwrap().1).unwrap();
  assert_eq!(pop_pir::merkle::DenseMerkleTree::root_from_path(PROD_HEIGHT, target, &leaf, &path.elements), db.root());
}
