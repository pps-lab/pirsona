//! Measure noise in the wire response before final plaintext rounding.
use spiral_rs::{client::Client, util::params_from_json};
use zk_passkeys::{
    error_estimates::{FAILURE_BOUND_MODEL, log2_query_failure_bound, response_noise_envelope},
    keyword_pir::get_cuckoo_params,
    spiral_db_utils::*,
};

fn main() {
    let trials: usize = std::env::args()
        .nth(1)
        .map(|s| s.parse().unwrap())
        .unwrap_or(100);
    println!(
        "height,trial,index,max_noise_q1,predicted_envelope_q1,log2_envelope_tail,log2_decode_failure,decode_ok,bound_model"
    );
    for (height, json) in [
        (20, MB_4_NETWORK),
        (22, MB_17_NETWORK),
        (24, MB_67_NETWORK),
        (26, MB_268_NETWORK),
        (28, GB_1_NETWORK),
    ] {
        let params = params_from_json(&json.replace('\'', "\""));
        // These presets store one byte per coefficient with no record padding.
        assert_eq!(params.pt_modulus, 256);
        let polys = params.instances * params.n * params.n;
        assert_eq!(params.item_size(), polys * params.poly_len);
        let response_count = height + get_cuckoo_params(height).num_tables();
        let tail = -40.0 - (response_count as f64).log2();
        let cap = response_noise_envelope(&params, tail);
        let failure_bound = log2_query_failure_bound(&params);
        let make_poly = |i: usize| {
            let mut bytes = vec![0; params.poly_len];
            fastrand::Rng::with_seed(268 + i as u64).fill(&mut bytes);
            bytes
        };
        let db = SpiralDb::from_packed_data_iterator(
            &params,
            (0..params.num_items() * polys).map(make_poly),
        );
        let mut rng = fastrand::Rng::with_seed(height as u64);
        eprintln!("Height {height}: running {trials} trials");
        for trial in 1..=trials {
            let index = rng.usize(..params.num_items());
            let expected: Vec<u8> = (index * polys..(index + 1) * polys)
                .flat_map(make_poly)
                .collect();
            let mut client = Client::init(&params);
            let keys = client.generate_keys();
            let response = db.process_query(&params, &keys, &client.generate_query(index));
            let mut max_error = 0;
            let mut response_modulus = 0;
            let decoded =
                client.decode_response_with_coefficients(&response, |i, numerator, q2| {
                    response_modulus = q2;
                    let period = (4 * params.pt_modulus) as i64 * q2;
                    let delta = numerator - 4 * q2 * i64::from(expected[i]);
                    let centered = (delta + period / 2).rem_euclid(period) - period / 2;
                    max_error = max_error.max(centered.abs());
                });
            let noise = max_error as f64 / response_modulus as f64;
            let decode_ok = decoded[..expected.len()] == expected;
            println!(
                "{height},{trial},{index},{noise:.9},{cap:.9},{tail:.9},{failure_bound:.9},{decode_ok},{FAILURE_BOUND_MODEL}"
            );
        }
    }
}
