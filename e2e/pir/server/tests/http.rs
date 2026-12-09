//! The service end to end over HTTP at the test height: snapshot, both PIR rounds through the
//! real client, cache consumption, deltas, auth and bad input.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use pir_server::state::{AppState, Settings};
use pop_pir::TEST_HEIGHT;
use pop_pir::client::Client;
use pop_pir::merkle::{DenseMerkleTree, leaf_hash};
use pop_pir::wire;
use tower::ServiceExt;

const TOKEN: &str = "test-token-test-token";
static TEST_HEIGHT_CFG: std::sync::OnceLock<&'static pop_pir::config::PirConfig> = std::sync::OnceLock::new();

fn parse_entry(line: &str) -> pop_pir::database::Entry {
  use base64::Engine;
  let v: serde_json::Value = serde_json::from_str(line).unwrap();
  let b = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).unwrap();
  pop_pir::database::Entry {
    leaf_index: v["leafIndex"].as_u64().unwrap() as u32,
    credential_id: b(v["credentialId"].as_str().unwrap()),
    key: Some((b(v["x"].as_str().unwrap()).try_into().unwrap(), b(v["y"].as_str().unwrap()).try_into().unwrap())),
  }
}

struct Cred {
  id: Vec<u8>,
  sk: SigningKey,
  x: [u8; 32],
  y: [u8; 32],
}

fn cred(i: u32) -> Cred {
  let mut seed = [0u8; 32];
  seed[..4].copy_from_slice(&i.to_be_bytes());
  seed[31] = 7;
  let sk = SigningKey::from_bytes(&seed.into()).unwrap();
  let p = sk.verifying_key().to_encoded_point(false);
  Cred { id: format!("id-{i}").into_bytes(), sk, x: p.x().unwrap()[..].try_into().unwrap(), y: p.y().unwrap()[..].try_into().unwrap() }
}

