//! Benchmarks for the end-to-end protocol latency. These include (for various database heights)

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rand::RngExt;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::server::process_query;
use zk_passkeys::client::*;
use zk_passkeys::merkle_tree::MerkleHash;
use zk_passkeys::server::*;
use zk_passkeys::spiral_db_utils::SpiralDb;

const TEST_RANGE: [usize; 1] = [22];



criterion_group!(
    name=server_benches;
    config = Criterion::default();
    targets = todo!()
);
criterion_main!(server_benches);
