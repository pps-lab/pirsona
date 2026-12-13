//! End to end at the test heights (n = 1 and n = 2): build a database, mutate it, run both
//! rounds through the wire codec, and check the path against the root with Poseidon.

use pirsona::client::Client;
use pirsona::config::{PirConfig, TEST_HEIGHT, TEST_HEIGHT_N2};
use pirsona::database::{Entry, PirDatabase};
use pirsona::merkle::{DenseMerkleTree, leaf_hash};
use pirsona::wire;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use rayon::prelude::*;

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
  Entry { leaf_index: leaf, credential_id: c.id.clone(), key: (c.x, c.y) }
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
  for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
    lookup_then_path_at(h);
  }
}

fn lookup_then_path_at(height: u8) {
  let cfg = PirConfig::for_height(height).unwrap();
  let last = cfg.leaves() - 1;
  let creds: Vec<Cred> = (0..64).map(cred).collect();
  // Credentials at nonconsecutive leaf indices.
  let entries: Vec<Entry> = creds.iter().enumerate().map(|(i, c)| entry((i as u32) * 13 % cfg.leaves(), c)).collect();
  let mut db = PirDatabase::from_entries(cfg, entries.clone()).unwrap();
  assert_eq!(db.leaf_count(), 64);
  assert_eq!(db.epoch(), 0);

  let root0 = retrieve(cfg, &db, &creds[5], 5 * 13);
  assert_eq!(root0, db.root());

  // Mutations: a new credential, a removal, a re-key at an existing index.
  let newc = cred(1000);
  db.upsert(entry(last, &newc)).unwrap();
  assert!(db.remove(3 * 13).unwrap());
  assert!(!db.remove(3 * 13).unwrap());
  let rekey = cred(2000);
  db.upsert(entry(7 * 13, &rekey)).unwrap();
  assert_eq!(db.epoch(), 3);
  assert_eq!(db.leaf_count(), 64);

  let root1 = retrieve(cfg, &db, &newc, last);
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
  final_entries.push(entry(last, &newc));
  final_entries.push(entry(7 * 13, &rekey));
  let rebuilt = PirDatabase::from_entries(cfg, final_entries).unwrap();
  assert_eq!(rebuilt.root(), db.root());
  assert_eq!(rebuilt.leaf_count(), db.leaf_count());
}

#[test]
fn rejects_out_of_range_and_wrong_height() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let mut db = PirDatabase::empty(cfg);
  assert!(db.upsert(entry(cfg.leaves(), &cred(1))).is_err());
  assert!(db.remove(cfg.leaves()).is_err());
  let mut client = Client::new(cfg.height).unwrap();
  assert!(client.path_request(cfg.leaves(), false).is_err());
  assert!(client.finish_lookup(&[]).is_err());
}

/// Rescaling: a database grown from height 10 to 11 to 12 (the last step also changes Spiral's
/// n from 1 to 2) serves every credential at its old leaf index, and its tree and root are
/// the ones a database built at the new height from the same entries has.
#[test]
fn grow_matches_a_fresh_build() {
  let creds: Vec<Cred> = (0..40).map(cred).collect();
  let entries = || creds.iter().enumerate().map(|(i, c)| entry(i as u32 * 7, c));
  {
    let mut db = PirDatabase::from_entries(PirConfig::for_height(TEST_HEIGHT).unwrap(), entries()).unwrap();
    let leaves = db.leaf_count();
    for height in [11, TEST_HEIGHT_N2] {
      let epoch = db.epoch();
      db.grow().unwrap();
      let cfg = PirConfig::for_height(height).unwrap();
      assert_eq!(db.cfg().height, height);
      assert_eq!(db.epoch(), epoch + 1);
      assert_eq!(db.leaf_count(), leaves);
      let old_leaves = 1u32 << TEST_HEIGHT;
      let expected = PirDatabase::from_entries(cfg, entries()).unwrap();
      assert_eq!(db.root(), expected.root(), "height {height}");
      for i in [0usize, 13, 39] {
        assert_eq!(retrieve(cfg, &db, &creds[i], i as u32 * 7), db.root());
      }
      // Still a working database: updates land in the rebuilt sub-databases.
      let extra = cred(1000 + height as u32);
      db.upsert(entry(old_leaves + 3, &extra)).unwrap();
      assert_eq!(retrieve(cfg, &db, &extra, old_leaves + 3), db.root());
      assert!(db.remove(old_leaves + 3).unwrap());
      assert_eq!(db.root(), expected.root());
    }
  }
}

/// A fully occupied database uses the same entry storage, mutations and PIR path as a sparse one.
#[test]
fn full_database_replacement_and_removal() {
  for height in [TEST_HEIGHT, TEST_HEIGHT_N2] {
    let cfg = PirConfig::for_height(height).unwrap();
    let creds: Vec<Cred> = (0..cfg.leaves()).map(cred).collect();
    let mut entries: Vec<Entry> = creds.iter().enumerate().map(|(i, c)| entry(i as u32, c)).collect();
    let mut db = PirDatabase::from_entries(cfg, entries.clone()).unwrap();
    assert_eq!(db.leaf_count(), cfg.leaves() as usize);
    retrieve(cfg, &db, creds.last().unwrap(), cfg.leaves() - 1);
    let replacement = cred(cfg.leaves() + 1);
    db.upsert(entry(1, &replacement)).unwrap();
    assert_eq!(db.leaf_count(), cfg.leaves() as usize);
    retrieve(cfg, &db, &replacement, 1);
    assert!(db.remove(2).unwrap());
    assert!(!db.remove(2).unwrap());
    entries[1] = entry(1, &replacement);
    entries.remove(2);
    let rebuilt = PirDatabase::from_entries(cfg, entries.clone()).unwrap();
    assert_eq!(db.root(), rebuilt.root());
    assert!(db.diff(&entries).is_empty());
    assert_eq!(db.leaf_count(), entries.len());
  }
}

