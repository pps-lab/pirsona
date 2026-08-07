//! Benchmarks for the end-to-end protocol latency. These include (for various database heights)

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use zk_passkeys::client::*;
use zk_passkeys::server::*;
use zk_passkeys::spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params};

const TEST_HEIGHT_RANGE: [usize; 2] = [20, 22];

fn end_to_end_protocol(c: &mut Criterion) {
    todo!();
    for height in TEST_HEIGHT_RANGE {
        let mut group = c.benchmark_group(format!("e2e_protocol_height_{}", height));


        let server = Server::random_db(1 << height);
        let desired_item = server.get_random_element();

        let kpir_params = get_spiral_kpir_params(height);
        let mut kpir_client = Client::init(&kpir_params, height);


        c.bench_function("kpir_query_gen", |b| {
            b.iter(|| {
                kpir_client.make_kpir_query(desired_item.cred_id().clone());
            })
        });

        let kpir_query = kpir_client.make_kpir_query(desired_item.cred_id().clone());

        c.bench_function("kpir_query_eval", |b| {
            b.iter(|| {
                server.process_keyword_pir_request(kpir_query);
            })
        });

        let server_kpir_response = server.process_keyword_pir_request(kpir_query);

        c.bench_function("kpir_response_process", |b| {
            b.iter(|| {
                kpir_client.process_kpir_response(server_kpir_response);
            })
        });

        let potential_indices = kpir_client.process_kpir_response(server_kpir_response);
        println!("Retrieved {} potential indices", potential_indices.len());

        let treepir_params = get_spiral_treepir_params(height);
        let mut treepir_client = Client::init(&treepir_params, height);
        
        c.bench_function("treepir_query_gen", |b| {
            b.iter(|| {
                potential_indices.iter().for_each(|idx| {
                    treepir_client.make_treepir_query(*idx);
                });
            })
        });

        let treepir_queries: Vec<TreePirQuery> = potential_indices.iter().map(|idx| {
                    treepir_client.make_treepir_query(*idx)
            }).collect();

        
        c.bench_function("treepir_query_eval", |b| {
            b.iter(|| {
                treepir_queries.iter().for_each(|query| {
                    server.process_tree_pir_request(*query);
                });
            })
        });

        let server_responses: Vec<TreePirResponse> = treepir_queries.iter().map(|query| {
                    server.process_tree_pir_request(*query)
                }).collect();
        
        c.bench_function("treepir_query_eval", |b| {
            b.iter(|| {
                treepir_queries.iter().for_each(|query| {
                    server.process_tree_pir_request(*query);
                });
            })
        });

        let result = potential_indices
            .iter()
            .map(|idx| {
                let query = treepir_client.make_treepir_query(*idx);
                let server_treepir_response = server.process_tree_pir_request(query);
                let potential_path =
                    treepir_client.process_treepir_response(server_treepir_response);
                server
                    .tree_db
                    .valid_path(&potential_path, desired_item.p_key(), *idx)
            })
            .any(|valid| valid);

        assert!(result);
    }
}

criterion_group!(
    name=server_benches;
    config = Criterion::default();
    targets = end_to_end_protocol
);
criterion_main!(server_benches);
