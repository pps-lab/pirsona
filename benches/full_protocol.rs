//! Benchmarks for the end-to-end protocol latency. These include (for various database heights)
//! - Time to create and process a TreePIR Query, and to decode its response
//! - Time to create and process a Keyword PIR Query, and to decode its response
//! - Time to create a ZK proof of credential correctness, and to verify it

use criterion::{criterion_group, criterion_main, Criterion, BatchSize};
use rand::RngExt;
use zk_passkeys::server::*;
use zk_passkeys::client::*;

/// An end-to-end benchmark of the time it takes to make a TreePIR query with our database structure  
fn treepir_query(c: &mut Criterion) {
    let mut rng = rand::rng();

    for height in 15..20 {
        let max_idx = 1 << height;
        let db = Database::random_db(max_idx);

        // Client Setup
        let params = get_spiral_params_client(height);
        let mut client = Client::init(&params, height);

        // Benchmarks each phase of the PIR pipeline
        let mut group = c.benchmark_group(format!("TreePIR query for height {}", height));

        // Client Setup Benchmarking
        group.bench_function("query_gen", |b| {
            b.iter_batched(
                || rng.random_range(0..max_idx), 
                |leaf_idx| client.make_treepir_query(leaf_idx),
                BatchSize::SmallInput
            )
        });

        // Database Evaluation Benchmarking
        group.bench_function("server_eval", |b| {
            b.iter_batched(
                || {
                    let leaf_idx = rng.random_range(0..max_idx);
                    client.make_treepir_query(leaf_idx)
                },
                |query| db.process_tree_pir_query(query),
                BatchSize::LargeInput
            )
        });

        let leaf_idx = rng.random_range(0..max_idx);
        let query = client.make_treepir_query(leaf_idx);
        let response = db.process_tree_pir_query(query);

        // Response Processing Benchmarking
        group.bench_function("decode", |b| {
            b.iter_batched(
                || {
                    response.clone()
                },
                |response| client.parse_treepir_response(response),
                BatchSize::LargeInput,
            )
        });
    }
}

fn zk_proof_generation(c: &mut Criterion) {
    todo!()
}

fn keyword_query(c: &mut Criterion) {
    todo!()
}

criterion_group!(
    name=server_benches;
    config = Criterion::default();
    targets = treepir_query, zk_proof_generation, keyword_query
);
criterion_main!(server_benches);