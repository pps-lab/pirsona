//! Benchmarks for the end-to-end protocol latency. These include (for various database heights)

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rand::RngExt;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::server::process_query;
use zk_passkeys::client::*;
use zk_passkeys::merkle_tree::MerkleHash;
use zk_passkeys::server::*;
use zk_passkeys::spiral_db_utils::SpiralDb;

const TEST_HEIGHT_RANGE: [usize; 2] = [20, 22];

fn end_to_end_protocol(c: &mut Criterion) {
    
}

criterion_group!(
    name=server_benches;
    config = Criterion::default();
    targets = end_to_end_protocol
);
criterion_main!(server_benches);
