//! Benchmarks each phase of the full protocol.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use zk_passkeys::client::Client;
use zk_passkeys::server::Server;
use zk_passkeys::spiral_db_utils::{get_spiral_kpir_params};

const TEST_HEIGHT_RANGE: [usize; 5] = [20, 22, 24, 26, 28];

/// Heights to benchmark. Defaults to `TEST_HEIGHT_RANGE`; override with e.g.
/// `PIR_BENCH_HEIGHTS="24 26"`.
fn bench_heights() -> Vec<usize> {
    match std::env::var("PIR_BENCH_HEIGHTS") {
        Ok(spec) => {
            let heights: Vec<usize> = spec
                .split_whitespace()
                .filter_map(|h| h.trim().parse().ok())
                .collect();
            assert!(
                !heights.is_empty(),
                "BENCH_HEIGHTS was set to {spec:?} but parsed to no heights"
            );
            heights
        }
        Err(_) => TEST_HEIGHT_RANGE.to_vec(),
    }
}

fn end_to_end_protocol(c: &mut Criterion) {
    let cores = rayon::current_num_threads();

    for height in bench_heights() {
        let mut server = Server::random_db(1 << height);
        let desired_item = server.get_random_element();
        let mut group = c.benchmark_group(format!("full_protocol_h_{height}_c_{cores}"));

        let spiral_params = get_spiral_kpir_params(height);
        group.bench_function("pub_param_generation", |b| {
            b.iter(|| Client::init(&spiral_params, height));
        });

        group.bench_function("kpir_query_generation", |b| {
            b.iter_batched(|| {
                Client::init(&spiral_params, height)
            },
            |mut client| client.make_kpir_query(black_box(desired_item.cred_id().clone())),
            BatchSize::LargeInput)
        });

        // Reuse one query for server evaluation so query generation is not timed again.
        let mut client = Client::init(&spiral_params, height);
        let kpir_query = client.make_kpir_query(desired_item.cred_id().clone());
        group.bench_function("kpir_server_evaluation", |b| {
            b.iter(|| black_box(server.process_keyword_pir_request(black_box(&kpir_query))))
        });

        // Reuse the server output for response processing. Criterion performs the
        // clone in its untimed setup closure because processing consumes a response.
        let kpir_response = server.process_keyword_pir_request(&kpir_query);
        group.bench_function("kpir_response_processing", |b| {
            b.iter_batched(
                || kpir_response.clone(),
                |response| black_box(client.process_kpir_response(response)),
                BatchSize::LargeInput,
            )
        });

        // In the real 
        let candidates = client.process_kpir_response(kpir_response);
        let (leaf_idx, public_key) = candidates
            .into_iter()
            .find(|(leaf_idx, public_key)| {
                *leaf_idx == desired_item.leaf_idx() && public_key == desired_item.p_key()
            })
            .expect("KPIR response did not contain the requested credential");

        group.bench_function("treepir_query_generation", |b| {
            b.iter(|| client.make_treepir_query(black_box(leaf_idx)))
        });

        let treepir_query = client.make_treepir_query(leaf_idx);
        group.bench_function("treepir_server_evaluation", |b| {
            // NOTE: should always use the version without "no_remove" in production
            // Storing public parameters indefinitely is a waste of space and 
            b.iter(|| 
                unsafe{server.process_tree_pir_request_no_remove(black_box(&treepir_query))}
            )
        });

        let treepir_response = server.process_tree_pir_request(&treepir_query);
        group.bench_function("treepir_response_processing", |b| {
            b.iter_batched(
                || treepir_response.clone(),
                |response| client.process_treepir_response(response),
                BatchSize::LargeInput,
            )
        });

        let merkle_path = client.process_treepir_response(treepir_response);
        assert!(server.valid_tree_path(&merkle_path, &public_key, leaf_idx));
        group.finish();
    }
}

/// Every benchmark is timed exactly SAMPLES times, once per sample (after one untimed warm-up
/// run): with targets this short, criterion takes flat sampling with one iteration per sample,
/// instead of its default of 55 to 210 iterations for a slow benchmark.
const SAMPLES: usize = 20;
fn twenty_runs() -> Criterion {
    Criterion::default()
        .sample_size(SAMPLES)
        .warm_up_time(std::time::Duration::from_millis(1))
        .measurement_time(std::time::Duration::from_millis(1))
}

criterion_group!(
    name = server_benches;
    config = twenty_runs();
    targets = end_to_end_protocol
);
criterion_main!(server_benches);
