//! Benchmarks each phase of the full protocol.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use zk_passkeys::client::Client;
use zk_passkeys::server::Server;
use zk_passkeys::spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params};

const TEST_HEIGHT_RANGE: [usize; 1] = [20];

fn end_to_end_protocol(c: &mut Criterion) {
    for height in TEST_HEIGHT_RANGE {
        let server = Server::random_db(1 << height);
        let desired_item = server.get_random_element();
        let mut group = c.benchmark_group(format!("full_protocol_height_{height}"));

        let kpir_params = get_spiral_kpir_params(height);
        let mut kpir_client = Client::init(&kpir_params, height);

        group.bench_function("kpir_query_generation", |b| {
            b.iter(|| kpir_client.make_kpir_query(black_box(desired_item.cred_id().clone())))
        });

        // Reuse one query for server evaluation so query generation is not timed again.
        let kpir_query = kpir_client.make_kpir_query(desired_item.cred_id().clone());
        group.bench_function("kpir_server_evaluation", |b| {
            b.iter(|| black_box(server.process_keyword_pir_request(black_box(&kpir_query))))
        });

        // Reuse the server output for response processing. Criterion performs the
        // clone in its untimed setup closure because processing consumes a response.
        let kpir_response = server.process_keyword_pir_request(&kpir_query);
        group.bench_function("kpir_response_processing", |b| {
            b.iter_batched(
                || kpir_response.clone(),
                |response| black_box(kpir_client.process_kpir_response(response)),
                BatchSize::LargeInput,
            )
        });

        let candidates = kpir_client.process_kpir_response(kpir_response);
        let (leaf_idx, public_key) = candidates
            .into_iter()
            .find(|(leaf_idx, public_key)| {
                *leaf_idx == desired_item.leaf_idx() && public_key == desired_item.p_key()
            })
            .expect("KPIR response did not contain the requested credential");

        // The real protocol's callee selects one candidate before TreePIR. The known
        // matching candidate stands in for that selection in this benchmark.
        let treepir_params = get_spiral_treepir_params(height);
        let mut treepir_client = Client::init(&treepir_params, height);

        group.bench_function("treepir_query_generation", |b| {
            b.iter(|| treepir_client.make_treepir_query(black_box(leaf_idx)))
        });

        let treepir_query = treepir_client.make_treepir_query(leaf_idx);
        group.bench_function("treepir_server_evaluation", |b| {
            b.iter(|| black_box(server.process_tree_pir_request(black_box(&treepir_query))))
        });

        let treepir_response = server.process_tree_pir_request(&treepir_query);
        group.bench_function("treepir_response_processing", |b| {
            b.iter_batched(
                || treepir_response.clone(),
                |response| black_box(treepir_client.process_treepir_response(response)),
                BatchSize::LargeInput,
            )
        });

        let merkle_path = treepir_client.process_treepir_response(treepir_response);
        assert!(server.valid_tree_path(&merkle_path, &public_key, leaf_idx));
        group.finish();
    }
}

criterion_group!(
    name = server_benches;
    config = Criterion::default();
    targets = end_to_end_protocol
);
criterion_main!(server_benches);
