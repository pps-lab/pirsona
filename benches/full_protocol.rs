//! Benchmarks for the end-to-end protocol latency. These include (for various database heights)
//! - Time to create and process a TreePIR Query, and to decode its response
//! - Time to create and process a Keyword PIR Query, and to decode its response
//! - Time to create a ZK proof of credential correctness, and to verify it

use criterion::{criterion_group, criterion_main, Criterion, BatchSize};
use rand::RngExt;
use spiral_rs::server::process_query;
use zk_passkeys::server::*;
use zk_passkeys::client::*;
use zk_passkeys::spiral_db_utils::make_db_with_hashes;
use spiral_rs::client::Client as SpiralClient;

const TEST_RANGE: std::ops::RangeInclusive<usize> = 20..=20;

/// An end-to-end benchmark of the time it takes to make and respond to a TreePIR query with our database structure  
fn treepir_query(c: &mut Criterion) {
    let mut rng = rand::rng();

    for height in TEST_RANGE {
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

/// Simulates the time it will take to run a query to a single TreePIR sub-database.
///   running the full `treepir_query` test can require prohibitively large amounts of memory
///   (ex ~50GB for 2^26 users), so this test only generates and measures the cost of one query.
fn tree_pir_sub_db_simulation(c: &mut Criterion) {
    for height in TEST_RANGE {
        let params = get_spiral_params_client(height);        
        let sub_db = make_db_with_hashes(&params, &vec![]);

        let mut group = c.benchmark_group(format!("TreePIR sub-database query for height {}", height));

        // Client Setup Benchmarking
        group.bench_function("client_setup", |b| {
            b.iter(|| {
                let mut client = SpiralClient::init(&params);
                client.generate_keys();
            });
        });

        let mut client = SpiralClient::init(&params);
        let public_params = client.generate_keys();

        // Query Generation Benchmarking
        group.bench_function("query_gen", |b| {
            b.iter(|| client.generate_query(0));
        });

        let query = client.generate_query(0);

        // Server Query Evaluation Benchmarking
        group.bench_function("server_eval", |b| {
            b.iter(|| process_query(&params, &public_params, &query, sub_db.as_slice()))
        });

        let spiral_pir_response = process_query(&params, &public_params, &query, sub_db.as_slice());

        // Response Processing Benchmarking
        group.bench_function("decode", |b| {
            b.iter(|| client.decode_response(&spiral_pir_response));
        });
    }
}

fn zk_proof_generation(c: &mut Criterion) {
    // todo!()
}

fn keyword_query(c: &mut Criterion) {
    // todo!()
}

criterion_group!(
    name=server_benches;
    config = Criterion::default();
    targets = tree_pir_sub_db_simulation //, treepir_query, zk_proof_generation, keyword_query
);
criterion_main!(server_benches);