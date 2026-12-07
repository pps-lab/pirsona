//! Node → service: full snapshots, ordered deltas and status. Bearer-token protected.

use crate::routes::hex_root;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, extract::rejection::JsonRejection};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::TryStreamExt;
use pop_pir::PirError;
use pop_pir::database::{Entry, PirDatabase};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use subtle::ConstantTimeEq;
use tokio::io::AsyncBufReadExt;
use tracing::{error, info, warn};

/// A snapshot that differs from the installed database in at most this many leaves is applied
/// as individual updates (a few ms each) instead of a rebuild.
const MAX_IN_PLACE_DIFF: usize = 2000;

pub async fn require_token(State(st): State<AppState>, req: Request, next: Next) -> Response {
  let ok = req
    .headers()
    .get(header::AUTHORIZATION)
    .and_then(|v| v.to_str().ok())
    .and_then(|v| v.strip_prefix("Bearer "))
    .map(|t| t.as_bytes().ct_eq(st.settings.admin_token.as_bytes()).into())
    .unwrap_or(false);
  if !ok {
    return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "missing or wrong bearer token" }))).into_response();
  }
  next.run(req).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryJson {
  leaf_index: u32,
  /// base64url (no padding) of the raw credential id bytes.
  credential_id: String,
  /// base64url x / y coordinates, or null for a non-P-256 credential.
  #[serde(default)]
  x: Option<String>,
  #[serde(default)]
  y: Option<String>,
}

fn b64(s: &str) -> Result<Vec<u8>, String> {
  URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).map_err(|e| format!("base64url: {e}"))
}

fn coord(s: &str) -> Result<[u8; 32], String> {
  b64(s)?.try_into().map_err(|_| "coordinate must be 32 bytes".to_string())
}

impl EntryJson {
  fn into_entry(self) -> Result<Entry, String> {
    let credential_id = b64(&self.credential_id)?;
    if credential_id.is_empty() {
      return Err("credentialId is empty".into());
    }
    let key = match (self.x, self.y) {
      (Some(x), Some(y)) => Some((coord(&x)?, coord(&y)?)),
      (None, None) => None,
      _ => return Err("x and y must both be present or both null".into()),
    };
    Ok(Entry { leaf_index: self.leaf_index, credential_id, key })
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotHeader {
  height: u8,
  #[serde(default)]
  count: Option<u64>,
  #[serde(default)]
  root: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mutation {
  root: String,
  epoch: u64,
  leaf_count: usize,
}

fn bad(status: StatusCode, msg: impl Into<String>) -> Response {
  (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

fn pir_error(e: PirError) -> Response {
  match e {
    PirError::CuckooFull => bad(StatusCode::INSUFFICIENT_STORAGE, e.to_string()),
    PirError::IndexOutOfRange(_) | PirError::InvalidKey => bad(StatusCode::BAD_REQUEST, e.to_string()),
    other => bad(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
  }
}

fn mutation(db: &PirDatabase) -> Json<Mutation> {
  Json(Mutation { root: hex_root(&db.root()), epoch: db.epoch(), leaf_count: db.leaf_count() })
}

/// NDJSON: a header line `{height, count?, root?}` then one entry per line. The database is
/// built off-lock and swapped in only if its root matches the header's (when given).
pub async fn snapshot(State(st): State<AppState>, body: Body) -> Response {
  let t0 = Instant::now();
  let reader = tokio_util::io::StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
  let mut lines = reader.lines();
  let header: SnapshotHeader = match lines.next_line().await {
    Ok(Some(l)) => match serde_json::from_str(&l) {
      Ok(h) => h,
      Err(e) => return bad(StatusCode::BAD_REQUEST, format!("snapshot header: {e}")),
    },
    Ok(None) => return bad(StatusCode::BAD_REQUEST, "empty snapshot"),
    Err(e) => return bad(StatusCode::BAD_REQUEST, format!("read: {e}")),
  };
  if header.height != st.cfg.height {
    return bad(StatusCode::BAD_REQUEST, format!("snapshot is for height {}, this service runs height {}", header.height, st.cfg.height));
  }
  let mut entries: Vec<Entry> = Vec::with_capacity(header.count.unwrap_or(0).min(1 << 20) as usize);
  loop {
    match lines.next_line().await {
      Ok(Some(l)) if l.trim().is_empty() => continue,
      Ok(Some(l)) => match serde_json::from_str::<EntryJson>(&l).map_err(|e| e.to_string()).and_then(EntryJson::into_entry) {
        Ok(e) => entries.push(e),
        Err(e) => return bad(StatusCode::BAD_REQUEST, format!("entry {}: {e}", entries.len())),
      },
      Ok(None) => break,
      Err(e) => return bad(StatusCode::BAD_REQUEST, format!("read: {e}")),
    }
  }
  if let Some(count) = header.count
    && count as usize != entries.len()
  {
    return bad(StatusCode::BAD_REQUEST, format!("header says {count} entries, got {}", entries.len()));
  }
  let received = t0.elapsed();
  let cfg = st.cfg;
  let pool = st.pool.clone();
  let n = entries.len();
  let expected_root = header.root.as_ref().map(|r| r.to_lowercase());

  // With a database already installed, apply the snapshot as a diff in place: a rebuild would
  // hold two ~1.3 GB databases at once. A diff larger than the threshold (or no database) drops
  // the old one first and builds from scratch; queries get 503 meanwhile.
  let in_place = {
    let guard = st.db.read();
    guard.as_ref().map(|db| db.diff(&entries)).filter(|d| d.len() <= MAX_IN_PLACE_DIFF)
  };
  if let Some(diff) = in_place {
    let changes = diff.len();
    let db = st.db.clone();
    let applied = tokio::task::spawn_blocking(move || {
      let mut guard = db.write();
      let db = guard.as_mut().expect("database present");
      pool.install(|| db.apply_diff(diff))?;
      Ok::<_, PirError>((hex_root(&db.root()), db.epoch(), db.leaf_count()))
    })
    .await;
    return match applied {
      Ok(Ok((root, epoch, leaf_count))) => {
        if let Some(expected) = &expected_root
          && *expected != root
        {
          error!(expected, got = root, entries = n, "snapshot root mismatch after in-place diff");
          return (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "root mismatch", "expected": expected, "got": root, "leafCount": leaf_count }))).into_response();
        }
        info!(entries = n, changes, receive_ms = received.as_millis(), apply_ms = (t0.elapsed() - received).as_millis(), root, "snapshot applied in place");
        Json(Mutation { root, epoch, leaf_count }).into_response()
      }
      Ok(Err(e)) => pir_error(e),
      Err(e) => {
        error!("snapshot diff panicked: {e}");
        bad(StatusCode::INTERNAL_SERVER_ERROR, "snapshot apply failed")
      }
    };
  }

  *st.db.write() = None;
  let built = tokio::task::spawn_blocking(move || pool.install(|| PirDatabase::from_entries(cfg, entries))).await;
  let db = match built {
    Ok(Ok(db)) => db,
    Ok(Err(e)) => return pir_error(e),
    Err(e) => {
      error!("snapshot build panicked: {e}");
      return bad(StatusCode::INTERNAL_SERVER_ERROR, "snapshot build failed");
    }
  };
  let root = hex_root(&db.root());
  if let Some(expected) = &expected_root
    && *expected != root
  {
    error!(expected, got = root, entries = n, "snapshot root mismatch: not installing");
    return (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "root mismatch", "expected": expected, "got": root, "leafCount": n }))).into_response();
  }
  let m = mutation(&db);
  *st.db.write() = Some(db);
  info!(entries = n, receive_ms = received.as_millis(), build_ms = (t0.elapsed() - received).as_millis(), root, "snapshot installed");
  m.into_response()
}

