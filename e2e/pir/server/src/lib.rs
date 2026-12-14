//! HTTP service around `pop_pir::database::PirDatabase`.
//!
//! Public (CORS *, binary bodies): `GET /v1/pir/info`, `POST /v1/pir/params`, `POST /v1/pir/lookup`,
//! `POST /v1/pir/path`.
//! Internal (bearer token, JSON): `PUT /internal/snapshot`, `POST /internal/credentials`,
//! `DELETE /internal/credentials/{leafIndex}`, `GET /internal/status`.

pub mod cache;
pub mod fill;
pub mod mem;
pub mod routes;
pub mod state;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, HeaderValue, Method, header};
use axum::routing::{get, post, put};
use pop_pir::wire::MAX_MESSAGE;
use state::AppState;
use std::time::Duration;
use tower_http::cors::{Any, CorsLayer};

pub fn app(state: AppState) -> Router {
  let cors = CorsLayer::new()
    .allow_origin(Any)
    .allow_methods([Method::GET, Method::POST])
    .allow_headers([header::CONTENT_TYPE])
    .expose_headers([HeaderName::from_static("server-timing")])
    .max_age(Duration::from_secs(86_400));
  let public = Router::new()
    .route("/v1/pir/info", get(routes::public::info))
    .route("/v1/pir/params", post(routes::public::params))
    .route("/v1/pir/lookup", post(routes::public::lookup))
    .route("/v1/pir/path", post(routes::public::path))
    .layer(DefaultBodyLimit::max(MAX_MESSAGE + 1024))
    .layer(cors);
  let internal = Router::new()
    .route("/internal/snapshot", put(routes::internal::snapshot).layer(DefaultBodyLimit::disable()))
    .route("/internal/credentials", post(routes::internal::upsert))
    .route("/internal/credentials/{leaf_index}", axum::routing::delete(routes::internal::remove))
    .route("/internal/status", get(routes::internal::status))
    .layer(axum::middleware::from_fn_with_state(state.clone(), routes::internal::require_token));
  Router::new()
    .merge(public)
    .merge(internal)
    .route("/healthz", get(|| async { "ok" }))
    .layer(tower_http::trace::TraceLayer::new_for_http())
    .layer(axum::middleware::map_response(|mut r: axum::response::Response| async move {
      r.headers_mut().insert("x-pir-service", HeaderValue::from_static("pirsona-pir"));
      r
    }))
    .with_state(state)
}
