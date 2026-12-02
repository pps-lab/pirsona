//! Benchmarks the speed of Spiral queries on various database sizes

use criterion::{Criterion, criterion_group, criterion_main};
use zk_passkeys::spiral_db_utils::{SpiralDb, TESTING_HARD, get_spiral_mb_params};
use spiral_rs::{client::Client as SpiralClient, params::Params, util::params_from_json};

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

/// Compare dimension splits at each preset's fixed plaintext capacity.
fn spiral_dimension_sweep(c: &mut Criterion) {
    for size in TEST_SIZES {
        benchmark_dimension_splits(c, &format!("mb_{size}"), get_spiral_mb_params(size));
    }
    let hard = params_from_json(&TESTING_HARD.replace('\'', "\""));
    benchmark_dimension_splits(c, "testing_hard", hard);
}

fn benchmark_dimension_splits(c: &mut Criterion, preset: &str, base: Params) {
    let mut group = c.benchmark_group(format!("spiral_dimensions_{preset}/server_eval"));
    group.sample_size(10);
    let total_dims = base.db_dim_1 + base.db_dim_2;

    for db_dim_1 in 0..=total_dims {
        let mut params = base.clone();
        params.db_dim_1 = db_dim_1;
        params.db_dim_2 = total_dims - db_dim_1;

        // With folding, Spiral puts regular ciphertexts in even slots and GSW
        // inputs in odd slots. Both the query polynomial and expansion buffer
        // must accommodate the longer interleaved sequence.
        let regular = 1 << db_dim_1;
        let folding = params.t_gsw * params.db_dim_2;
        let slots = if folding == 0 {
            // Spiral 0.2 reuses the left keys for both branches without folding.
            if params.t_exp_left != params.t_exp_right {
                continue;
            }
            regular
        } else {
            2 * regular.max(folding)
        };
        if slots > params.poly_len || slots > 1 << params.g() {
            continue;
        }

        let mut fixture = None;
        group.bench_function(format!("{db_dim_1}_{}", params.db_dim_2), |b| {
            let (db, keys, query) = fixture.get_or_insert_with(|| {
                let item_count = params.num_items();
                let target = item_count * 2 / 3;
                let polys_per_item = params.instances * params.n * params.n;
                let bytes_per_poly = params.item_size() / polys_per_item;
                let mut rng = fastrand::Rng::with_seed(268);
                let mut expected = Vec::with_capacity(params.item_size());
                let polys = (0..item_count * polys_per_item).map(|i| {
                    let mut poly = vec![0; bytes_per_poly];
                    rng.fill(&mut poly);
                    if i / polys_per_item == target {
                        expected.extend_from_slice(&poly);
                    }
                    poly
                });
                let db = SpiralDb::from_packed_data_iterator(&params, polys);
                let mut client = SpiralClient::init(&params);
                let keys = client.generate_keys();
                let query = client.generate_query(target);
                let response = db.process_query(&params, &keys, &query);
                let decoded = client.decode_response(&response);
                assert_eq!(&decoded[..params.item_size()], expected);
                (db, keys, query)
            });
            b.iter(|| db.process_query(&params, keys, query));
        });
    }
    group.finish();
}

criterion_group!(
    name=spiral_benches;
    config = Criterion::default();
    targets = spiral_db_simulation, spiral_dimension_sweep
);
criterion_main!(spiral_benches);