fn b64(b: &[u8]) -> String {
  use base64::Engine;
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn entry_line(leaf: u32, c: &Cred) -> String {
  format!(r#"{{"leafIndex":{leaf},"credentialId":"{}","x":"{}","y":"{}"}}"#, b64(&c.id), b64(&c.x), b64(&c.y))
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
  let resp = app.clone().oneshot(req).await.unwrap();
  let status = resp.status();
  let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec();
  (status, body)
}

fn internal(method: &str, path: &str, body: impl Into<Body>) -> Request<Body> {
  Request::builder().method(method).uri(path).header(header::AUTHORIZATION, format!("Bearer {TOKEN}")).header(header::CONTENT_TYPE, "application/json").body(body.into()).unwrap()
}

fn public(path: &str, body: Vec<u8>) -> Request<Body> {
  Request::builder().method("POST").uri(path).header(header::CONTENT_TYPE, "application/octet-stream").header(header::ORIGIN, "https://site.example").body(Body::from(body)).unwrap()
}

fn json(b: &[u8]) -> serde_json::Value {
  serde_json::from_slice(b).unwrap_or_else(|_| panic!("not json: {}", String::from_utf8_lossy(b)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_roundtrip() {
  let state = AppState::new(Settings::for_tests(TEST_HEIGHT)).unwrap();
  let app = pir_server::app(state.clone());

  // Not ready, and auth is enforced.
  let (s, b) = send(&app, Request::get("/v1/pir/info").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["ready"], false);
  let (s, _) = send(&app, Request::get("/internal/status").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::UNAUTHORIZED);
  let (s, _) = send(&app, Request::get("/internal/status").header(header::AUTHORIZATION, "Bearer wrong").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::UNAUTHORIZED);
  let mut client = Client::new(TEST_HEIGHT).unwrap();
  let c5 = cred(5);
  let (s, b) = send(&app, public("/v1/pir/lookup", client.lookup_request(&c5.id, true))).await;
  assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::NotReady);

  // Snapshot with a wrong root is refused; without a root it installs.
  let creds: Vec<Cred> = (0..40).map(cred).collect();
  let lines: Vec<String> = creds.iter().enumerate().map(|(i, c)| entry_line(i as u32 * 11, c)).collect();
  let body = format!("{{\"height\":{TEST_HEIGHT},\"count\":40,\"root\":\"0x{}\"}}\n{}\n", "00".repeat(32), lines.join("\n"));
  let (s, b) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::CONFLICT, "{}", String::from_utf8_lossy(&b));
  let body = format!("{{\"height\":{TEST_HEIGHT},\"count\":40}}\n{}\n", lines.join("\n"));
  let (s, b) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  let root0 = json(&b)["root"].as_str().unwrap().to_string();
  let (s, b) = send(&app, Request::get("/v1/pir/info").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["root"], root0);
  assert_eq!(json(&b)["leafCount"], 40);

  // Round 1 then round 2 through HTTP.
  let (s, b) = send(&app, public("/v1/pir/lookup", client.lookup_request(&c5.id, true))).await;
  assert_eq!(s, StatusCode::OK);
  let cands = client.finish_lookup(&b).unwrap();
  let msg = b"authData||clientDataHash";
  let sig: Signature = c5.sk.sign(msg);
  let chosen = Client::select_candidate(&cands, msg, sig.to_der().as_bytes()).unwrap();
  assert_eq!(chosen.leaf, 55);
  let (s, b) = send(&app, public("/v1/pir/path", client.path_request(55, false).unwrap())).await;
  assert_eq!(s, StatusCode::OK);
  let path = client.finish_path(&b).unwrap();
  assert_eq!(format!("0x{}", hex::encode(path.root)), root0);
  let leaf = leaf_hash(&c5.x, &c5.y).unwrap();
  assert_eq!(DenseMerkleTree::root_from_path(TEST_HEIGHT, 55, &leaf, &path.elements), path.root);

  // The parameters were consumed: a retry needs them again.
  let (s, b) = send(&app, public("/v1/pir/path", client.path_request(55, false).unwrap())).await;
  assert_eq!(s, StatusCode::GONE);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::UnknownParamId);
  let (s, b) = send(&app, public("/v1/pir/path", client.path_request(55, true).unwrap())).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(client.finish_path(&b).unwrap().root, path.root);
  assert_eq!(state.cache.lock().len(), 0);

  // Deltas: upsert, delete, status.
  let c99 = cred(99);
  let (s, b) = send(&app, internal("POST", "/internal/credentials", entry_line(1000, &c99))).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  let m = json(&b);
  assert_ne!(m["root"], root0);
  assert_eq!(m["epoch"], 1);
  assert_eq!(m["leafCount"], 41);
  let (s, b) = send(&app, internal("DELETE", "/internal/credentials/1000", Body::empty())).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["removed"], true);
  assert_eq!(json(&b)["root"], root0);
  let (s, b) = send(&app, internal("DELETE", "/internal/credentials/1000", Body::empty())).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["removed"], false);
  let (s, b) = send(&app, internal("DELETE", "/internal/credentials/5000", Body::empty())).await;
  assert_eq!(s, StatusCode::BAD_REQUEST, "{}", String::from_utf8_lossy(&b));
  let (s, b) = send(&app, internal("GET", "/internal/status", Body::empty())).await;
  assert_eq!(s, StatusCode::OK);
  let st = json(&b);
  assert_eq!(st["ready"], true);
  assert_eq!(st["epoch"], 2);
  assert_eq!(st["leafCount"], 40);

  // A non-P-256 credential keeps its index with an empty leaf.
  let (s, b) = send(&app, internal("POST", "/internal/credentials", r#"{"leafIndex":7,"credentialId":"AQID","x":null,"y":null}"#)).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  assert_eq!(json(&b)["leafCount"], 41);

  // A second snapshot with a small difference is applied in place (same root as a rebuild,
  // epoch keeps counting), and an identical one changes nothing.
  let mut lines2 = lines.clone();
  lines2.remove(3); // drop creds[3] (leaf 33)
  lines2.push(entry_line(1000, &cred(1000)));
  lines2.push(entry_line(7, &cred(7777))); // re-key leaf 7
  let body = format!("{{\"height\":{TEST_HEIGHT},\"count\":{}}}\n{}\n", lines2.len(), lines2.join("\n"));
  let (s, b) = send(&app, internal("PUT", "/internal/snapshot", body.clone())).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  let after = json(&b);
  let epoch_after = after["epoch"].as_u64().unwrap();
  assert!(epoch_after > 3);
  let (s, b) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["epoch"].as_u64().unwrap(), epoch_after, "identical snapshot must not change anything");
  assert_eq!(json(&b)["root"], after["root"]);
  {
    let guard = state.db.read();
    let db = guard.as_ref().unwrap();
    let fresh = pop_pir::database::PirDatabase::from_entries(TEST_HEIGHT_CFG.get_or_init(|| pop_pir::config::PirConfig::for_height(TEST_HEIGHT).unwrap()), lines2.iter().map(|l| parse_entry(l))).unwrap();
    assert_eq!(format!("0x{}", hex::encode(fresh.root())), after["root"].as_str().unwrap());
    assert_eq!(db.leaf_count(), fresh.leaf_count());
  }

  // Bad input.
  let (s, _) = send(&app, internal("POST", "/internal/credentials", r#"{"leafIndex":7,"credentialId":"AQID","x":"AA"}"#)).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  let (s, _) = send(&app, internal("POST", "/internal/credentials", "not json")).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  let (s, _) = send(&app, internal("PUT", "/internal/snapshot", "{\"height\":20}\n")).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  let (s, b) = send(&app, public("/v1/pir/lookup", b"VPIR garbage".to_vec())).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  assert!(wire::decode_error(&b).is_some());
  let mut req = client.lookup_request(&c5.id, true);
  req[6] = 20; // height byte
  let (s, b) = send(&app, public("/v1/pir/lookup", req)).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::HeightMismatch);
  let (s, b) = send(&app, public("/v1/pir/path", client.path_request(55, false).unwrap()[..100].to_vec())).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::Malformed);

  // CORS preflight for the browser.
  let (s, _) = send(&app, Request::options("/v1/pir/lookup").header(header::ORIGIN, "https://site.example").header("access-control-request-method", "POST").header("access-control-request-headers", "content-type").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_is_bounded() {
  let state = AppState::new(Settings::for_tests(TEST_HEIGHT)).unwrap();
  let app = pir_server::app(state.clone());
  let body = format!("{{\"height\":{TEST_HEIGHT}}}\n{}\n", entry_line(3, &cred(3)));
  let (s, _) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::OK);
  for _ in 0..6 {
    let mut c = Client::new(TEST_HEIGHT).unwrap();
    let (s, _) = send(&app, public("/v1/pir/lookup", c.lookup_request(b"whoever", true))).await;
    assert_eq!(s, StatusCode::OK);
  }
  assert_eq!(state.cache.lock().len(), 4);
  assert_eq!(state.cache.lock().evictions, 2);
}

/// Parameters uploaded ahead of time: round 1 without them finds them in the cache, round 2
/// consumes them; a lookup for parameters the service does not have gets HTTP 410.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn params_ahead_of_lookup() {
  let state = AppState::new(Settings::for_tests(TEST_HEIGHT)).unwrap();
  let app = pir_server::app(state.clone());
  let c3 = cred(3);
  let body = format!("{{\"height\":{TEST_HEIGHT}}}\n{}\n", entry_line(3, &c3));
  let (s, _) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::OK);

  let mut client = Client::new(TEST_HEIGHT).unwrap();
  let (s, b) = send(&app, public("/v1/pir/lookup", client.lookup_request(&c3.id, false))).await;
  assert_eq!(s, StatusCode::GONE);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::UnknownParamId);

  let (s, b) = send(&app, public("/v1/pir/params", client.params_request())).await;
  assert_eq!(s, StatusCode::NO_CONTENT, "{}", String::from_utf8_lossy(&b));
  assert!(b.is_empty());
  assert_eq!(state.cache.lock().len(), 1);
  let (s, b) = send(&app, public("/v1/pir/lookup", client.lookup_request(&c3.id, false))).await;
  assert_eq!(s, StatusCode::OK);
  let cands = client.finish_lookup(&b).unwrap();
  let msg = b"authData||clientDataHash";
  let sig: Signature = c3.sk.sign(msg);
  assert_eq!(Client::select_candidate(&cands, msg, sig.to_der().as_bytes()).unwrap().leaf, 3);
  assert_eq!(state.cache.lock().len(), 1, "round 1 keeps the parameters for round 2");
  let (s, b) = send(&app, public("/v1/pir/path", client.path_request(3, false).unwrap())).await;
  assert_eq!(s, StatusCode::OK);
  assert!(client.finish_path(&b).is_ok());
  assert_eq!(state.cache.lock().len(), 0);

  // A params message is checked like the others.
  let (s, b) = send(&app, public("/v1/pir/params", client.lookup_request(&c3.id, true))).await;
  assert_eq!(s, StatusCode::BAD_REQUEST);
  assert_eq!(wire::decode_error(&b).unwrap().code, wire::ErrorCode::Malformed);
  let (s, _) = send(&app, Request::options("/v1/pir/params").header(header::ORIGIN, "https://site.example").header("access-control-request-method", "POST").header("access-control-request-headers", "content-type").body(Body::empty()).unwrap()).await;
  assert_eq!(s, StatusCode::OK);
}

