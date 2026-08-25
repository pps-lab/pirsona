//! Preliminary experiment: expand_query is the dominant cost at heights <= 24,
//! and its cost is driven by `t_exp_right` (56 in every parameter set here).
//! This probe times expansion for smaller t_exp_right and checks, with a real
//! database and a real client round-trip, whether the answer is still correct.
//!
//! Correctness here is a smoke test on one index, NOT a noise analysis.
//!
//! Run with:  cargo run --release --example texp_probe -- 20 24

use spiral_rs::client::Client as SpiralClient;
use spiral_rs::server::{expand_query, generate_random_db_and_get_item, process_query};
use spiral_rs::util::params_from_json;
use std::time::Instant;

fn cfg(n: usize, nu1: usize, nu2: usize, t_exp_right: usize, t_exp_left: usize) -> String {
    format!(
        r#"{{"n": {n}, "nu_1": {nu1}, "nu_2": {nu2}, "p": 256, "q2_bits": 20,
            "t_gsw": 8, "t_conv": 4, "t_exp_left": {t_exp_left},
            "t_exp_right": {t_exp_right}, "instances": 1}}"#
    )
}

// (n, nu_1, nu_2) used by get_spiral_treepir_params
fn shape(height: usize) -> (usize, usize, usize) {
    match height {
        20 => (1, 7, 4),
        22 => (1, 8, 5),
        24 => (1, 9, 6),
        26 => (2, 9, 6),
        _ => panic!("unsupported height {height}"),
    }
}

fn main() {
    let heights: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let heights = if heights.is_empty() {
        vec![20, 24]
    } else {
        heights
    };

    println!("rayon threads = {}", rayon::current_num_threads());

    for height in heights {
        let (n, nu1, nu2) = shape(height);
        println!("\n===== height {height} (n={n} nu1={nu1} nu2={nu2}) =====");
        println!(
            "  {:>12} {:>12} {:>16} {:>10} {:>10}",
            "t_exp_right", "t_exp_left", "expand_query ms", "query B", "correct"
        );

        for (t_right, t_left) in [(56, 8), (32, 8), (16, 8), (8, 8), (4, 4), (2, 2)] {
            let params = params_from_json(&cfg(n, nu1, nu2, t_right, t_left));

            let target = params.num_items() / 3;
            let (corr_item, db) = generate_random_db_and_get_item(&params, target);

            let mut client = SpiralClient::init(&params);
            let pub_params = client.generate_keys();
            let query = client.generate_query(target);

            // Time expansion on its own.
            let reps = 3;
            let t = Instant::now();
            for _ in 0..reps {
                std::hint::black_box(expand_query(&params, &pub_params, &query));
            }
            let t_expand = t.elapsed().as_secs_f64() * 1e3 / reps as f64;

            // Full round trip: does the client still recover the right item?
            let response = process_query(&params, &pub_params, &query, db.as_slice());
            let decoded = client.decode_response(&response);
            let expected = corr_item.to_vec(
                spiral_rs::arith::log2_ceil(params.pt_modulus) as usize,
                params.modp_words_per_chunk(),
            );
            let correct = decoded[..expected.len()] == expected[..];

            println!(
                "  {:>12} {:>12} {:>16.2} {:>10} {:>10}",
                t_right,
                t_left,
                t_expand,
                params.query_bytes(),
                correct
            );
        }
    }
}
