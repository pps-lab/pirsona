//! The stateful client for one presence check: Spiral key generation, the keyword-PIR round
//! that finds the credential's leaf and public key, and the TreePIR round that fetches its
//! Merkle path. One `Client` per check; reusing one across checks would link them.

use crate::client_decode::DecodeCtx;
use crate::coloring::{SubDbIdx, path_sub_indices};
use crate::config::{HASHES_PER_ITEM, PirConfig};
use crate::cuckoo::{Digest, cuckoo_hash, digest, fingerprint};
use crate::error::PirError;
use crate::kpir::{read_entry, unpack_standalone};
use crate::wire::{self, LookupRequest, ParamId, ParamsRequest, PathRequest};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use spiral_rs::client::Client as SpiralClient;

/// A key the keyword round returned whose fingerprint matched; usually exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
  pub leaf: u32,
  pub x: [u8; 32],
  pub y: [u8; 32],
}

/// Merkle path in the order the Vega prover takes it: `elements[0]` is the leaf's sibling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MerklePath {
  pub elements: Vec<[u8; 32]>,
  pub indices: Vec<u8>,
  pub root: [u8; 32],
  pub epoch: u64,
}

pub struct Client {
  cfg: &'static PirConfig,
  spiral: SpiralClient<'static>,
  decode: DecodeCtx,
  param_id: ParamId,
  pub_params: Vec<u8>,
  pending_lookup: Option<Digest>,
  pending_path: Option<(u32, Vec<SubDbIdx>)>,
}

fn random32() -> [u8; 32] {
  let mut b = [0u8; 32];
  getrandom::getrandom(&mut b).expect("no randomness source");
  b
}

impl Client {
  /// Generates the Spiral keys (the slow part: do it while the passkey prompt is open) and
  /// serializes the public parameters once.
  pub fn new(height: u8) -> Result<Self, PirError> {
    let cfg = PirConfig::for_height(height)?;
    let mut spiral = SpiralClient::init(&cfg.spiral);
    let seed = random32();
    let pub_params = spiral.generate_keys_from_seed(seed).serialize();
    let decode = DecodeCtx::new(cfg, seed);
    Ok(Client { cfg, spiral, decode, param_id: random32(), pub_params, pending_lookup: None, pending_path: None })
  }

  pub fn height(&self) -> u8 {
    self.cfg.height
  }

  pub fn param_id(&self) -> ParamId {
    self.param_id
  }

  /// The public parameters alone (`POST /v1/pir/params`), to upload ahead of round 1 as soon as
  /// a check looks likely. A round 1 sent without them afterwards refers to them by `param_id`.
  pub fn params_request(&self) -> Vec<u8> {
    wire::encode_params_request(self.cfg.height, &ParamsRequest { param_id: self.param_id, pub_params: self.pub_params.clone() })
  }

  /// Round 1 request for a raw credential id. `include_pub_params` carries the public parameters
  /// inline; `false` relies on an earlier `params_request` (HTTP 410 if the service no longer
  /// has them: send again with `true`).
  pub fn lookup_request(&mut self, credential_id: &[u8], include_pub_params: bool) -> Vec<u8> {
    let d = digest(credential_id);
    let cfg = self.cfg;
    let bpi = cfg.buckets_per_item();
    let queries = (0..cfg.cuckoo.num_tables as u32)
      .map(|t| {
        let bucket = cuckoo_hash(t, &d, cfg.cuckoo.table_size);
        self.spiral.generate_query(bucket as usize / bpi).serialize()
      })
      .collect();
    self.pending_lookup = Some(d);
    let pub_params = include_pub_params.then(|| self.pub_params.clone());
    wire::encode_lookup_request(cfg.height, &LookupRequest { param_id: self.param_id, pub_params, queries })
  }

  /// Decodes the round 1 response into the keys whose fingerprint matches ours, decompressed.
  /// Entries that do not decompress to a P-256 point are dropped (an empty slot can only match
  /// a credential whose fingerprint is zero).
  pub fn finish_lookup(&self, response: &[u8]) -> Result<Vec<Candidate>, PirError> {
    let d = self.pending_lookup.ok_or(PirError::State("lookup_request was not called"))?;
    let cfg = self.cfg;
    let resp = wire::decode_lookup_response(cfg, response)?;
    if resp.param_id != self.param_id {
      return Err(PirError::Wire("response is for another client"));
    }
    let cp = &cfg.cuckoo;
    let bpi = cfg.buckets_per_item();
    let want = fingerprint(&d, cp.fingerprint_bits);
    let mut raw: Vec<(u32, [u8; 33])> = Vec::new();
    for (t, table_resp) in resp.responses.iter().enumerate() {
      let bucket = cuckoo_hash(t as u32, &d, cp.table_size) as usize;
      let item = self.decode.decode(table_resp);
      let bucket_in_item = bucket % bpi;
      for idx in 0..cp.bucket_size as usize {
        let e = read_entry(cp, &item, bucket_in_item, idx);
        if e.fingerprint == want && !raw.contains(&(e.leaf, e.key)) {
          raw.push((e.leaf, e.key));
        }
      }
    }
    for s in &resp.stash {
      let e = unpack_standalone(cp, s);
      if e.fingerprint == want && !raw.contains(&(e.leaf, e.key)) {
        raw.push((e.leaf, e.key));
      }
    }
    Ok(raw.into_iter().filter_map(|(leaf, key)| decompress(&key).map(|(x, y)| Candidate { leaf, x, y })).collect())
  }