#[test]
fn snapshot_bookkeeping_uses_cuckoo_entries() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let creds: Vec<_> = (0..5).map(cred).collect();
  let initial = vec![entry(1, &creds[0]), entry(7, &creds[1]), entry(13, &creds[2])];
  let mut db = PirDatabase::from_entries(cfg, initial.clone()).unwrap();
  assert!(db.diff(&initial).is_empty());
  let mut wanted = vec![entry(1, &creds[3]), entry(19, &creds[1]), entry(29, &creds[4])];
  let diff = db.diff(&wanted);
  assert_eq!(diff.removals, vec![7, 13]);
  assert_eq!(diff.upserts.len(), 3);
  db.apply_diff(diff).unwrap();
  assert_eq!(db.root(), PirDatabase::from_entries(cfg, wanted.clone()).unwrap().root());
  assert_eq!(db.leaf_count(), wanted.len());
  assert!(db.diff(&wanted).is_empty());
  db.upsert(entry(31, &creds[3])).unwrap();
  wanted[0].leaf_index = 31;
  assert_eq!(db.root(), PirDatabase::from_entries(cfg, wanted.clone()).unwrap().root());
  assert_eq!(db.leaf_count(), wanted.len());
  assert!(!db.remove(1).unwrap());
  assert!(db.diff(&wanted).is_empty());
}

#[test]
fn invalid_keys_are_rejected_before_mutation() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let invalid = Entry { leaf_index: 1, credential_id: vec![1], key: ([0;32], [0;32]) };
  assert!(matches!(PirDatabase::from_entries(cfg, [invalid.clone()]), Err(pirsona::PirError::InvalidKey)));
  let valid = entry(1, &cred(1));
  assert!(matches!(PirDatabase::from_entries(cfg, [valid.clone(), valid.clone()]), Err(pirsona::PirError::State(_))));
  let mut db = PirDatabase::from_entries(cfg, [valid]).unwrap();
  let root = db.root();
  assert!(matches!(db.upsert(invalid), Err(pirsona::PirError::InvalidKey)));
  assert_eq!(db.root(), root);
  assert_eq!(db.leaf_count(), 1);
  assert_eq!(db.epoch(), 0);
}

#[test]
fn parallel_input_preserves_leaf_identity() {
  let creds: Vec<_> = (0..128).map(cred).collect();
  let entries: Vec<_> = creds.iter().enumerate().map(|(i, c)| entry(i as u32 * 5 + 1, c)).collect();
  let wanted: Vec<_> = entries.iter().filter(|e| e.leaf_index % 7 != 0).cloned().collect();
  for height in [TEST_HEIGHT, TEST_HEIGHT_N2] {
    let cfg = PirConfig::for_height(height).unwrap();
    let hashes: Vec<_> = wanted.iter().map(|e| (e.leaf_index, leaf_hash(&e.key.0, &e.key.1).unwrap())).collect();
    let root = DenseMerkleTree::from_leaves(height, &hashes).root();
    assert_eq!(PirDatabase::from_entries(cfg, wanted.clone()).unwrap().root(), root);
    for threads in [1, 12] {
      let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
      // filter deliberately supplies a non-indexed parallel iterator.
      let mut db = pool.install(|| PirDatabase::from_par_entries(cfg,
        entries.clone().into_par_iter().filter(|e| e.leaf_index % 7 != 0)).unwrap());
      assert_eq!(db.root(), root);
      assert_eq!(db.leaf_count(), wanted.len());
      assert!(db.diff(&wanted).is_empty());
      for e in &wanted { assert!(db.remove(e.leaf_index).unwrap()); }
      assert_eq!(db.leaf_count(), 0);
      assert_eq!(db.root(), DenseMerkleTree::new(height).root());
    }
  }
}

#[test]
fn parallel_input_rejects_invalid_entries() {
  let cfg = PirConfig::for_height(TEST_HEIGHT).unwrap();
  let valid = entry(1, &cred(1));
  let invalid = Entry { key: ([0;32], [0;32]), ..valid.clone() };
  assert!(matches!(PirDatabase::from_par_entries(cfg, vec![invalid]), Err(pirsona::PirError::InvalidKey)));
  assert!(matches!(PirDatabase::from_par_entries(cfg, vec![valid.clone(), valid.clone()]), Err(pirsona::PirError::State(_))));
  assert!(matches!(PirDatabase::from_par_entries(cfg, vec![Entry { leaf_index: cfg.leaves(), ..valid }]), Err(pirsona::PirError::IndexOutOfRange(_))));
}
