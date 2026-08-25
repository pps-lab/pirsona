//! Version check against `AWS Benchmarks/network.tex`.
//!
//! Message sizes follow entirely from the Spiral and cuckoo parameters and the
//! protocol structure, so unlike timings they are hardware independent. If the
//! current tree matches the tree the published numbers came from, every row here
//! reproduces exactly.
//!
//! Run with:  cargo run --release --example network_check

use spiral_rs::arith::log2_ceil;
use spiral_rs::client::{Client as SpiralClient, PublicParameters};
use spiral_rs::params::Params;
use zk_passkeys::keyword_pir::get_cuckoo_params;
use zk_passkeys::spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params};

const HEIGHTS: [usize; 5] = [20, 22, 24, 26, 28];

/// The published table, in MB.
const PUB_PARAMS: [f64; 5] = [6.8, 7.8, 7.9, 8.1, 8.3];
const TREEPIR_QUERY: [f64; 5] = [0.33, 0.36, 0.39, 0.43, 0.46];
const TREEPIR_RESP: [f64; 5] = [0.15, 0.17, 0.18, 0.53, 0.57];
const KPIR_QUERY: [f64; 5] = [0.18, 0.18, 0.18, 0.18, 0.18];
const KPIR_RESP: [f64; 5] = [0.085, 0.085, 0.085, 0.23, 0.23];
const TOTAL: [f64; 5] = [7.6, 8.6, 8.8, 9.5, 9.8];

/// Size of one Spiral response, matching what `spiral_rs::server::encode` emits.
fn response_bytes(params: &Params) -> usize {
    let q1_bits = log2_ceil(4 * params.pt_modulus) as usize;
    let q2_bits = params.q2_bits as usize;
    let num_bits = params.instances
        * (q2_bits * params.n * params.poly_len + q1_bits * params.n * params.n * params.poly_len);
    num_bits.div_ceil(64) * 8
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

/// The published table is rounded to two significant figures, and its "total"
/// row sums the already-rounded entries, so exact equality is the wrong test.
/// Rounding a value whose leading digit is 1 to two significant figures can
/// move it by up to ~3.3%, so that is the width of "agrees with the table".
const TOLERANCE: f64 = 0.035;

fn rel_error(measured: f64, published: f64) -> f64 {
    (measured - published) / published
}

fn main() {
    println!(
        "{:>3}  {:<24} {:>11} {:>11} {:>8}  {}",
        "h", "quantity", "measured MB", "published", "diff", "verdict"
    );
    println!("{}", "-".repeat(82));

    let mut all_match = true;
    let mut worst = 0.0f64;

    for (i, height) in HEIGHTS.iter().copied().enumerate() {
        let tree_params = get_spiral_treepir_params(height);
        let kpir_params = get_spiral_kpir_params(height);
        let cuckoo = get_cuckoo_params(height);
        let tables = cuckoo.num_tables();

        // Public parameters: generated once by the client and uploaded. Checked
        // both ways, since a mismatch between them would itself be a red flag.
        let mut client = SpiralClient::init(&tree_params);
        let serialized = PublicParameters::serialize(&client.generate_keys()).len();
        assert_eq!(
            serialized,
            tree_params.setup_bytes(),
            "serialized public parameters disagree with Params::setup_bytes at h={height}"
        );

        // One Spiral query and one Spiral response per sub-database.
        let rows: [(&str, f64, f64); 6] = [
            ("Spiral public params", mb(serialized), PUB_PARAMS[i]),
            (
                "TreePIR query",
                mb(height * tree_params.query_bytes()),
                TREEPIR_QUERY[i],
            ),
            (
                "TreePIR response",
                mb(height * response_bytes(&tree_params)),
                TREEPIR_RESP[i],
            ),
            (
                "KPIR query",
                mb(tables * kpir_params.query_bytes()),
                KPIR_QUERY[i],
            ),
            (
                "KPIR response",
                mb(tables * response_bytes(&kpir_params)),
                KPIR_RESP[i],
            ),
            (
                "Total communication",
                mb(serialized
                    + height * (tree_params.query_bytes() + response_bytes(&tree_params))
                    + tables * (kpir_params.query_bytes() + response_bytes(&kpir_params))
                    + 28_000), // ZK proof, taken from the published table
                TOTAL[i],
            ),
        ];

        for (name, measured, published) in rows {
            let err = rel_error(measured, published);
            let ok = err.abs() <= TOLERANCE;
            all_match &= ok;
            worst = worst.max(err.abs());
            println!(
                "{:>3}  {:<24} {:>11.4} {:>11.3} {:>7.1}%  {}",
                height,
                name,
                measured,
                published,
                err * 100.0,
                if ok { "match" } else { "DIFFERS" }
            );
        }
        println!();
    }

    println!("largest deviation from the published table: {:.1}%", worst * 100.0);
    println!(
        "{}",
        if all_match {
            "All rows reproduce the published network table (within reporting rounding)."
        } else {
            "SOME ROWS DIFFER: this tree is not the tree the published numbers came from."
        }
    );
}
