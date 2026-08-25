//! t_exp_right also drives client public-parameter generation and upload size,
//! which the AWS runs measure at ~360 ms and are on the client's critical path.

use spiral_rs::client::{Client as SpiralClient, PublicParameters};
use spiral_rs::util::params_from_json;
use std::time::Instant;

fn cfg(n: usize, nu1: usize, nu2: usize, t_right: usize, t_left: usize) -> String {
    format!(
        r#"{{"n": {n}, "nu_1": {nu1}, "nu_2": {nu2}, "p": 256, "q2_bits": 20,
            "t_gsw": 8, "t_conv": 4, "t_exp_left": {t_left},
            "t_exp_right": {t_right}, "instances": 1}}"#
    )
}

fn main() {
    println!(
        "  {:>12} {:>12} {:>14} {:>16}",
        "t_exp_right", "t_exp_left", "keygen ms", "pub params KB"
    );
    // height 24 shape
    for (t_right, t_left) in [(56, 8), (32, 8), (16, 8), (8, 8)] {
        let params = params_from_json(&cfg(1, 9, 6, t_right, t_left));

        let reps = 5;
        let t = Instant::now();
        let mut bytes = 0;
        for _ in 0..reps {
            let mut client = SpiralClient::init(&params);
            let pp = client.generate_keys();
            bytes = PublicParameters::serialize(&pp).len();
            std::hint::black_box(&pp);
        }
        println!(
            "  {:>12} {:>12} {:>14.2} {:>16.1}",
            t_right,
            t_left,
            t.elapsed().as_secs_f64() * 1e3 / reps as f64,
            bytes as f64 / 1024.0
        );
    }
}
