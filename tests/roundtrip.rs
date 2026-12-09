//! End to end at the test heights (n = 1 and n = 2): build a database, mutate it, run both
//! rounds through the wire codec, and check the path against the root with Poseidon; then the
//! same with a synthetic fill.

use zk_passkeys::client::Client;
use zk_passkeys::config::{PirConfig, TEST_HEIGHT, TEST_HEIGHT_N2};
use zk_passkeys::database::SyntheticFill;
use zk_passkeys::database::{Entry, PirDatabase};
use zk_passkeys::merkle::{DenseMerkleTree, leaf_hash};
use zk_passkeys::wire;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};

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
  for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
    lookup_then_path_at(h);
  }
}

fn lookup_then_path_at(height: u8) {
  let cfg = PirConfig::for_height(height).unwrap();
  let last = cfg.leaves() - 1;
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
  db.upsert(entry(last, &newc)).unwrap();
  assert!(db.remove(3 * 13).unwrap());
  assert!(!db.remove(3 * 13).unwrap());
  let rekey = cred(2000);
  db.upsert(entry(7 * 13, &rekey)).unwrap();
  assert_eq!(db.epoch(), 3);
  assert_eq!(db.leaf_count(), 65);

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

/// A filled tree: real credentials stay findable at their indices, synthetic leaves have paths
/// that hash to the served root, `real_root` is the root without the fill, and upserts/removes
/// over synthetic leaves work.
#[test]
fn synthetic_fill() {
  for h in [TEST_HEIGHT, TEST_HEIGHT_N2] {
    let cfg = PirConfig::for_height(h).unwrap();
    let n = cfg.leaves();
    let creds: Vec<Cred> = (0..20).map(cred).collect();
    let entries: Vec<Entry> = creds.iter().enumerate().map(|(i, c)| entry(i as u32 * 3, c)).collect();
    let plain = PirDatabase::from_entries(cfg, entries.clone()).unwrap();
    let seed = 99;
    let mut db = PirDatabase::from_entries_with_fill(cfg, entries.clone(), Some(SyntheticFill { target: n as u64, seed })).unwrap();
    assert_eq!(db.leaf_count(), n as usize);
    assert_eq!(db.synthetic_count(), n as usize - 20);
    assert_eq!(db.stash_len(), 0);
    assert_eq!(db.real_root(), plain.root());
    assert_ne!(db.root(), plain.root());
    // Real credentials at their indices, through real Spiral encryption.
    retrieve(cfg, &db, &creds[4], 12);
    retrieve(cfg, &db, &creds[19], 57);
    // A synthetic leaf's path verifies against the filled root.
    check_synthetic_path(cfg, &db, seed, n - 1);
    check_synthetic_path(cfg, &db, seed, 1);
    // An upsert over a synthetic leaf replaces it; removing a synthetic leaf empties it.
    let newc = cred(500);
    let before = db.leaf_count();
    db.upsert(entry(60, &newc)).unwrap();
    assert_eq!(db.leaf_count(), before);
    assert_eq!(db.synthetic_count(), n as usize - 21);
    retrieve(cfg, &db, &newc, 60);
    assert!(db.remove(n - 2).unwrap());
    assert!(!db.remove(n - 2).unwrap());
    assert_eq!(db.leaf_count(), before - 1);
    check_synthetic_path(cfg, &db, seed, n - 1);
    let mut with_new = entries.clone();
    with_new.push(entry(60, &newc));
    assert_eq!(db.real_root(), PirDatabase::from_entries(cfg, with_new).unwrap().root());
    assert!(db.remove(0).unwrap());
    assert_eq!(db.diff(&entries).removals, vec![60]);

    // A partial fill takes the highest free leaves.
    let part = PirDatabase::from_entries_with_fill(cfg, entries.clone(), Some(SyntheticFill { target: 100, seed })).unwrap();
    assert_eq!(part.leaf_count(), 100);
    assert_eq!(part.synthetic_count(), 80);
    assert_eq!(part.tree().leaf(n - 80), zk_passkeys::synthetic::leaf_hash(seed, n - 80));
    assert_eq!(part.tree().leaf(n - 81), zk_passkeys::merkle::EMPTY_LEAF);
    check_synthetic_path(cfg, &part, seed, n - 1);
  }
}

fn check_synthetic_path(cfg: &'static PirConfig, db: &PirDatabase, seed: u64, leaf: u32) {
  let mut client = Client::new(cfg.height).unwrap();
  let req = client.path_request(leaf, true).unwrap();
  let pr = wire::decode_path_request(cfg, &req).unwrap();
  let pp = db.deserialize_pub_params(pr.pub_params.as_ref().unwrap());
  let path = client.finish_path(&wire::encode_path_response(cfg.height, &db.path(&pp, &pr))).unwrap();
  assert_eq!(path.root, db.root());
  let lh = zk_passkeys::synthetic::leaf_hash(seed, leaf);
  assert_eq!(DenseMerkleTree::root_from_path(cfg.height, leaf, &lh, &path.elements), db.root(), "synthetic leaf {leaf}");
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

/// Rescaling: a database grown from height 10 to 11 to 12 (the last step also changes Spiral's
/// n from 1 to 2) serves every credential at its old leaf index, and its tree and real root are
/// the ones a database built at the new height from the same entries has.
#[test]
fn grow_matches_a_fresh_build() {
  let creds: Vec<Cred> = (0..40).map(cred).collect();
  let entries = || creds.iter().enumerate().map(|(i, c)| entry(i as u32 * 7, c));
  let seed = 11;
  for fill in [None, Some(SyntheticFill { target: 600, seed })] {
    let mut db = PirDatabase::from_entries_with_fill(PirConfig::for_height(TEST_HEIGHT).unwrap(), entries(), fill).unwrap();
    let (leaves, synthetic) = (db.leaf_count(), db.synthetic_count());
    for height in [11, TEST_HEIGHT_N2] {
      let epoch = db.epoch();
      db.grow().unwrap();
      let cfg = PirConfig::for_height(height).unwrap();
      assert_eq!(db.cfg().height, height);
      assert_eq!(db.epoch(), epoch + 1);
      assert_eq!((db.leaf_count(), db.synthetic_count()), (leaves, synthetic));
      let old_leaves = 1u32 << TEST_HEIGHT;
      let expected = DenseMerkleTree::from_leaf_fn(height, |l| {
        if l % 7 == 0 && l / 7 < 40 {
          leaf_hash(&creds[(l / 7) as usize].x, &creds[(l / 7) as usize].y).unwrap()
        } else if fill.is_some() && l < old_leaves && l >= old_leaves - synthetic as u32 {
          zk_passkeys::synthetic::leaf_hash(seed, l)
        } else {
          zk_passkeys::merkle::EMPTY_LEAF
        }
      });
      assert_eq!(db.root(), expected.root(), "height {height}");
      assert_eq!(db.real_root(), PirDatabase::from_entries(cfg, entries()).unwrap().root(), "height {height}");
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