  /// Picks the candidate whose key verifies the assertion: `signed_message` is
  /// `authenticatorData || SHA-256(clientDataJSON)`, `signature` DER or raw `r || s`.
  pub fn select_candidate(candidates: &[Candidate], signed_message: &[u8], signature: &[u8]) -> Result<Candidate, PirError> {
    let sig = Signature::from_der(signature).or_else(|_| Signature::from_slice(signature)).map_err(|_| PirError::NoCandidate)?;
    for c in candidates {
      let mut sec1 = [0u8; 65];
      sec1[0] = 4;
      sec1[1..33].copy_from_slice(&c.x);
      sec1[33..].copy_from_slice(&c.y);
      if let Ok(vk) = VerifyingKey::from_sec1_bytes(&sec1)
        && vk.verify(signed_message, &sig).is_ok()
      {
        return Ok(*c);
      }
    }
    Err(PirError::NoCandidate)
  }

  /// Round 2 request for a leaf. `include_pub_params` re-sends the parameters, for a retry after
  /// the server consumed them (HTTP 410).
  pub fn path_request(&mut self, leaf: u32, include_pub_params: bool) -> Result<Vec<u8>, PirError> {
    let cfg = self.cfg;
    if leaf >= cfg.leaves() {
      return Err(PirError::IndexOutOfRange(leaf));
    }
    let subs = path_sub_indices(cfg.height, leaf);
    let mut by_color = vec![0u32; cfg.height as usize];
    for s in &subs {
      by_color[s.color as usize] = s.idx;
    }
    let queries = by_color.iter().map(|&idx| self.spiral.generate_query(idx as usize / HASHES_PER_ITEM).serialize()).collect();
    self.pending_path = Some((leaf, subs));
    let pub_params = include_pub_params.then(|| self.pub_params.clone());
    Ok(wire::encode_path_request(cfg.height, &PathRequest { param_id: self.param_id, pub_params, queries }))
  }

  /// Decodes the round 2 response into the path, leaf to root, with the direction bits.
  pub fn finish_path(&self, response: &[u8]) -> Result<MerklePath, PirError> {
    let (leaf, subs) = self.pending_path.as_ref().ok_or(PirError::State("path_request was not called"))?;
    let cfg = self.cfg;
    let resp = wire::decode_path_response(cfg, response)?;
    if resp.param_id != self.param_id {
      return Err(PirError::Wire("response is for another client"));
    }
    let mut elements: Vec<[u8; 32]> = subs
      .iter()
      .map(|s| {
        let item = self.decode.decode(&resp.responses[s.color as usize]);
        let at = (s.idx as usize % HASHES_PER_ITEM) * 32;
        item[at..at + 32].try_into().unwrap()
      })
      .collect();
    elements.reverse();
    let indices = (0..cfg.height).map(|i| ((leaf >> i) & 1) as u8).collect();
    Ok(MerklePath { elements, indices, root: resp.root, epoch: resp.epoch })
  }
}

/// Decompresses `x || parity` into affine coordinates; `None` if not on the curve.
pub fn decompress(key: &[u8; 33]) -> Option<([u8; 32], [u8; 32])> {
  let mut sec1 = [0u8; 33];
  sec1[0] = 2 | (key[32] & 1);
  sec1[1..].copy_from_slice(&key[..32]);
  let pk = p256::PublicKey::from_sec1_bytes(&sec1).ok()?;
  let point = pk.to_encoded_point(false);
  let x: [u8; 32] = point.x()?[..].try_into().ok()?;
  let y: [u8; 32] = point.y()?[..].try_into().ok()?;
  Some((x, y))
}

#[cfg(test)]
mod tests {
  use super::*;
  use p256::ecdsa::{SigningKey, signature::Signer};

  #[test]
  fn select_candidate_verifies_signatures() {
    let sk = SigningKey::from_bytes(&[7u8; 32].into()).unwrap();
    let vk = sk.verifying_key();
    let point = vk.to_encoded_point(false);
    let good = Candidate { leaf: 5, x: point.x().unwrap().as_slice().try_into().unwrap(), y: point.y().unwrap().as_slice().try_into().unwrap() };
    let other_sk = SigningKey::from_bytes(&[9u8; 32].into()).unwrap();
    let op = other_sk.verifying_key().to_encoded_point(false);
    let bad = Candidate { leaf: 6, x: op.x().unwrap().as_slice().try_into().unwrap(), y: op.y().unwrap().as_slice().try_into().unwrap() };
    let msg = b"authData||clientDataHash";
    let sig: Signature = sk.sign(msg);
    assert_eq!(Client::select_candidate(&[bad, good], msg, sig.to_der().as_bytes()).unwrap(), good);
    assert_eq!(Client::select_candidate(&[bad, good], msg, &sig.to_bytes()).unwrap(), good);
    assert!(Client::select_candidate(&[bad], msg, sig.to_der().as_bytes()).is_err());
    assert!(Client::select_candidate(&[good], b"other", sig.to_der().as_bytes()).is_err());
    // Compressed form round-trips through decompress.
    let mut key = [0u8; 33];
    key[..32].copy_from_slice(&good.x);
    key[32] = good.y[31] & 1;
    assert_eq!(decompress(&key), Some((good.x, good.y)));
    assert_eq!(decompress(&[0u8; 33]).is_some(), p256::PublicKey::from_sec1_bytes(&{ let mut s = [0u8; 33]; s[0] = 2; s }).is_ok());
  }
}
