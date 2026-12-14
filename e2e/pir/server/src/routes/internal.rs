//! Node → service: full snapshots, ordered deltas and status. Bearer-token protected.

use crate::fill::Registered;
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
  /// Required base64url P-256 public-key coordinates.
  x: String,
  y: String,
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
    let key = (coord(&self.x)?, coord(&self.y)?);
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
  /// Root of the served tree.
  root: String,
  /// With `PIR_FILL`: the root over Node's credentials alone (Node's root), and the number of
  /// leaves filled to. Without it `root` is Node's root.
  #[serde(skip_serializing_if = "Option::is_none")]
  credential_root: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  fill: Option<u32>,
  epoch: u64,
  leaf_count: usize,
}

impl Mutation {
  fn of(db: &PirDatabase) -> Self {
    Mutation { root: hex_root(&db.root()), credential_root: None, fill: None, epoch: db.epoch(), leaf_count: db.leaf_count() }
  }

  fn filled(db: &PirDatabase, registered: &Registered, target: u32) -> Self {
    Mutation { credential_root: Some(hex_root(&registered.root())), fill: Some(target), ..Mutation::of(db) }
  }

  /// With `PIR_FILL`, after a change that `st.registered` has taken too.
  fn of_state(st: &AppState, db: &PirDatabase) -> Self {
    match (st.fill_target(), st.registered.lock().as_ref()) {
      (Some(target), Some(registered)) => Mutation::filled(db, registered, target),
      _ => Mutation::of(db),
    }
  }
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

/// Installs an NDJSON snapshot: `{height, count?, root?}` followed by credential entries.
/// When supplied, the expected root must match the resulting credential tree.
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
  if let Some(target) = st.fill_target() {
    return snapshot_filled(st, entries, header.root.map(|r| r.to_lowercase()), target, t0, received).await;
  }
  let pool = st.pool.clone();
  // One build or snapshot at a time; concurrent snapshots wait for it.
  let _build = st.build_lock.clone().lock_owned().await;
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
      Ok::<_, PirError>(Mutation::of(db))
    })
    .await;
    return match applied {
      Ok(Ok(m)) => {
        if let Some(expected) = &expected_root
          && *expected != m.root
        {
          error!(expected, got = m.root, entries = n, "snapshot root mismatch after in-place diff");
          return (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "root mismatch", "expected": expected, "got": m.root, "leafCount": m.leaf_count }))).into_response();
        }
        info!(entries = n, changes, receive_ms = received.as_millis(), apply_ms = (t0.elapsed() - received).as_millis(), root = m.root, "snapshot applied in place");
        Json(m).into_response()
      }
      Ok(Err(e)) => pir_error(e),
      Err(e) => {
        error!("snapshot diff panicked: {e}");
        bad(StatusCode::INTERNAL_SERVER_ERROR, "snapshot apply failed")
      }
    };
  }

  drop(pool);
  *st.db.write() = None;
  let st2 = st.clone();
  let built = tokio::task::spawn_blocking(move || st2.build_db(entries)).await;
  let db = match built {
    Ok(Ok(db)) => db,
    Ok(Err(e)) => return pir_error(e),
    Err(e) => {
      error!("snapshot build panicked: {e}");
      return bad(StatusCode::INTERNAL_SERVER_ERROR, "snapshot build failed");
    }
  };
  let m = Mutation::of(&db);
  if let Some(expected) = &expected_root
    && *expected != m.root
  {
    error!(expected, got = m.root, entries = n, "snapshot root mismatch: not installing");
    return (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "root mismatch", "expected": expected, "got": m.root, "leafCount": n }))).into_response();
  }
  *st.db.write() = Some(db);
  info!(entries = n, receive_ms = received.as_millis(), build_ms = (t0.elapsed() - received).as_millis(), root = m.root, "snapshot installed");
  Json(m).into_response()
}

