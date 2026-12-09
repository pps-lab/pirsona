//! Keyed blind witness retrieval for the Pirsona credential accumulator: keyword PIR to find a
//! credential's leaf and public key, then TreePIR to fetch its Merkle path, both on Spiral.
//!
//! Without the `server` feature (on by default) this crate is the client alone, as the browser
//! build uses it (e2e/pir/wasm); with it, it also holds the database, updates and rescales it,
//! and answers queries. The HTTP service around it is e2e/pir/server.

pub mod client;
pub mod client_decode;
pub mod coloring;
pub mod config;
pub mod cuckoo;
pub mod error;
pub mod kpir;
pub mod synthetic;
pub mod wire;

#[cfg(feature = "server")]
pub mod database;
#[cfg(feature = "server")]
pub mod kpir_db;
#[cfg(feature = "server")]
pub mod merkle;
#[cfg(feature = "parallel-query")]
pub mod parallel_query;
#[cfg(feature = "server")]
pub mod spiral_db;
#[cfg(feature = "server")]
pub mod tree_pir;

pub use config::{PirConfig, PROD_HEIGHT, TEST_HEIGHT, TEST_HEIGHT_N2};
pub use error::PirError;
