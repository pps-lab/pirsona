//! Keyed blind witness retrieval for the Pirsona credential accumulator: keyword PIR to find a
//! credential's leaf and public key, then TreePIR to fetch its Merkle path, both on Spiral.
//!
//! Without the `server` feature this crate is the client (wasm32); with it, it also
//! holds the database and answers queries.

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
#[cfg(feature = "server")]
pub mod spiral_db;
#[cfg(feature = "server")]
pub mod tree_pir;

pub use config::{PirConfig, PROD_HEIGHT, TEST_HEIGHT, TEST_HEIGHT_N2};
pub use error::PirError;
