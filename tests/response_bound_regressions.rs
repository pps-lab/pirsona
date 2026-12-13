use spiral_rs::client::{Client, PublicParameters, Query};
use zk_passkeys::{
    error_estimates::{log2_query_failure_certificate, shared_noise_envelope},
    spiral_db_utils::{SpiralDb, get_spiral_mb_params, get_spiral_treepir_params, items_per_ctxt},
};

fn measured_error(client: &Client<'_>, response: &[u8], expected: &[u8]) -> (Vec<u8>, f64) {
    let mut maximum = 0.0_f64;
    let decoded = client.decode_response_with_coefficients(response, |i, r, q2| {
        let period = 1024 * q2; // Both test families use p=256, q1=4p.
        let delta = r - 4 * q2 * i64::from(expected[i]);
        let centered = (delta + period / 2).rem_euclid(period) - period / 2;
        maximum = maximum.max(centered.unsigned_abs() as f64 / q2 as f64);
    });
    (decoded, maximum)
}

#[test]
fn certified_direct_queries_retrieve_and_stay_within_the_envelope() {
    let mut p = get_spiral_treepir_params(28);
    p.db_dim_1 = 3;
    p.db_dim_2 = 2;
    p.expand_queries = false;
    p.q2_bits = 22;
    let polynomials = p.instances * p.n * p.n;
    let make_poly = |index| {
        let mut bytes = vec![0; p.poly_len];
        fastrand::Rng::with_seed(index as u64).fill(&mut bytes);
        bytes
    };
    let db =
        SpiralDb::from_packed_data_iterator(&p, (0..p.num_items() * polynomials).map(make_poly));
    let envelope = shared_noise_envelope(&p, -80.0);
    assert_eq!(log2_query_failure_certificate(&p), f64::NEG_INFINITY);
    assert!(envelope < 2.0);
    for index in [0, 17, p.num_items() - 1] {
        let expected: Vec<_> = (index * polynomials..(index + 1) * polynomials)
            .flat_map(make_poly)
            .collect();
        let mut client = Client::init(&p);
        let keys = client.generate_keys();
        let response = db.process_query(&p, &keys, &client.generate_query(index));
        let (decoded, noise) = measured_error(&client, &response, &expected);
        assert_eq!(&decoded[..expected.len()], expected);
        assert!(noise <= envelope, "observed {noise}, certified {envelope}");
    }
}

#[test]
fn height28_sparse_boundary_noise_stays_within_the_revised_envelopes() {
    let p = get_spiral_treepir_params(28);
    let mut db = SpiralDb::make_empty(&p);
    let per_item = items_per_ctxt(&p, 32);
    let targets = [17 * per_item, p.num_items() * per_item - 1];
    for (i, &target) in targets.iter().enumerate() {
        db.set_hash_at_idx(&p, [42 + i as u8; 32], target);
    }
    for family in ["old", "network", "rejected"] {
        let mut p = p.clone();
        if family == "old" {
            p = get_spiral_mb_params(1000);
        }
        if family == "rejected" {
            p.t_exp_left = 9;
            p.t_exp_right = 9;
            p.t_gsw = 12;
            p.t_conv = 3;
            p.q2_bits = 22;
        }
        let bound = log2_query_failure_certificate(&p);
        assert_eq!(bound, 0.0);
        let envelope = shared_noise_envelope(&p, -46.0);
        assert!(envelope >= 2.0);
        for trial in 0..3 {
            let mut client = Client::init(&p);
            let keys = client.generate_keys_from_seed([42 + trial; 32]);
            let keys = PublicParameters::deserialize(&p, &keys.serialize());
            for (i, target) in targets.into_iter().enumerate() {
                let mut expected = vec![0; p.item_size()];
                let offset = (target % per_item) * 32;
                expected[offset..offset + 32].fill(42 + i as u8);
                let bytes = client.generate_query(target / per_item).serialize();
                let query = Query::deserialize(&p, &bytes);
                let response = db.process_query(&p, &keys, &query);
                let (_, noise) = measured_error(&client, &response, &expected);
                // These model bounds do not establish a 2^-40 decoding target.
                // Check the declared high-probability noise envelope without
                // asserting that an uncertified parameter set always decodes.
                assert!(
                    noise <= envelope,
                    "{family}, trial {trial}, target {target}: {noise} > {envelope}"
                );
            }
        }
    }
}
