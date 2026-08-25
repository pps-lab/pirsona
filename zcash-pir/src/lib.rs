//! Baseline benchmark of the Zcash nullifier-PIR architecture.
//!
//! Models <https://github.com/valargroup/vote-nullifier-pir> so its cost can be
//! compared against Pirsona on the three axes the paper reports: latency,
//! communication, and — the headline result — insertion overhead.
//!
//! The two systems solve the same problem, privately retrieving a Merkle
//! authentication path for a client-chosen leaf, with opposite architectures:
//!
//! - Pirsona locates the leaf with keyword PIR and fetches the path one level
//!   at a time, then updates incrementally in milliseconds.
//! - Zcash sorts the tree by the lookup key, publishes the top layers in the
//!   clear so no keyword step is needed, fetches an entire subtree in one PIR
//!   query, and rebuilds the database from scratch on every change.

pub mod comms;
pub mod export;
pub mod imt;
pub mod ypir;
pub mod snapshot;
pub mod tiers;
