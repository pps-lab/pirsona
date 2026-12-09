//! Measures a running pir-server end to end with the real client: installs a few real
//! credentials over the internal API (applied in place over a synthetic fill), then runs
//! round 1 and round 2 for one of them and a round 2 for a synthetic leaf, checking every path
//! against the root `/v1/pir/info` reports. Prints one JSON line per repetition.
//!
//!   PIR_ADMIN_TOKEN=... cargo run --release -p pir-server --example probe
//!
//! `PIR_URL` (127.0.0.1:8080, host:port), `PROBE_REAL` (16 real credentials), `PROBE_REPS` (3),
//! `PIR_SYNTHETIC_SEED` (the server's seed, to check a synthetic leaf's path).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use pop_pir::client::Client;
use pop_pir::merkle::{DenseMerkleTree, SparseMerkleTree, leaf_hash};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

struct Resp {
  status: u16,
  headers: String,
  body: Vec<u8>,
}

fn http(addr: &str, method: &str, path: &str, token: Option<&str>, body: &[u8]) -> Resp {
  let mut s = TcpStream::connect(addr).expect("connect");
  s.set_read_timeout(Some(Duration::from_secs(3600))).unwrap();
  let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
  let head = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n{auth}Content-Length: {}\r\n\r\n", body.len());
  s.write_all(head.as_bytes()).unwrap();
  s.write_all(body).unwrap();
  let mut buf = Vec::new();
  s.read_to_end(&mut buf).unwrap();
  let split = buf.windows(4).position(|w| w == b"\r\n\r\n").expect("no header end");
  let headers = String::from_utf8_lossy(&buf[..split]).into_owned();
  let status = headers.split(' ').nth(1).unwrap().parse().unwrap();
  let mut body = buf[split + 4..].to_vec();
  if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
    let mut out = Vec::new();
    let mut rest = &body[..];
    loop {
      let nl = rest.windows(2).position(|w| w == b"\r\n").unwrap();
      let len = usize::from_str_radix(std::str::from_utf8(&rest[..nl]).unwrap().trim(), 16).unwrap();
      if len == 0 {
        break;
      }
      out.extend_from_slice(&rest[nl + 2..nl + 2 + len]);
      rest = &rest[nl + 4 + len..];
    }
    body = out;
  }
  Resp { status, headers, body }
}

fn server_timing(r: &Resp) -> String {
  r.headers.lines().find(|l| l.to_ascii_lowercase().starts_with("server-timing:")).map(|l| l[14..].trim().to_string()).unwrap_or_default()
}

fn answer_ms(r: &Resp) -> f64 {
  server_timing(r).split(", ").find_map(|p| p.strip_prefix("answer;dur=")).and_then(|v| v.parse().ok()).unwrap_or(f64::NAN)
}

fn info(addr: &str) -> serde_json::Value {
  serde_json::from_slice(&http(addr, "GET", "/v1/pir/info", None, b"").body).unwrap()
}

