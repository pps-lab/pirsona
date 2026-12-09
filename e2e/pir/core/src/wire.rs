//! Binary framing for the two protocol rounds. Little-endian; every variable-length blob is a
//! `u32` length followed by the bytes.
//!
//! ```text
//! Header (48 B): "VPIR" | version u8 | kind u8 | height u8 | flags u8 | param_id [32] | epoch u64
//! ParamsReq    : pubparams blob
//! LookupReq    : [pubparams blob]? | n_tables u8 | n_tables × query blob
//! LookupResp   : n_tables u8 | n_tables × response blob | stash_len u16 | stash_len × entry
//! PathReq      : [pubparams blob]? | n_levels u8 | n_levels × query blob
//! PathResp     : root [32] | n_levels u8 | n_levels × response blob
//! Error        : code u16 | msg (u16 len)
//! ```
//!
//! Decoding validates every length against the height's parameters before any bytes reach
//! spiral-rs, whose own deserializers assert.

use crate::config::PirConfig;
use crate::error::PirError;

pub const MAGIC: &[u8; 4] = b"VPIR";
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 48;
pub const FLAG_PUBPARAMS: u8 = 1;
/// Largest message either side accepts. Round 1 with inline public parameters is the largest:
/// ~6.9 MB at height 20, ~8.4 MB at height 28 (504-polynomial public parameters at n = 2).
pub const MAX_MESSAGE: usize = 16 << 20;
const MAX_STASH: usize = 256;

pub type ParamId = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
  LookupReq = 1,
  LookupResp = 2,
  PathReq = 3,
  PathResp = 4,
  /// Public parameters alone, ahead of round 1 (`POST /v1/pir/params`); no response body.
  ParamsReq = 5,
  Error = 255,
}

