//! Benchmarks for:
//! - Server-side coloring time for the core algorithm presented by TreePIR's paper
//! - Client-side coloring time for the core algorithm presented by TreePIR's paper
//! - Time to create and process a TreePIR query for a singular sub-database
//! - Time to create and process a TreePIR Query, and to decode its response
//! - Time to insert and remove from a TreePIR database (TODO)

use zk_passkeys::client::Client;
use zk_passkeys::spiral_db_utils::SpiralDb;
use zk_passkeys::tree_pir::database::TreePirDatabase;
use zk_passkeys::{spiral_db_utils::get_spiral_treepir_params, tree_pir::server_coloring::*};
use zk_passkeys::tree_pir::client_coloring::get_sub_indices;
use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use spiral_rs::client::Client as SpiralClient;

const COLORING_RANGE: [usize; 6]  = [20, 22, 24, 26, 28, 30];
const FULL_DATABASE_RANGE: [usize; 2] = [20, 22];
const SUB_DATABASE_RANGE: [usize; 4] = [20, 22, 24, 26];

pub fn server_side_coloring(c: &mut Criterion) {
    // Benchmarks server-side coloring on databases of various sizes
    for h in COLORING_RANGE {
        c.bench_function(
            format!("Server Coloring Height {}", h).as_str(), 
            |b| b.iter(|| get_tree_coloring(black_box(h)))
        );
    }
}

/// Note: Function should have the slowest performance on the rightmost leaf, so we only benchmark that.
pub fn client_side_coloring(c: &mut Criterion){
    for h in COLORING_RANGE {
        c.bench_function(
            format!("Client-Side Coloring Height {}", h).as_str(), 
            |b| b.iter(|| get_sub_indices(black_box(h),black_box((1 << h) - 1) )));
    }
}

/// Simulates the time it will take to run a query to a single TreePIR sub-database.
///   running the full `treepir_query` test can require prohibitively large amounts of memory
///   (ex ~50GB for 2^26 users), so this test only generates and measures the cost of one query.
fn tree_pir_sub_db_simulation(c: &mut Criterion) {
    for height in SUB_DATABASE_RANGE {
        let params = get_spiral_treepir_params(height);
        let sub_db = SpiralDb::from_hashes(&params, &vec![]);

        let mut group =
            c.benchmark_group(format!("TreePIR sub-database query for height {}", height));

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

/// An end-to-end benchmark of the time it takes to make and respond to a TreePIR query with our database structure  
fn treepir_query(c: &mut Criterion) {
    for height in FULL_DATABASE_RANGE {
        let max_idx = 1 << height;
        let db = TreePirDatabase::random_db(max_idx);

        // Client Setup
        let params = get_spiral_treepir_params(height);
        let mut client = Client::init(&params, height);

        // Benchmarks each phase of the PIR pipeline
        let mut group = c.benchmark_group(format!("TreePIR query for height {}", height));

        // Client Setup Benchmarking
        group.bench_function("query_gen", |b| {
            b.iter_batched(
                || fastrand::usize(0..max_idx),
                |leaf_idx| client.make_treepir_query(leaf_idx),
                BatchSize::SmallInput,
            )
        });

        // Database Evaluation Benchmarking
        group.bench_function("server_eval", |b| {
            b.iter_batched(
                || {
                    let leaf_idx = fastrand::usize(0..max_idx);
                    client.make_treepir_query(leaf_idx)
                },
                |query| db.process_tree_pir_query(query),
                BatchSize::LargeInput,
            )
        });

        let leaf_idx = fastrand::usize(0..max_idx);
        let query = client.make_treepir_query(leaf_idx);
        let response = db.process_tree_pir_query(query);

        // Response Processing Benchmarking
        group.bench_function("decode", |b| {
            b.iter_batched(
                || response.clone(),
                |response| client.process_treepir_response(response),
                BatchSize::LargeInput,
            )
        });
    }
}

criterion_group!(
    name=tree_pir_benches;
    config = Criterion::default();
    targets = server_side_coloring, client_side_coloring, tree_pir_sub_db_simulation, treepir_query
);
criterion_main!(tree_pir_benches);