fn main() {
  let addr = std::env::var("PIR_URL").unwrap_or_else(|_| "127.0.0.1:8080".into());
  let token = std::env::var("PIR_ADMIN_TOKEN").expect("PIR_ADMIN_TOKEN");
  let n_real: u32 = std::env::var("PROBE_REAL").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
  let reps: usize = std::env::var("PROBE_REPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
  let seed: u64 = std::env::var("PIR_SYNTHETIC_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(pop_pir::synthetic::DEFAULT_SEED);

  let t = Instant::now();
  let mut inf = info(&addr);
  while inf["ready"] != true {
    std::thread::sleep(Duration::from_secs(1));
    inf = info(&addr);
  }
  let height = inf["height"].as_u64().unwrap() as u8;
  eprintln!("ready after {:.1} s: {}", t.elapsed().as_secs_f64(), inf);

  // Real credentials at leaves 0..n_real, as Node would send them.
  let creds: Vec<(Vec<u8>, SigningKey, [u8; 32], [u8; 32])> = (0..n_real)
    .map(|i| {
      let mut s = [0u8; 32];
      s[..4].copy_from_slice(&i.to_be_bytes());
      s[31] = 3;
      let sk = SigningKey::from_bytes(&s.into()).unwrap();
      let p = sk.verifying_key().to_encoded_point(false);
      (format!("probe-{i}").into_bytes(), sk, p.x().unwrap()[..].try_into().unwrap(), p.y().unwrap()[..].try_into().unwrap())
    })
    .collect();
  let mut real = SparseMerkleTree::new(height);
  let mut lines = Vec::new();
  for (i, (id, _, x, y)) in creds.iter().enumerate() {
    real.set_leaf(i as u32, leaf_hash(x, y).unwrap());
    lines.push(format!(r#"{{"leafIndex":{i},"credentialId":"{}","x":"{}","y":"{}"}}"#, URL_SAFE_NO_PAD.encode(id), URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y)));
  }
  let real_root = format!("0x{}", hex::encode(real.root()));
  let body = format!("{{\"height\":{height},\"count\":{n_real},\"root\":\"{real_root}\"}}\n{}\n", lines.join("\n"));
  let t = Instant::now();
  let r = http(&addr, "PUT", "/internal/snapshot", Some(&token), body.as_bytes());
  assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
  eprintln!("snapshot ({n_real} real) in {:.0} ms: {}", t.elapsed().as_secs_f64() * 1e3, String::from_utf8_lossy(&r.body));
  let inf = info(&addr);
  assert_eq!(inf["realRoot"], real_root.as_str());
  let root = inf["root"].as_str().unwrap().to_string();

  for rep in 0..reps {
    let target = (rep as u32 * 5 + 3) % n_real;
    let (id, sk, x, y) = &creds[target as usize];
    let t = Instant::now();
    let mut client = Client::new(height).unwrap();
    let keygen = t.elapsed();
    let params = client.params_request();
    let t = Instant::now();
    let r = http(&addr, "POST", "/v1/pir/params", None, &params);
    assert_eq!(r.status, 204);
    let params_ms = t.elapsed().as_secs_f64() * 1e3;
    let req = client.lookup_request(id, false);
    let t = Instant::now();
    let r = http(&addr, "POST", "/v1/pir/lookup", None, &req);
    let lookup_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(r.status, 200, "{:?}", pop_pir::wire::decode_error(&r.body));
    let lookup_answer = answer_ms(&r);
    let lookup_timing = server_timing(&r);
    let lookup_resp_bytes = r.body.len();
    let t = Instant::now();
    let cands = client.finish_lookup(&r.body).unwrap();
    let msg = b"authenticatorData||clientDataHash";
    let sig: Signature = sk.sign(msg);
    let chosen = Client::select_candidate(&cands, msg, sig.to_der().as_bytes()).unwrap();
    let lookup_decode_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(chosen.leaf, target);
    assert_eq!((&chosen.x, &chosen.y), (x, y));

    let req = client.path_request(target, false).unwrap();
    let t = Instant::now();
    let r = http(&addr, "POST", "/v1/pir/path", None, &req);
    let path_ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(r.status, 200, "{:?}", pop_pir::wire::decode_error(&r.body));
    let path_answer = answer_ms(&r);
    let path_timing = server_timing(&r);
    let path_resp_bytes = r.body.len();
    let path = client.finish_path(&r.body).unwrap();
    assert_eq!(format!("0x{}", hex::encode(path.root)), root);
    assert_eq!(DenseMerkleTree::root_from_path(height, target, &leaf_hash(x, y).unwrap(), &path.elements), path.root, "real path");

    // A synthetic leaf: the last one, if the fill reached it.
    let synth = (1u32 << height) - 1 - rep as u32;
    let req = client.path_request(synth, true).unwrap();
    let r = http(&addr, "POST", "/v1/pir/path", None, &req);
    assert_eq!(r.status, 200);
    let sp = client.finish_path(&r.body).unwrap();
    let synth_ok = DenseMerkleTree::root_from_path(height, synth, &pop_pir::synthetic::leaf_hash(seed, synth), &sp.elements) == sp.root;

    println!(
      "{}",
      serde_json::json!({
        "height": height, "rep": rep, "keygenMs": keygen.as_secs_f64() * 1e3, "paramsUploadMs": params_ms,
        "lookupMs": lookup_ms, "lookupAnswerMs": lookup_answer, "lookupServerTiming": lookup_timing, "lookupResponseBytes": lookup_resp_bytes,
        "lookupDecodeMs": lookup_decode_ms, "candidates": cands.len(),
        "pathMs": path_ms, "pathAnswerMs": path_answer, "pathServerTiming": path_timing, "pathResponseBytes": path_resp_bytes,
        "syntheticPathVerifies": synth_ok, "root": root,
      })
    );
  }
  let st: serde_json::Value = serde_json::from_slice(&http(&addr, "GET", "/internal/status", Some(&token), b"").body).unwrap();
  println!("{}", serde_json::json!({ "status": st }));
}