/// A snapshot with `PIR_FILL`: its entries are Node's credentials, checked against the header's
/// root on their own, before anything is built. They replace Node's earlier credentials in the
/// filled database in place; a large change (or no database yet) rebuilds it, fill included.
async fn snapshot_filled(st: AppState, entries: Vec<Entry>, expected_root: Option<String>, target: u32, t0: Instant, received: std::time::Duration) -> Response {
  let _build = st.build_lock.clone().lock_owned().await;
  let n = entries.len();
  let height = st.cfg.height;
  let (pool, st2) = (st.pool.clone(), st.clone());
  let done = tokio::task::spawn_blocking(move || {
    let registered = pool.install(|| Registered::from_entries(height, &entries))?;
    let got = hex_root(&registered.root());
    if let Some(expected) = expected_root
      && expected != got
    {
      return Ok(Err((expected, got)));
    }
    let diff = st2.registered.lock().as_ref().map(|old| old.diff(&entries)).filter(|d| d.len() <= MAX_IN_PLACE_DIFF);
    let in_place = diff.filter(|_| st2.db.read().is_some());
    let changes = in_place.as_ref().map(|d| d.len());
    match in_place {
      Some(diff) => {
        let mut guard = st2.db.write();
        let db = guard.as_mut().expect("database present");
        pool.install(|| db.apply_diff(diff))?;
        *st2.registered.lock() = Some(registered);
      }
      None => {
        *st2.db.write() = None;
        let db = st2.build_db(entries)?;
        *st2.registered.lock() = Some(registered);
        *st2.db.write() = Some(db);
      }
    }
    let guard = st2.db.read();
    Ok::<_, PirError>(Ok((Mutation::of_state(&st2, guard.as_ref().expect("database present")), changes)))
  })
  .await;
  match done {
    Ok(Ok(Ok((m, changes)))) => {
      info!(entries = n, changes, fill = target, receive_ms = received.as_millis(), apply_ms = (t0.elapsed() - received).as_millis(), root = m.root, credential_root = m.credential_root, "snapshot installed next to the fill");
      Json(m).into_response()
    }
    Ok(Ok(Err((expected, got)))) => {
      error!(expected, got, entries = n, "snapshot root mismatch: not installing");
      (StatusCode::CONFLICT, Json(serde_json::json!({ "error": "root mismatch", "expected": expected, "got": got, "leafCount": n }))).into_response()
    }
    Ok(Err(e)) => pir_error(e),
    Err(e) => {
      error!("snapshot with fill panicked: {e}");
      bad(StatusCode::INTERNAL_SERVER_ERROR, "snapshot apply failed")
    }
  }
}

pub async fn upsert(State(st): State<AppState>, body: Result<Json<EntryJson>, JsonRejection>) -> Response {
  let entry = match body.map_err(|e| e.body_text()).and_then(|Json(e)| e.into_entry()) {
    Ok(e) => e,
    Err(e) => return bad(StatusCode::BAD_REQUEST, e),
  };
  let db = st.db.clone();
  let pool = st.pool.clone();
  let st2 = st.clone();
  let leaf = entry.leaf_index;
  let t0 = Instant::now();
  let res = tokio::task::spawn_blocking(move || {
    let mut guard = db.write();
    let Some(db) = guard.as_mut() else {
      return Err(None);
    };
    pool.install(|| db.upsert(entry.clone())).map_err(Some)?;
    if let Some(registered) = st2.registered.lock().as_mut() {
      registered.upsert(entry);
    }
    Ok(Mutation::of_state(&st2, db))
  })
  .await;
  match res {
    Ok(Ok(m)) => {
      info!(leaf, epoch = m.epoch, ms = t0.elapsed().as_millis(), "upsert");
      Json(m).into_response()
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
  let st2 = st.clone();
  let t0 = Instant::now();
  let res = tokio::task::spawn_blocking(move || {
    let mut guard = db.write();
    let Some(db) = guard.as_mut() else {
      return Err(None);
    };
    let removed = pool.install(|| db.remove(leaf_index)).map_err(Some)?;
    if let Some(registered) = st2.registered.lock().as_mut() {
      registered.remove(leaf_index);
    }
    Ok((removed, Mutation::of_state(&st2, db)))
  })
  .await;
  match res {
    Ok(Ok((removed, m))) => {
      info!(leaf = leaf_index, removed, epoch = m.epoch, ms = t0.elapsed().as_millis(), "remove");
      let mut body = serde_json::to_value(&m).expect("mutation");
      body["removed"] = removed.into();
      Json(body).into_response()
    }
    Ok(Err(None)) => bad(StatusCode::SERVICE_UNAVAILABLE, "no snapshot installed yet"),
    Ok(Err(Some(e))) => pir_error(e),
    Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("remove task failed: {e}")),
  }
}

pub async fn status(State(st): State<AppState>) -> Json<serde_json::Value> {
  let db = st.db.read();
  let cache = st.cache.lock();
  let filled = st.credential_root();
  Json(serde_json::json!({
    "ready": db.is_some(),
    "height": st.cfg.height,
    "root": db.as_ref().map(|d| hex_root(&d.root())),
    "credentialRoot": filled.as_ref().map(|f| f.0.clone()),
    "fill": filled.as_ref().map(|f| f.1),
    "leafCount": db.as_ref().map_or(0, |d| d.leaf_count()),
    "stashLen": db.as_ref().map_or(0, |d| d.stash_len()),
    "epoch": db.as_ref().map_or(0, |d| d.epoch()),
    "cacheEntries": cache.len(),
    "cacheBytes": cache.bytes(),
    "cacheEvictions": cache.evictions,
    "queriesAvailable": st.queries.available_permits(),
    "uptimeSecs": st.started.elapsed().as_secs(),
    "avx2": cfg!(target_feature = "avx2"),
    "rssBytes": crate::mem::rss_bytes(),
    "peakRssBytes": crate::mem::peak_rss_bytes(),
    "lastBuild": *st.last_build.lock(),
  }))
}
