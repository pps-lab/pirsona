//! Measure one TreePIR and one KPIR sub-database serially with shared keys.
use spiral_rs::{client::Client, util::params_from_json};
use std::time::Instant;
use zk_passkeys::spiral_db_utils::*;
fn main() {
    let a: Vec<usize> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let height = a[0];
    let tree_json = match height {
        19 => MB_2_NETWORK,
        20 => MB_4_NETWORK,
        21 => MB_8_NETWORK,
        22 => MB_17_NETWORK,
        23 => MB_34_NETWORK,
        24 => MB_67_NETWORK,
        25 => MB_134_NETWORK,
        26 => MB_268_NETWORK,
        27 => MB_536_NETWORK,
        28 => GB_1_NETWORK,
        _ => panic!("height"),
    };
    let tree = params_from_json(&tree_json.replace(char::from(39), "\""));
    let mut kpir = tree.clone();
    kpir.db_dim_1 = a[1];
    kpir.db_dim_2 = a[2];
    let seed = [42; 32];
    let same = tree.num_items() == kpir.num_items();
    let (large, small) = if tree.num_items() >= kpir.num_items() {
        (&tree, &kpir)
    } else {
        (&kpir, &tree)
    };
    let keys = Client::init(large).generate_keys_from_seed(seed);
    let truncated = if same {
        None
    } else {
        Some(truncate_public_parameters(large, &keys, small).unwrap())
    };
    let test = |params: &spiral_rs::params::Params, is_large: bool| {
        let mut client = Client::init(params);
        client.generate_secret_keys_from_seed(seed);
        let mut db = SpiralDb::make_empty(params);
        let index = params.num_items() - 1;
        let hash = [42; 32];
        let hash_index = index * items_per_ctxt(params, 32);
        db.set_hash_at_idx(params, hash, hash_index);
        let query = client.generate_query(index);
        let pubkeys = if is_large {
            &keys
        } else {
            truncated.as_ref().unwrap_or(&keys)
        };
        let warm = db.process_query(params, pubkeys, &query);
        let result = client.decode_response(&warm);
        assert_eq!(
            extract_hash_from_response(params, &result, hash_index),
            hash
        );
        let mut times = Vec::new();
        for _ in 0..3 {
            let start = Instant::now();
            let response = db.process_query(params, pubkeys, &query);
            times.push(start.elapsed().as_secs_f64() * 1000.);
            std::hint::black_box(response);
        }
        times.sort_by(f64::total_cmp);
        times[1]
    };
    let tree_ms = test(&tree, std::ptr::eq(large, &tree));
    let kpir_ms = test(&kpir, std::ptr::eq(large, &kpir));
    println!(
        "{height},{},{},{},{tree_ms:.3},{kpir_ms:.3}",
        a[1], a[2], a[3]
    );
}
