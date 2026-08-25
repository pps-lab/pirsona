//! Preliminary experiment: every parameter set here uses p = 256, i.e. 8 bits of
//! plaintext per polynomial coefficient. A Spiral database word is a u64 holding
//! two CRT residues of one coefficient, so p = 256 costs 8 bytes of preprocessed
//! RAM (and one multiply-accumulate of server work) per byte of Merkle tree.
//!
//! Raising p packs more plaintext per coefficient, shrinking both the RAM and the
//! first-dimension multiply proportionally. It also costs noise budget. This probe
//! holds the usable capacity roughly fixed, then times and round-trip checks each p.
//!
//! Correctness here is a smoke test on one index, NOT a noise analysis.
//!
//! Run with:  cargo run --release --example ptmod_probe

use spiral_rs::arith::log2_ceil;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::server::{generate_random_db_and_get_item, process_query};
use spiral_rs::util::params_from_json;
use std::time::Instant;

fn cfg(n: usize, nu1: usize, nu2: usize, p: u64) -> String {
    format!(
        r#"{{"n": {n}, "nu_1": {nu1}, "nu_2": {nu2}, "p": {p}, "q2_bits": 20,
            "t_gsw": 8, "t_conv": 4, "t_exp_left": 8,
            "t_exp_right": 56, "instances": 1}}"#
    )
}

fn main() {
    // Height 24 needs ~44.7 MB per TreePIR sub-database.
    let target_bytes = 44_700_000u64;

    println!("  target capacity {:.1} MB", target_bytes as f64 / 1e6);
    println!(
        "  {:>6} {:>7} {:>5} {:>5} {:>10} {:>12} {:>14} {:>9}",
        "p", "p_bits", "nu1", "nu2", "cap MB", "db RAM GB", "process_q ms", "correct"
    );

    for p in [256u64, 512, 1024, 2048, 4096, 16384, 65536] {
        let p_bits = log2_ceil(p) as usize;
        let n = 1usize;

        // Smallest nu1+nu2 whose capacity covers the target, keeping nu2 <= 6.
        let item_size = n * n * 2048 * p_bits / 8;
        let mut chosen = None;
        for total in 8..=18usize {
            if (1u64 << total) * item_size as u64 >= target_bytes {
                let nu2 = 6.min(total - 7);
                chosen = Some((total - nu2, nu2));
                break;
            }
        }
        let Some((nu1, nu2)) = chosen else { continue };

        let params = params_from_json(&cfg(n, nu1, nu2, p));
        let cap = params.num_items() * params.db_item_size;
        let ram = params.instances * n * n * params.num_items() * params.poly_len * 8;

        let target = params.num_items() / 3;
        let (corr_item, db) = generate_random_db_and_get_item(&params, target);

        let mut client = SpiralClient::init(&params);
        let pub_params = client.generate_keys();
        let query = client.generate_query(target);

        let reps = 3;
        let t = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(process_query(&params, &pub_params, &query, db.as_slice()));
        }
        let elapsed = t.elapsed().as_secs_f64() * 1e3 / reps as f64;

        let response = process_query(&params, &pub_params, &query, db.as_slice());
        let decoded = client.decode_response(&response);
        let expected = corr_item.to_vec(p_bits, params.modp_words_per_chunk());
        let correct = decoded[..expected.len()] == expected[..];

        println!(
            "  {:>6} {:>7} {:>5} {:>5} {:>10.1} {:>12.2} {:>14.2} {:>9}",
            p,
            p_bits,
            nu1,
            nu2,
            cap as f64 / 1e6,
            ram as f64 / 1e9,
            elapsed,
            correct
        );
    }
}
