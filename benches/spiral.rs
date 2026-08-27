//! Benchmarks the speed of Spiral queries on various database sizes

use criterion::{Criterion, criterion_group, criterion_main};
use zk_passkeys::spiral_db_utils::{SpiralDb, get_spiral_mb_params};
use spiral_rs::client::Client as SpiralClient;

const TEST_SIZES: [usize; 11] = [1, 2, 4, 8, 17, 34, 67, 134, 268, 536, 1000];

/// Simulates the time it will take to run a query to a Spiral database of a given size
fn spiral_db_simulation(c: &mut Criterion) {
    for size in TEST_SIZES {
        let params = get_spiral_mb_params(size);
        let sub_db = SpiralDb::from_hashes(&params, &vec![]);

        let mut group =
            c.benchmark_group(format!("spiral_database_size_{}", size));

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
            b.iter(|| sub_db.process_query(&params, &public_params, &query))
        });

        let spiral_pir_response = sub_db.process_query(&params, &public_params, &query);

        // Response Processing Benchmarking
        group.bench_function("decode", |b| {
            b.iter(|| client.decode_response(&spiral_pir_response));
        });
    }
}

criterion_group!(
    name=spiral_benches;
    config = Criterion::default();
    targets = spiral_db_simulation
);
criterion_main!(spiral_benches);