//! The two PIR rounds, the early parameter upload, and a small info endpoint. Bodies are the
//! binary wire format.

use crate::routes::hex_root;
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use pop_pir::PirError;
use pop_pir::database::PirDatabase;
use pop_pir::wire::{self, ErrorCode};
use serde::Serialize;
use std::sync::Arc;
use std::time::Instant;
use tracing::{info, warn};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
  height: u8,
  ready: bool,
  root: Option<String>,
  leaf_count: usize,
  epoch: u64,
}

pub async fn info(State(st): State<AppState>) -> axum::Json<Info> {
  let db = st.db.read();
  axum::Json(Info {
    height: st.cfg.height,
    ready: db.is_some(),
    root: db.as_ref().map(|d| hex_root(&d.root())),
    leaf_count: db.as_ref().map_or(0, |d| d.leaf_count()),
    epoch: db.as_ref().map_or(0, |d| d.epoch()),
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