/// A synthetic fill at the n = 2 test height: the service builds the filled tree at start,
/// reports both roots, checks a snapshot's header root against the real entries, applies it in
/// place over the fill, and serves real lookups and paths that verify against the filled root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synthetic_fill_n2() {
  use pop_pir::TEST_HEIGHT_N2 as H;
  let mut settings = Settings::for_tests(H);
  settings.synthetic_fill = Some(u64::MAX);
  settings.synthetic_seed = 5;
  let state = AppState::new(settings).unwrap();
  let app = pir_server::app(state.clone());
  let cfg = state.cfg;
  assert_eq!(cfg.n(), 2);
  state.spawn_initial_fill();
  let info = loop {
    let (_, b) = send(&app, Request::get("/v1/pir/info").body(Body::empty()).unwrap()).await;
    let v = json(&b);
    if v["ready"] == true {
      break v;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
  };
  let leaves = cfg.leaves() as u64;
  assert_eq!(info["synthetic"], leaves);
  assert_eq!(info["leafCount"], leaves);
  assert_eq!(info["shape"]["n"], 2);
  assert_eq!(info["shape"]["itemBytes"], 8192);
  assert_eq!(info["shape"]["responseBytes"], 20480);
  assert_eq!(info["shape"]["stashSize"], 0);
  let empty_root = format!("0x{}", hex::encode(DenseMerkleTree::new(H).root()));
  assert_eq!(info["realRoot"], empty_root.as_str());
  assert_ne!(info["root"], info["realRoot"]);

  // Snapshot: the header root is Node's root over the real entries; a wrong one is refused.
  let creds: Vec<Cred> = (0..12).map(cred).collect();
  let lines: Vec<String> = creds.iter().enumerate().map(|(i, c)| entry_line(i as u32, c)).collect();
  let real: Vec<pop_pir::database::Entry> = lines.iter().map(|l| parse_entry(l)).collect();
  let node_root = format!("0x{}", hex::encode(pop_pir::database::PirDatabase::from_entries(cfg, real).unwrap().root()));
  let body = format!("{{\"height\":{H},\"count\":12,\"root\":\"0x{}\"}}\n{}\n", "11".repeat(32), lines.join("\n"));
  let (s, _) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::CONFLICT);
  let body = format!("{{\"height\":{H},\"count\":12,\"root\":\"{node_root}\"}}\n{}\n", lines.join("\n"));
  let (s, b) = send(&app, internal("PUT", "/internal/snapshot", body)).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  let m = json(&b);
  assert_eq!(m["realRoot"], node_root.as_str());
  assert_eq!(m["synthetic"], leaves - 12);
  assert_eq!(m["leafCount"], leaves);
  let (_, b) = send(&app, internal("GET", "/internal/status", Body::empty())).await;
  let st = json(&b);
  assert_eq!(st["realRoot"], node_root.as_str());
  assert_eq!(st["root"], m["root"]);
  assert_eq!(st["synthetic"], leaves - 12);
  let (_, b) = send(&app, Request::get("/v1/pir/info").body(Body::empty()).unwrap()).await;
  let info = json(&b);
  assert_eq!(info["root"], m["root"]);

  // Both rounds for a real credential; message sizes match the advertised shape.
  let c = &creds[7];
  let mut client = Client::new(H).unwrap();
  let req = client.lookup_request(&c.id, true);
  assert_eq!(req.len() as u64, info["shape"]["lookupRequestBytes"].as_u64().unwrap());
  let (s, b) = send(&app, public("/v1/pir/lookup", req)).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(b.len() as u64, info["shape"]["lookupResponseBytes"].as_u64().unwrap());
  let cands = client.finish_lookup(&b).unwrap();
  let msg = b"authData||clientDataHash";
  let sig: Signature = c.sk.sign(msg);
  assert_eq!(Client::select_candidate(&cands, msg, sig.to_der().as_bytes()).unwrap().leaf, 7);
  let req = client.path_request(7, false).unwrap();
  assert_eq!(req.len() as u64, info["shape"]["pathRequestBytesWithoutParams"].as_u64().unwrap());
  let (s, b) = send(&app, public("/v1/pir/path", req)).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(b.len() as u64, info["shape"]["pathResponseBytes"].as_u64().unwrap());
  let path = client.finish_path(&b).unwrap();
  assert_eq!(format!("0x{}", hex::encode(path.root)), info["root"].as_str().unwrap());
  let leaf = leaf_hash(&c.x, &c.y).unwrap();
  assert_eq!(DenseMerkleTree::root_from_path(H, 7, &leaf, &path.elements), path.root);

  // A new credential at the next index overwrites the synthetic leaf there.
  let c12 = cred(12);
  let (s, b) = send(&app, internal("POST", "/internal/credentials", entry_line(12, &c12))).await;
  assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
  let m2 = json(&b);
  assert_eq!(m2["synthetic"], leaves - 13);
  assert_eq!(m2["leafCount"], leaves);
  assert_ne!(m2["realRoot"], node_root.as_str());
  let (s, b) = send(&app, internal("DELETE", "/internal/credentials/12", Body::empty())).await;
  assert_eq!(s, StatusCode::OK);
  assert_eq!(json(&b)["realRoot"], node_root.as_str());
  assert_eq!(json(&b)["leafCount"], leaves - 1);
}
