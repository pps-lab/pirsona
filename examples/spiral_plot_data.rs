//! Serialized setup sizes for the Spiral comparison plots. New setups are
//! shared across the protocol's TreePIR and KPIR query shapes; failure bounds
//! describe one TreePIR sub-database response, as in the latency measurements.
use spiral_rs::{client::Client, poly::PolyMatrixNTT, util::params_from_json};
use zk_passkeys::{
    error_estimates::{FAILURE_BOUND_MODEL, log2_query_failure_bound, response_noise_envelope},
    spiral_db_utils::{MB_1_NETWORK, get_spiral_mb_params, protocol_params},
};

fn expansion_bytes(keys: &Option<Vec<PolyMatrixNTT<'_>>>) -> usize {
    keys.iter()
        .flatten()
        .map(|matrix| {
            // Seeded serialization omits the first row and writes raw coefficients.
            (matrix.rows - 1) * matrix.cols * matrix.params.poly_len * size_of::<u64>()
        })
        .sum()
}

fn main() {
    println!(
        "height,size_mb,preset,left_bytes,right_bytes,other_bytes,public_bytes,log2_failure,bound_model,query_signature,envelope_tail_log2,envelope_q1"
    );
    let sizes =
        std::iter::once((0, 1)).chain((19..=28).zip([2, 4, 8, 17, 34, 67, 134, 268, 536, 1000]));
    for (height, size_mb) in sizes {
        for preset in ["Old", "New"] {
            let (query, setup) = if preset == "Old" {
                let params = get_spiral_mb_params(size_mb);
                (params.clone(), params)
            } else if height == 0 {
                let params = params_from_json(&MB_1_NETWORK.replace('\'', "\""));
                (params.clone(), params)
            } else {
                let (tree, _, shared) = protocol_params(height);
                (tree.clone(), shared.clone())
            };
            let keys = Client::init(&setup).generate_keys_from_seed([42; 32]);
            let total = keys.serialize().len();
            assert_eq!(total, setup.setup_bytes());
            let left = expansion_bytes(&keys.v_expansion_left);
            let right = expansion_bytes(&keys.v_expansion_right);
            let other = total - left - right;
            let signature = [
                query.poly_len as u128,
                query.crt_count as u128,
                query.moduli[0] as u128,
                query.moduli[1] as u128,
                query.modulus as u128,
                query.n as u128,
                query.pt_modulus as u128,
                query.q2_bits as u128,
                query.t_gsw as u128,
                query.t_conv as u128,
                query.t_exp_left as u128,
                query.t_exp_right as u128,
                query.db_dim_1 as u128,
                query.db_dim_2 as u128,
                query.instances as u128,
                query.db_item_size as u128,
                query.version as u128,
                query.expand_queries as u128,
                query.noise_width.to_bits() as u128,
            ]
            .map(|value| value.to_string())
            .join(":");
            println!(
                "{height},{size_mb},{preset},{left},{right},{other},{total},{},{FAILURE_BOUND_MODEL},{signature},-46,{}",
                log2_query_failure_bound(&query),
                response_noise_envelope(&query, -46.0)
            );
        }
    }
}
