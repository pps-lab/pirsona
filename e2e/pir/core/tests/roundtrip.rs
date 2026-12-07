//! End to end at the test height: build a database, mutate it, run both rounds through the
//! wire codec, and check the path against the root with Poseidon.

use pop_pir::client::Client;
use pop_pir::config::{PirConfig, TEST_HEIGHT};
use pop_pir::database::{Entry, PirDatabase};
use pop_pir::merkle::{DenseMerkleTree, leaf_hash};
use pop_pir::wire;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::elliptic_curve::sec1::ToEncodedPoint;

struct Cred {
  id: Vec<u8>,
  sk: SigningKey,
  x: [u8; 32],
  y: [u8; 32],
}

fn cred(i: u32) -> Cred {
  let mut seed = [0u8; 32];
  seed[..4].copy_from_slice(&i.to_be_bytes());
  seed[31] = 1;
  let sk = SigningKey::from_bytes(&seed.into()).unwrap();
  let p = sk.verifying_key().to_encoded_point(false);
  Cred { id: format!("cred-{i}").into_bytes(), sk, x: p.x().unwrap()[..].try_into().unwrap(), y: p.y().unwrap()[..].try_into().unwrap() }
}

fn entry(leaf: u32, c: &Cred) -> Entry {
  Entry { leaf_index: leaf, credential_id: c.id.clone(), key: Some((c.x, c.y)) }
}

/// Runs both rounds for `c` at `leaf` against `db` and returns the path's root.
fn retrieve(cfg: &'static PirConfig, db: &PirDatabase, c: &Cred, expect_leaf: u32) -> [u8; 32] {
  let mut client = Client::new(cfg.height).unwrap();
  // The parameters alone carry what round 1 would carry inline.
  let early = wire::decode_params_request(cfg, &client.params_request()).unwrap();
  assert_eq!(early.param_id, client.param_id());
  let req = client.lookup_request(&c.id, true);
  let lr = wire::decode_lookup_request(cfg, &req).unwrap();
  assert_eq!(lr.pub_params.as_ref().unwrap(), &early.pub_params);
  assert!(wire::decode_lookup_request(cfg, &client.lookup_request(&c.id, false)).unwrap().pub_params.is_none());
  let pp = db.deserialize_pub_params(lr.pub_params.as_ref().unwrap());
  let resp = wire::encode_lookup_response(cfg.height, &db.lookup(&pp, &lr), cfg.cuckoo.entry_bytes());
  let candidates = client.finish_lookup(&resp).unwrap();
  assert!(!candidates.is_empty());
  let msg = b"authenticatorData||sha256(clientDataJSON)";
  let sig: Signature = c.sk.sign(msg);
  let chosen = Client::select_candidate(&candidates, msg, sig.to_der().as_bytes()).unwrap();
  assert_eq!(chosen.leaf, expect_leaf);
  assert_eq!((chosen.x, chosen.y), (c.x, c.y));

  let req = client.path_request(chosen.leaf, false).unwrap();
  let pr = wire::decode_path_request(cfg, &req).unwrap();
  assert!(pr.pub_params.is_none());
  let resp = wire::encode_path_response(cfg.height, &db.path(&pp, &pr));
  let path = client.finish_path(&resp).unwrap();
  assert_eq!(path.elements.len(), cfg.height as usize);
  assert_eq!(path.indices, (0..cfg.height).map(|i| ((chosen.leaf >> i) & 1) as u8).collect::<Vec<_>>());
  assert_eq!(path.epoch, db.epoch());
  let leaf = leaf_hash(&c.x, &c.y).unwrap();
  let recomputed = DenseMerkleTree::root_from_path(cfg.height, chosen.leaf, &leaf, &path.elements);
  assert_eq!(recomputed, path.root, "path does not hash to the served root");
  path.root
}

#[test]
fn lookup_then_path() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let creds: Vec<Cred> = (0..64).map(cred).collect();
  // Leaves with holes, one non-P-256 credential and the last leaf of the tree.
  let mut entries: Vec<Entry> = creds.iter().enumerate().map(|(i, c)| entry((i as u32) * 13 % cfg.leaves(), c)).collect();
  entries.push(Entry { leaf_index: 999, credential_id: b"ed25519-key".to_vec(), key: None });
  let mut db = PirDatabase::from_entries(cfg, entries.clone()).unwrap();
  assert_eq!(db.leaf_count(), 65);
  assert_eq!(db.epoch(), 0);

  let root0 = retrieve(cfg, &db, &creds[5], 5 * 13);
  assert_eq!(root0, db.root());

  // Mutations: a new credential, a removal, a re-key at an existing index.
  let newc = cred(1000);
  db.upsert(entry(1023, &newc)).unwrap();
  assert!(db.remove(3 * 13).unwrap());
  assert!(!db.remove(3 * 13).unwrap());
  let rekey = cred(2000);
  db.upsert(entry(7 * 13, &rekey)).unwrap();
  assert_eq!(db.epoch(), 3);
  assert_eq!(db.leaf_count(), 65);

  let root1 = retrieve(cfg, &db, &newc, 1023);
  assert_ne!(root0, root1);
  retrieve(cfg, &db, &rekey, 7 * 13);
  retrieve(cfg, &db, &creds[9], 9 * 13);

  // The removed and replaced credentials are gone from the keyword table.
  let mut client = Client::new(cfg.height).unwrap();
  for gone in [&creds[3], &creds[7]] {
    let req = client.lookup_request(&gone.id, true);
    let lr = wire::decode_lookup_request(cfg, &req).unwrap();
    let pp = db.deserialize_pub_params(lr.pub_params.as_ref().unwrap());
    let resp = wire::encode_lookup_response(cfg.height, &db.lookup(&pp, &lr), cfg.cuckoo.entry_bytes());
    let cands = client.finish_lookup(&resp).unwrap();
    let msg = b"m";
    let sig: Signature = gone.sk.sign(msg);
    assert!(Client::select_candidate(&cands, msg, sig.to_der().as_bytes()).is_err());
  }

  // The database equals one rebuilt from the same final entries.
  let mut final_entries: Vec<Entry> = entries.iter().filter(|e| e.leaf_index != 3 * 13 && e.leaf_index != 7 * 13).cloned().collect();
  final_entries.push(entry(1023, &newc));
  final_entries.push(entry(7 * 13, &rekey));
  let rebuilt = PirDatabase::from_entries(cfg, final_entries).unwrap();
  assert_eq!(rebuilt.root(), db.root());
  assert_eq!(rebuilt.leaf_count(), db.leaf_count());
}

#[test]
fn rejects_out_of_range_and_wrong_height() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let mut db = PirDatabase::empty(cfg);
  assert!(db.upsert(Entry { leaf_index: cfg.leaves(), credential_id: vec![1], key: None }).is_err());
  assert!(db.remove(cfg.leaves()).is_err());
  let mut client = Client::new(cfg.height).unwrap();
  assert!(client.path_request(cfg.leaves(), false).is_err());
  assert!(client.finish_lookup(&[]).is_err());
}
