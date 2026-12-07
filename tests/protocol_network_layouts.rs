use spiral_rs::client::{Client as SpiralClient, PublicParameters};
use zk_passkeys::{
    client::{Client, TreePirQuery},
    error_estimates::{
        log2_protocol_failure_bound, log2_query_failure_certificate,
        total_network_bytes_with_params,
    },
    keyword_pir::{compatible_params, get_cuckoo_params, get_original_cuckoo_params},
    server::Server,
    spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params, protocol_params},
};

#[test]
fn shared_setups_cover_every_height() {
    for height in 19..=28 {
        let (tree, kpir, setup) = protocol_params(height);
        assert_eq!(*tree, get_spiral_treepir_params(height));
        assert_eq!(*kpir, get_spiral_kpir_params(height));
        let cuckoo = get_cuckoo_params(height);
        let baseline = total_network_bytes_with_params(&get_original_cuckoo_params(height), tree);
        let total = total_network_bytes_with_params(&cuckoo, tree) + setup.setup_bytes()
            - tree.setup_bytes();
        assert!(
            total * 10 <= baseline * 11,
            "network budget at height {height}"
        );
        compatible_params(&cuckoo, kpir);
        // These historical layouts were selected with the invalidated variance
        // heuristic. Keep shape/network checks, but explicitly record that the
        // conservative estimator cannot certify their old 2^-40 claim.
        assert_eq!(log2_query_failure_certificate(tree), 0.0);
        assert_eq!(log2_query_failure_certificate(kpir), 0.0);
        assert!(log2_protocol_failure_bound(height, tree, kpir, cuckoo.num_tables()) < -40.0);
        assert!(setup.g() >= tree.g() && setup.g() >= kpir.g());
        assert!(setup.stop_round() >= tree.stop_round() && setup.stop_round() >= kpir.stop_round());
        let keys = SpiralClient::init(setup).generate_keys_from_seed([42; 32]);
        let bytes = keys.serialize();
        assert_eq!(bytes.len(), setup.setup_bytes());
        assert_eq!(
            PublicParameters::deserialize(setup, &bytes).serialize(),
            bytes
        );
    }
}

fn round_trip(height: usize) {
    let (tree, kpir, _) = protocol_params(height);
    let mut server = Server::new(height);
    let id = vec![42; 64];
    let mut key = [42; 33];
    key[32] = 1;
    server.add_user(id.clone(), key);
    let mut client = Client::init(kpir, height);
    let request = client.make_kpir_query(id);
    let response = server.process_keyword_pir_request(&request);
    let matches = client.process_kpir_response(response);
    assert!(matches.contains(&(0, key)));
    let bytes = client.make_serialized_treepir_query(0);
    let request = TreePirQuery::deserialize(tree, height, &bytes);
    let response = server.process_tree_pir_request(&request);
    let path = client.process_treepir_response(response);
    assert!(server.valid_tree_path(&path, &key, 0));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            server.process_tree_pir_request(&request)
        }))
        .is_err()
    );
}

#[test]
fn protocol_height_19_larger_kpir() {
    round_trip(19);
}

#[test]
fn protocol_height_20_equal_shapes() {
    round_trip(20);
}

#[test]
fn protocol_height_22_larger_kpir() {
    round_trip(22);
}

#[test]
fn protocol_height_23_different_split_same_capacity() {
    round_trip(23);
}