pub async fn upsert(State(st): State<AppState>, body: Result<Json<EntryJson>, JsonRejection>) -> Response {
  let entry = match body.map_err(|e| e.body_text()).and_then(|Json(e)| e.into_entry()) {
    Ok(e) => e,
    Err(e) => return bad(StatusCode::BAD_REQUEST, e),
  };
  let db = st.db.clone();
  let pool = st.pool.clone();
  let leaf = entry.leaf_index;
  let t0 = Instant::now();
  let res = tokio::task::spawn_blocking(move || {
    let mut guard = db.write();
    let Some(db) = guard.as_mut() else {
      return Err(None);
    };
    pool.install(|| db.upsert(entry)).map_err(Some)?;
    Ok((hex_root(&db.root()), db.epoch(), db.leaf_count()))
  })
  .await;
  match res {
    Ok(Ok((root, epoch, leaf_count))) => {
      info!(leaf, epoch, ms = t0.elapsed().as_millis(), "upsert");
      Json(Mutation { root, epoch, leaf_count }).into_response()
    }
    Ok(Err(None)) => bad(StatusCode::SERVICE_UNAVAILABLE, "no snapshot installed yet"),
    Ok(Err(Some(e))) => {
      warn!(leaf, "upsert failed: {e}");
      pir_error(e)
    }
    Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("upsert task failed: {e}")),
  }
}

pub async fn remove(State(st): State<AppState>, Path(leaf_index): Path<u32>) -> Response {
  let db = st.db.clone();
  let pool = st.pool.clone();
  let t0 = Instant::now();
  let res = tokio::task::spawn_blocking(move || {
    let mut guard = db.write();
    let Some(db) = guard.as_mut() else {
      return Err(None);
    };
    let removed = pool.install(|| db.remove(leaf_index)).map_err(Some)?;
    Ok((removed, hex_root(&db.root()), db.epoch(), db.leaf_count()))
  })
  .await;
  match res {
    Ok(Ok((removed, root, epoch, leaf_count))) => {
      info!(leaf = leaf_index, removed, epoch, ms = t0.elapsed().as_millis(), "remove");
      Json(serde_json::json!({ "removed": removed, "root": root, "epoch": epoch, "leafCount": leaf_count })).into_response()
    }
    Ok(Err(None)) => bad(StatusCode::SERVICE_UNAVAILABLE, "no snapshot installed yet"),
    Ok(Err(Some(e))) => pir_error(e),
    Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("remove task failed: {e}")),
  }
}

pub async fn status(State(st): State<AppState>) -> Json<serde_json::Value> {
  let db = st.db.read();
  let cache = st.cache.lock();
  Json(serde_json::json!({
    "ready": db.is_some(),
    "height": st.cfg.height,
    "root": db.as_ref().map(|d| hex_root(&d.root())),
    "leafCount": db.as_ref().map_or(0, |d| d.leaf_count()),
    "stashLen": db.as_ref().map_or(0, |d| d.stash_len()),
    "epoch": db.as_ref().map_or(0, |d| d.epoch()),
    "cacheEntries": cache.len(),
    "cacheBytes": cache.bytes(),
    "cacheEvictions": cache.evictions,
    "queriesAvailable": st.queries.available_permits(),
    "uptimeSecs": st.started.elapsed().as_secs(),
    "avx2": cfg!(target_feature = "avx2"),
  }))
}
