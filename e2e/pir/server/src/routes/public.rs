//! The two PIR rounds, the early parameter upload, and a small info endpoint. Bodies are the
//! binary wire format.

use crate::routes::hex_root;
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use pop_pir::PirError;
use pop_pir::config::PirConfig;
use pop_pir::database::PirDatabase;
use pop_pir::wire::{self, ErrorCode};
use serde::Serialize;
use std::sync::Arc;
use std::time::Instant;
use tracing::{info, warn};

/// `GET /v1/pir/info`: readiness, the credential root and the
/// parameter shape so clients and logs can record what they ran against.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
  height: u8,
  ready: bool,
  /// Root of the served tree, the one paths verify against.
  root: Option<String>,
  /// With `PIR_FILL`: the root over Node's credentials alone, and the number of leaves filled to.
  #[serde(skip_serializing_if = "Option::is_none")]
  credential_root: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  fill: Option<u32>,
  leaf_count: usize,
  epoch: u64,
  shape: Shape,
}

/// Spiral and cuckoo parameters and the resulting message sizes, in bytes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shape {
  n: usize,
  nu_1: usize,
  nu_2: usize,
  poly_len: usize,
  item_bytes: usize,
  hashes_per_item: usize,
  num_items: usize,
  query_bytes: usize,
  setup_bytes: usize,
  response_bytes: usize,
  num_tables: u8,
  table_size: u32,
  bucket_size: u16,
  stash_size: u16,
  fingerprint_bits: u8,
  entry_bits: usize,
  buckets_per_item: usize,
  kpir_items: usize,
  tree_items: usize,
  sub_databases: usize,
  spiral_bytes: usize,
  /// Whole round 1 / round 2 request bodies with inline public parameters, and replies with an
  /// empty stash.
  lookup_request_bytes: usize,
  lookup_request_bytes_without_params: usize,
  path_request_bytes: usize,
  path_request_bytes_without_params: usize,
  lookup_response_bytes: usize,
  path_response_bytes: usize,
  params_request_bytes: usize,
}

pub fn shape(cfg: &PirConfig) -> Shape {
  let p = &cfg.spiral;
  let blobs = |count: usize, each: usize| 1 + count * (4 + each);
  let params = 4 + cfg.setup_bytes();
  let tables = cfg.cuckoo.num_tables as usize;
  let h = cfg.height as usize;
  Shape {
    n: p.n,
    nu_1: p.db_dim_1,
    nu_2: p.db_dim_2,
    poly_len: p.poly_len,
    item_bytes: cfg.item_bytes(),
    hashes_per_item: cfg.hashes_per_item(),
    num_items: cfg.num_items(),
    query_bytes: cfg.query_bytes(),
    setup_bytes: cfg.setup_bytes(),
    response_bytes: cfg.response_bytes(),
    num_tables: cfg.cuckoo.num_tables,
    table_size: cfg.cuckoo.table_size,
    bucket_size: cfg.cuckoo.bucket_size,
    stash_size: cfg.cuckoo.stash_size,
    fingerprint_bits: cfg.cuckoo.fingerprint_bits,
    entry_bits: cfg.cuckoo.entry_bits(),
    buckets_per_item: cfg.buckets_per_item(),
    kpir_items: cfg.kpir_items(),
    tree_items: cfg.tree_items(),
    sub_databases: cfg.sub_dbs(),
    spiral_bytes: cfg.spiral_bytes(),
    lookup_request_bytes: wire::HEADER_LEN + params + blobs(tables, cfg.query_bytes()),
    lookup_request_bytes_without_params: wire::HEADER_LEN + blobs(tables, cfg.query_bytes()),
    path_request_bytes: wire::HEADER_LEN + params + blobs(h, cfg.query_bytes()),
    path_request_bytes_without_params: wire::HEADER_LEN + blobs(h, cfg.query_bytes()),
    lookup_response_bytes: wire::HEADER_LEN + blobs(tables, cfg.response_bytes()) + 2,
    path_response_bytes: wire::HEADER_LEN + 32 + blobs(h, cfg.response_bytes()),
    params_request_bytes: wire::HEADER_LEN + params,
  }
}

pub async fn info(State(st): State<AppState>) -> axum::Json<Info> {
  let db = st.db.read();
  let filled = st.credential_root();
  axum::Json(Info {
    height: st.cfg.height,
    ready: db.is_some(),
    root: db.as_ref().map(|d| hex_root(&d.root())),
    credential_root: filled.as_ref().map(|f| f.0.clone()),
    fill: filled.as_ref().map(|f| f.1),
    leaf_count: db.as_ref().map_or(0, |d| d.leaf_count()),
    epoch: db.as_ref().map_or(0, |d| d.epoch()),
    shape: shape(st.cfg),
  })
}

fn octets(status: StatusCode, body: Vec<u8>) -> Response {
  let mut r = (status, body).into_response();
  r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
  r
}

fn error(height: u8, code: ErrorCode, msg: &str) -> Response {
  let status = match code {
    ErrorCode::BadHeader | ErrorCode::HeightMismatch | ErrorCode::Malformed => StatusCode::BAD_REQUEST,
    ErrorCode::UnknownParamId => StatusCode::GONE,
    ErrorCode::NotReady | ErrorCode::Overloaded => StatusCode::SERVICE_UNAVAILABLE,
    ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
  };
  let mut r = octets(status, wire::encode_error(height, code, msg));
  if code == ErrorCode::Overloaded {
    r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
  }
  r
}

