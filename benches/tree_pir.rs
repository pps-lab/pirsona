//! Benchmarks for:
//! - Server-side coloring time for the core algorithm presented by TreePIR's paper
//! - Client-side coloring time for the core algorithm presented by TreePIR's paper
//! - Time to create and process a TreePIR query for a singular sub-database
//! - Time to create and process a TreePIR Query, and to decode its response
//! - Time to insert and remove from a TreePIR database (TODO)

use zk_passkeys::client::Client;
use zk_passkeys::tree_pir::database::TreePirDatabase;
use zk_passkeys::{spiral_db_utils::get_spiral_treepir_params, tree_pir::server_coloring::*};
use zk_passkeys::tree_pir::client_coloring::get_sub_indices;
use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};

const COLORING_RANGE: [usize; 6]  = [20, 22, 24, 26, 28, 30];
const FULL_DATABASE_RANGE: [usize; 3] = [20, 22, 24];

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
                |query| db.process_tree_pir_query(&query),
                BatchSize::LargeInput,
            )
        });

        let leaf_idx = fastrand::usize(0..max_idx);
        let query = client.make_treepir_query(leaf_idx);
        let response = db.process_tree_pir_query(&query);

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
    targets = treepir_query//server_side_coloring, client_side_coloring, treepir_query
);
criterion_main!(tree_pir_benches);