impl Kind {
  fn from_u8(b: u8) -> Option<Kind> {
    Some(match b {
      1 => Kind::LookupReq,
      2 => Kind::LookupResp,
      3 => Kind::PathReq,
      4 => Kind::PathResp,
      5 => Kind::ParamsReq,
      255 => Kind::Error,
      _ => return None,
    })
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum ErrorCode {
  BadHeader = 1,
  HeightMismatch = 2,
  Malformed = 3,
  UnknownParamId = 4,
  NotReady = 5,
  Overloaded = 6,
  Internal = 7,
}

impl ErrorCode {
  pub fn from_u16(v: u16) -> Option<ErrorCode> {
    Some(match v {
      1 => ErrorCode::BadHeader,
      2 => ErrorCode::HeightMismatch,
      3 => ErrorCode::Malformed,
      4 => ErrorCode::UnknownParamId,
      5 => ErrorCode::NotReady,
      6 => ErrorCode::Overloaded,
      7 => ErrorCode::Internal,
      _ => return None,
    })
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
  pub kind: Kind,
  pub height: u8,
  pub flags: u8,
  pub param_id: ParamId,
  pub epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamsRequest {
  pub param_id: ParamId,
  pub pub_params: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupRequest {
  pub param_id: ParamId,
  pub pub_params: Option<Vec<u8>>,
  pub queries: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupResponse {
  pub param_id: ParamId,
  pub epoch: u64,
  pub responses: Vec<Vec<u8>>,
  pub stash: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRequest {
  pub param_id: ParamId,
  pub pub_params: Option<Vec<u8>>,
  pub queries: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathResponse {
  pub param_id: ParamId,
  pub epoch: u64,
  pub root: [u8; 32],
  pub responses: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorMessage {
  pub code: ErrorCode,
  pub message: String,
}

// ---------------------------------------------------------------- writing

struct Writer(Vec<u8>);

impl Writer {
  fn new(cap: usize) -> Self {
    Writer(Vec::with_capacity(cap))
  }
  fn header(&mut self, kind: Kind, height: u8, flags: u8, param_id: &ParamId, epoch: u64) {
    self.0.extend_from_slice(MAGIC);
    self.0.push(VERSION);
    self.0.push(kind as u8);
    self.0.push(height);
    self.0.push(flags);
    self.0.extend_from_slice(param_id);
    self.0.extend_from_slice(&epoch.to_le_bytes());
  }
  fn blob(&mut self, b: &[u8]) {
    self.0.extend_from_slice(&(b.len() as u32).to_le_bytes());
    self.0.extend_from_slice(b);
  }
  fn blobs(&mut self, v: &[Vec<u8>]) {
    self.0.push(v.len() as u8);
    for b in v {
      self.blob(b);
    }
  }
}

fn blobs_len(v: &[Vec<u8>]) -> usize {
  1 + v.iter().map(|b| 4 + b.len()).sum::<usize>()
}

pub fn encode_params_request(height: u8, r: &ParamsRequest) -> Vec<u8> {
  let mut w = Writer::new(HEADER_LEN + 4 + r.pub_params.len());
  w.header(Kind::ParamsReq, height, FLAG_PUBPARAMS, &r.param_id, 0);
  w.blob(&r.pub_params);
  w.0
}

pub fn encode_lookup_request(height: u8, r: &LookupRequest) -> Vec<u8> {
  let flags = if r.pub_params.is_some() { FLAG_PUBPARAMS } else { 0 };
  let mut w = Writer::new(HEADER_LEN + r.pub_params.as_ref().map_or(0, |p| 4 + p.len()) + blobs_len(&r.queries));
  w.header(Kind::LookupReq, height, flags, &r.param_id, 0);
  if let Some(p) = &r.pub_params {
    w.blob(p);
  }
  w.blobs(&r.queries);
  w.0
}

pub fn encode_lookup_response(height: u8, r: &LookupResponse, entry_bytes: usize) -> Vec<u8> {
  let mut w = Writer::new(HEADER_LEN + blobs_len(&r.responses) + 2 + r.stash.len() * entry_bytes);
  w.header(Kind::LookupResp, height, 0, &r.param_id, r.epoch);
  w.blobs(&r.responses);
  w.0.extend_from_slice(&(r.stash.len() as u16).to_le_bytes());
  for e in &r.stash {
    debug_assert_eq!(e.len(), entry_bytes);
    w.0.extend_from_slice(e);
  }
  w.0
}

pub fn encode_path_request(height: u8, r: &PathRequest) -> Vec<u8> {
  let flags = if r.pub_params.is_some() { FLAG_PUBPARAMS } else { 0 };
  let mut w = Writer::new(HEADER_LEN + r.pub_params.as_ref().map_or(0, |p| 4 + p.len()) + blobs_len(&r.queries));
  w.header(Kind::PathReq, height, flags, &r.param_id, 0);
  if let Some(p) = &r.pub_params {
    w.blob(p);
  }
  w.blobs(&r.queries);
  w.0
}

pub fn encode_path_response(height: u8, r: &PathResponse) -> Vec<u8> {
  let mut w = Writer::new(HEADER_LEN + 32 + blobs_len(&r.responses));
  w.header(Kind::PathResp, height, 0, &r.param_id, r.epoch);
  w.0.extend_from_slice(&r.root);
  w.blobs(&r.responses);
  w.0
}

pub fn encode_error(height: u8, code: ErrorCode, message: &str) -> Vec<u8> {
  let msg = message.as_bytes();
  let msg = &msg[..msg.len().min(u16::MAX as usize)];
  let mut w = Writer::new(HEADER_LEN + 4 + msg.len());
  w.header(Kind::Error, height, 0, &[0; 32], 0);
  w.0.extend_from_slice(&(code as u16).to_le_bytes());
  w.0.extend_from_slice(&(msg.len() as u16).to_le_bytes());
  w.0.extend_from_slice(msg);
  w.0
}

// ---------------------------------------------------------------- reading

struct Reader<'a> {
  data: &'a [u8],
  pos: usize,
}

impl<'a> Reader<'a> {
  fn take(&mut self, n: usize) -> Result<&'a [u8], PirError> {
    if self.data.len() - self.pos < n {
      return Err(PirError::Wire("truncated"));
    }
    let s = &self.data[self.pos..self.pos + n];
    self.pos += n;
    Ok(s)
  }
  fn u8(&mut self) -> Result<u8, PirError> {
    Ok(self.take(1)?[0])
  }
  fn u16(&mut self) -> Result<u16, PirError> {
    Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
  }
  fn u32(&mut self) -> Result<u32, PirError> {
    Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
  }
  fn u64(&mut self) -> Result<u64, PirError> {
    Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
  }
  /// A blob whose length must be exactly `expect`.
  fn blob_exact(&mut self, expect: usize) -> Result<Vec<u8>, PirError> {
    let len = self.u32()? as usize;
    if len != expect {
      return Err(PirError::Wire("blob has the wrong length"));
    }
    Ok(self.take(len)?.to_vec())
  }
  fn blobs_exact(&mut self, count: usize, each: usize) -> Result<Vec<Vec<u8>>, PirError> {
    let n = self.u8()? as usize;
    if n != count {
      return Err(PirError::Wire("wrong number of sub-database messages"));
    }
    (0..n).map(|_| self.blob_exact(each)).collect()
  }
  fn done(&self) -> Result<(), PirError> {
    if self.pos != self.data.len() {
      return Err(PirError::Wire("trailing bytes"));
    }
    Ok(())
  }
}

/// Parses and validates the header. `want_height` is this side's height.
pub fn decode_header(data: &[u8], want_height: u8) -> Result<Header, PirError> {
  if data.len() > MAX_MESSAGE {
    return Err(PirError::Wire("message too large"));
  }
  let mut r = Reader { data, pos: 0 };
  if r.take(4)? != MAGIC {
    return Err(PirError::Wire("bad magic"));
  }
  if r.u8()? != VERSION {
    return Err(PirError::Wire("unsupported version"));
  }
  let kind = Kind::from_u8(r.u8()?).ok_or(PirError::Wire("unknown message kind"))?;
  let height = r.u8()?;
  let flags = r.u8()?;
  let param_id: ParamId = r.take(32)?.try_into().unwrap();
  let epoch = r.u64()?;
  if kind != Kind::Error && height != want_height {
    return Err(PirError::HeightMismatch { got: height, want: want_height });
  }
  if flags & !FLAG_PUBPARAMS != 0 {
    return Err(PirError::Wire("unknown flags"));
  }
  Ok(Header { kind, height, flags, param_id, epoch })
}

fn body<'a>(data: &'a [u8], hdr: &Header, kind: Kind) -> Result<Reader<'a>, PirError> {
  if hdr.kind != kind {
    return Err(PirError::Wire("unexpected message kind"));
  }
  Ok(Reader { data, pos: HEADER_LEN })
}

fn pub_params(r: &mut Reader, hdr: &Header, cfg: &PirConfig) -> Result<Option<Vec<u8>>, PirError> {
  if hdr.flags & FLAG_PUBPARAMS != 0 { Ok(Some(r.blob_exact(cfg.setup_bytes())?)) } else { Ok(None) }
}

pub fn decode_params_request(cfg: &PirConfig, data: &[u8]) -> Result<ParamsRequest, PirError> {
  let hdr = decode_header(data, cfg.height)?;
  let mut r = body(data, &hdr, Kind::ParamsReq)?;
  let pub_params = pub_params(&mut r, &hdr, cfg)?.ok_or(PirError::Wire("params message without parameters"))?;
  r.done()?;
  Ok(ParamsRequest { param_id: hdr.param_id, pub_params })
}

pub fn decode_lookup_request(cfg: &PirConfig, data: &[u8]) -> Result<LookupRequest, PirError> {
  let hdr = decode_header(data, cfg.height)?;
  let mut r = body(data, &hdr, Kind::LookupReq)?;
  let pub_params = pub_params(&mut r, &hdr, cfg)?;
  let queries = r.blobs_exact(cfg.cuckoo.num_tables as usize, cfg.query_bytes())?;
  r.done()?;
  Ok(LookupRequest { param_id: hdr.param_id, pub_params, queries })
}

pub fn decode_lookup_response(cfg: &PirConfig, data: &[u8]) -> Result<LookupResponse, PirError> {
  let hdr = decode_header(data, cfg.height)?;
  let mut r = body(data, &hdr, Kind::LookupResp)?;
  let responses = r.blobs_exact(cfg.cuckoo.num_tables as usize, cfg.response_bytes())?;
  let stash_len = r.u16()? as usize;
  if stash_len > MAX_STASH {
    return Err(PirError::Wire("stash too large"));
  }
  let entry = cfg.cuckoo.entry_bytes();
  let stash = (0..stash_len).map(|_| r.take(entry).map(|e| e.to_vec())).collect::<Result<_, _>>()?;
  r.done()?;
  Ok(LookupResponse { param_id: hdr.param_id, epoch: hdr.epoch, responses, stash })
}

pub fn decode_path_request(cfg: &PirConfig, data: &[u8]) -> Result<PathRequest, PirError> {
  let hdr = decode_header(data, cfg.height)?;
  let mut r = body(data, &hdr, Kind::PathReq)?;
  let pub_params = pub_params(&mut r, &hdr, cfg)?;
  let queries = r.blobs_exact(cfg.height as usize, cfg.query_bytes())?;
  r.done()?;
  Ok(PathRequest { param_id: hdr.param_id, pub_params, queries })
}

pub fn decode_path_response(cfg: &PirConfig, data: &[u8]) -> Result<PathResponse, PirError> {
  let hdr = decode_header(data, cfg.height)?;
  let mut r = body(data, &hdr, Kind::PathResp)?;
  let root: [u8; 32] = r.take(32)?.try_into().unwrap();
  let responses = r.blobs_exact(cfg.height as usize, cfg.response_bytes())?;
  r.done()?;
  Ok(PathResponse { param_id: hdr.param_id, epoch: hdr.epoch, root, responses })
}

/// If `data` is an error message, returns it.
pub fn decode_error(data: &[u8]) -> Option<ErrorMessage> {
  let mut r = Reader { data, pos: 0 };
  if r.take(4).ok()? != MAGIC || r.u8().ok()? != VERSION || r.u8().ok()? != Kind::Error as u8 {
    return None;
  }
  r.pos = HEADER_LEN;
  let code = ErrorCode::from_u16(r.u16().ok()?)?;
  let len = r.u16().ok()? as usize;
  let message = String::from_utf8_lossy(r.take(len).ok()?).into_owned();
  Some(ErrorMessage { code, message })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::TEST_HEIGHT;

  fn cfg() -> &'static PirConfig {
    PirConfig::for_height(TEST_HEIGHT).unwrap()
  }

  fn queries(n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|i| vec![i as u8; cfg().query_bytes()]).collect()
  }

  #[test]
  fn roundtrips() {
    let c = cfg();
    let id = [7u8; 32];
    let lr = LookupRequest { param_id: id, pub_params: Some(vec![1; c.setup_bytes()]), queries: queries(11) };
    assert_eq!(decode_lookup_request(c, &encode_lookup_request(c.height, &lr)).unwrap(), lr);
    let lr2 = LookupRequest { pub_params: None, ..lr.clone() };
    assert_eq!(decode_lookup_request(c, &encode_lookup_request(c.height, &lr2)).unwrap(), lr2);
    let pr0 = ParamsRequest { param_id: id, pub_params: vec![3; c.setup_bytes()] };
    let enc = encode_params_request(c.height, &pr0);
    assert_eq!(decode_params_request(c, &enc).unwrap(), pr0);
    assert!(decode_lookup_request(c, &enc).is_err());
    assert!(decode_params_request(c, &encode_lookup_request(c.height, &lr)).is_err());
    let mut no_flag = enc.clone();
    no_flag[7] = 0; // flags: the parameters are mandatory here
    assert!(decode_params_request(c, &no_flag).is_err());
    let eb = c.cuckoo.entry_bytes();
    let resp = LookupResponse {
      param_id: id,
      epoch: 42,
      responses: (0..11).map(|i| vec![i as u8; c.response_bytes()]).collect(),
      stash: vec![vec![9; eb], vec![8; eb]],
    };
    assert_eq!(decode_lookup_response(c, &encode_lookup_response(c.height, &resp, eb)).unwrap(), resp);
    let pr = PathRequest { param_id: id, pub_params: None, queries: queries(c.height as usize) };
    assert_eq!(decode_path_request(c, &encode_path_request(c.height, &pr)).unwrap(), pr);
    let presp = PathResponse { param_id: id, epoch: 3, root: [5; 32], responses: (0..c.height).map(|_| vec![2; c.response_bytes()]).collect() };
    assert_eq!(decode_path_response(c, &encode_path_response(c.height, &presp)).unwrap(), presp);
    let e = encode_error(c.height, ErrorCode::NotReady, "no snapshot yet");
    assert_eq!(decode_error(&e), Some(ErrorMessage { code: ErrorCode::NotReady, message: "no snapshot yet".into() }));
    assert_eq!(decode_error(&encode_path_response(c.height, &presp)), None);
  }

  #[test]
  fn rejects_bad_input() {
    let c = cfg();
    let id = [1u8; 32];
    let good = encode_path_request(c.height, &PathRequest { param_id: id, pub_params: None, queries: queries(c.height as usize) });
    assert!(decode_path_request(c, &good[..good.len() - 1]).is_err());
    let mut extra = good.clone();
    extra.push(0);
    assert!(decode_path_request(c, &extra).is_err());
    let mut wrong_height = good.clone();
    wrong_height[6] = 20;
    assert!(matches!(decode_path_request(c, &wrong_height), Err(PirError::HeightMismatch { got: 20, want: 10 })));
    let mut wrong_kind = good.clone();
    wrong_kind[5] = Kind::LookupReq as u8;
    assert!(decode_path_request(c, &wrong_kind).is_err());
    assert!(decode_lookup_request(c, &good).is_err());
    let short = encode_path_request(c.height, &PathRequest { param_id: id, pub_params: None, queries: queries(3) });
    assert!(decode_path_request(c, &short).is_err());
    let mut bad_len = good.clone();
    bad_len[HEADER_LEN + 1] = 1; // first query blob length
    assert!(decode_path_request(c, &bad_len).is_err());
    assert!(decode_header(&[], c.height).is_err());
    assert!(decode_header(b"NOPE", c.height).is_err());
  }
}