fn wire_error(height: u8, e: PirError) -> Response {
  let code = match e {
    PirError::HeightMismatch { .. } => ErrorCode::HeightMismatch,
    PirError::Wire("bad magic") | PirError::Wire("unsupported version") | PirError::Wire("unknown message kind") => ErrorCode::BadHeader,
    _ => ErrorCode::Malformed,
  };
  error(height, code, &e.to_string())
}

enum Round {
  Lookup(wire::LookupRequest),
  Path(wire::PathRequest),
}

/// Runs a round on the blocking pool: deserializes the parameters once, answers all
/// sub-databases in the rayon pool, encodes the reply.
async fn run(st: AppState, round: Round, pub_params: Arc<Vec<u8>>, t0: Instant) -> Response {
  let height = st.cfg.height;
  let permit = match tokio::time::timeout(st.settings.queue_timeout, st.queries.clone().acquire_owned()).await {
    Ok(Ok(p)) => p,
    _ => {
      warn!("query queue timeout");
      return error(height, ErrorCode::Overloaded, "too many queries in flight");
    }
  };
  let db = st.db.clone();
  let pool = st.pool.clone();
  let cfg = st.cfg;
  let kind = match &round {
    Round::Lookup(_) => "lookup",
    Round::Path(_) => "path",
  };
  let queued = t0.elapsed();
  let result = tokio::task::spawn_blocking(move || {
    let _permit = permit;
    let guard = db.read();
    let Some(db): Option<&PirDatabase> = guard.as_ref() else {
      return Err(ErrorCode::NotReady);
    };
    let t1 = Instant::now();
    let pp = db.deserialize_pub_params(&pub_params);
    let deser = t1.elapsed();
    let t2 = Instant::now();
    let body = pool.install(|| match &round {
      Round::Lookup(r) => wire::encode_lookup_response(cfg.height, &db.lookup(&pp, r), cfg.cuckoo.entry_bytes()),
      Round::Path(r) => wire::encode_path_response(cfg.height, &db.path(&pp, r)),
    });
    Ok((body, deser, t2.elapsed()))
  })
  .await;
  match result {
    Ok(Ok((body, deser, answer))) => {
      let total = t0.elapsed();
      info!(kind, queued_ms = queued.as_millis(), deserialize_ms = deser.as_millis(), answer_ms = answer.as_millis(), total_ms = total.as_millis(), bytes = body.len(), "answered");
      let mut r = octets(StatusCode::OK, body);
      // The service's own split of the round, for the clients' latency metrics (exposed to
      // browsers by the CORS layer; Timing-Allow-Origin lets Resource Timing see the transfer).
      let timing = format!(
        "queued;dur={:.1}, deserialize;dur={:.1}, answer;dur={:.1}, total;dur={:.1}",
        queued.as_secs_f64() * 1e3,
        deser.as_secs_f64() * 1e3,
        answer.as_secs_f64() * 1e3,
        total.as_secs_f64() * 1e3
      );
      if let Ok(v) = HeaderValue::from_str(&timing) {
        r.headers_mut().insert("server-timing", v);
      }
      r.headers_mut().insert("timing-allow-origin", HeaderValue::from_static("*"));
      r
    }
    Ok(Err(code)) => error(height, code, "no snapshot installed yet"),
    Err(e) => {
      warn!(kind, "query task failed: {e}");
      error(height, ErrorCode::Malformed, "query rejected")
    }
  }
}

/// The public parameters ahead of round 1, so the slow upload overlaps the passkey prompt.
/// Cached under the client's `param_id` like round 1 caches them; nothing is computed.
pub async fn params(State(st): State<AppState>, body: Bytes) -> Response {
  let height = st.cfg.height;
  let req = match wire::decode_params_request(st.cfg, &body) {
    Ok(r) => r,
    Err(e) => return wire_error(height, e),
  };
  let bytes = req.pub_params.len();
  st.cache.lock().put(req.param_id, Arc::new(req.pub_params), Instant::now());
  info!(bytes, "parameters stored");
  let mut r = StatusCode::NO_CONTENT.into_response();
  r.headers_mut().insert("timing-allow-origin", HeaderValue::from_static("*"));
  r
}

pub async fn lookup(State(st): State<AppState>, body: Bytes) -> Response {
  let t0 = Instant::now();
  let height = st.cfg.height;
  let req = match wire::decode_lookup_request(st.cfg, &body) {
    Ok(r) => r,
    Err(e) => return wire_error(height, e),
  };
  // Round 1 keeps the parameters for round 2, whether they came inline or ahead of time.
  let pp = match req.pub_params.clone() {
    Some(p) => {
      let p = Arc::new(p);
      st.cache.lock().put(req.param_id, p.clone(), Instant::now());
      p
    }
    None => match st.cache.lock().get(&req.param_id, Instant::now()) {
      Some(p) => p,
      None => return error(height, ErrorCode::UnknownParamId, "public parameters not cached; send them with the lookup"),
    },
  };
  run(st, Round::Lookup(req), pp, t0).await
}

pub async fn path(State(st): State<AppState>, body: Bytes) -> Response {
  let t0 = Instant::now();
  let height = st.cfg.height;
  let req = match wire::decode_path_request(st.cfg, &body) {
    Ok(r) => r,
    Err(e) => return wire_error(height, e),
  };
  // Round 2 consumes the cached parameters; a retry must carry them again.
  let cached = st.cache.lock().take(&req.param_id);
  let pp = match (req.pub_params.clone(), cached) {
    (Some(p), _) => Arc::new(p),
    (None, Some(p)) => p,
    (None, None) => return error(height, ErrorCode::UnknownParamId, "public parameters not cached; resend them"),
  };
  run(st, Round::Path(req), pp, t0).await
}
