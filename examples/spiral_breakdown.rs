//! Breaks a single Spiral sub-database query into its phases so we can see where
//! the per-sub-database (single-threaded) latency actually goes.
//!
//! Run with:  cargo run --release --example spiral_breakdown -- 20 22 24

use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::params::Params;
use spiral_rs::poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt};
use spiral_rs::server::{
    encode, expand_query, fold_ciphertexts, get_v_folding_neg, multiply_reg_by_database, pack,
    process_query,
};
use std::time::Instant;
use zk_passkeys::spiral_db_utils::get_spiral_treepir_params;

fn describe(params: &Params) -> String {
    let dim0 = 1usize << params.db_dim_1;
    let num_per = 1usize << params.db_dim_2;
    format!(
        "n={} nu1={} nu2={} inst={} | dim0={} num_per={} items={} item_size={}B | plaintext cap={:.1}MB db words={:.0}M ({:.1}GB)",
        params.n,
        params.db_dim_1,
        params.db_dim_2,
        params.instances,
        dim0,
        num_per,
        params.num_items(),
        params.db_item_size,
        (params.num_items() * params.db_item_size) as f64 / 1e6,
        (params.instances * params.n * params.n * params.num_items() * params.poly_len) as f64
            / 1e6,
        (params.instances * params.n * params.n * params.num_items() * params.poly_len * 8) as f64
            / 1e9,
    )
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let heights: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let heights = if heights.is_empty() {
        vec![20, 22, 24]
    } else {
        heights
    };

    println!("rayon threads = {}", rayon::current_num_threads());

    for height in heights {
        let params = get_spiral_treepir_params(height);
        println!("\n===== height {} =====\n  {}", height, describe(&params));

        let dim0 = 1usize << params.db_dim_1;
        let num_per = 1usize << params.db_dim_2;
        let db_slice_sz = dim0 * num_per * params.poly_len;
        let db_size_words = params.instances * params.n * params.n * db_slice_sz;

        // Zero database: the arithmetic cost is data independent, only the
        // allocation is skipped versus a real database.
        let t = Instant::now();
        let db = AlignedMemory64::new(db_size_words);
        println!("  alloc db                : {:9.2} ms", ms(t.elapsed()));

        let t = Instant::now();
        let mut client = SpiralClient::init(&params);
        let pub_params = client.generate_keys();
        println!("  client keygen           : {:9.2} ms", ms(t.elapsed()));

        let t = Instant::now();
        let query = client.generate_query(params.num_items() / 3);
        println!("  query gen               : {:9.2} ms", ms(t.elapsed()));

        // ---- phase breakdown, mirroring spiral_rs::server::process_query ----
        let t = Instant::now();
        let (v_reg_reoriented, v_folding) = expand_query(&params, &pub_params, &query);
        let t_expand = t.elapsed();

        let t = Instant::now();
        let v_folding_neg = get_v_folding_neg(&params, &v_folding);
        let t_folding_neg = t.elapsed();

        let mut t_mul = std::time::Duration::ZERO;
        let mut t_inv_ntt = std::time::Duration::ZERO;
        let mut t_fold = std::time::Duration::ZERO;
        let mut t_pack = std::time::Duration::ZERO;

        let mut v_packed_ct: Vec<PolyMatrixRaw> = Vec::new();
        for instance in 0..params.instances {
            let mut intermediate = Vec::with_capacity(num_per);
            let mut intermediate_raw = Vec::with_capacity(num_per);
            for _ in 0..num_per {
                intermediate.push(PolyMatrixNTT::zero(&params, 2, 1));
                intermediate_raw.push(PolyMatrixRaw::zero(&params, 2, 1));
            }
            let mut v_ct = Vec::new();

            for trial in 0..(params.n * params.n) {
                let idx = (instance * (params.n * params.n) + trial) * db_slice_sz;
                let cur_db = &db.as_slice()[idx..(idx + db_slice_sz)];

                let t = Instant::now();
                multiply_reg_by_database(
                    &mut intermediate,
                    cur_db,
                    v_reg_reoriented.as_slice(),
                    &params,
                    dim0,
                    num_per,
                );
                t_mul += t.elapsed();

                let t = Instant::now();
                for i in 0..intermediate.len() {
                    from_ntt(&mut intermediate_raw[i], &intermediate[i]);
                }
                t_inv_ntt += t.elapsed();

                let t = Instant::now();
                fold_ciphertexts(&params, &mut intermediate_raw, &v_folding, &v_folding_neg);
                t_fold += t.elapsed();

                v_ct.push(intermediate_raw[0].clone());
            }

            let t = Instant::now();
            let packed_ct = pack(&params, &v_ct, &pub_params.v_packing.as_ref());
            v_packed_ct.push(packed_ct.raw());
            t_pack += t.elapsed();
        }

        let t = Instant::now();
        let response = encode(&params, &v_packed_ct);
        let t_encode = t.elapsed();

        let phases = ms(t_expand)
            + ms(t_folding_neg)
            + ms(t_mul)
            + ms(t_inv_ntt)
            + ms(t_fold)
            + ms(t_pack)
            + ms(t_encode);

        println!("  --- server, by phase ---");
        println!(
            "  expand_query            : {:9.2} ms  ({:5.1}%)",
            ms(t_expand),
            100.0 * ms(t_expand) / phases
        );
        println!(
            "  get_v_folding_neg       : {:9.2} ms  ({:5.1}%)",
            ms(t_folding_neg),
            100.0 * ms(t_folding_neg) / phases
        );
        println!(
            "  multiply_reg_by_database: {:9.2} ms  ({:5.1}%)",
            ms(t_mul),
            100.0 * ms(t_mul) / phases
        );
        println!(
            "  from_ntt (intermediate) : {:9.2} ms  ({:5.1}%)",
            ms(t_inv_ntt),
            100.0 * ms(t_inv_ntt) / phases
        );
        println!(
            "  fold_ciphertexts        : {:9.2} ms  ({:5.1}%)",
            ms(t_fold),
            100.0 * ms(t_fold) / phases
        );
        println!(
            "  pack                    : {:9.2} ms  ({:5.1}%)",
            ms(t_pack),
            100.0 * ms(t_pack) / phases
        );
        println!(
            "  encode                  : {:9.2} ms  ({:5.1}%)",
            ms(t_encode),
            100.0 * ms(t_encode) / phases
        );
        println!("  sum of phases           : {:9.2} ms", phases);
        println!("  response bytes          : {}", response.len());

        // Whole-call reference number for the same sub-database.
        let t = Instant::now();
        let r = process_query(&params, &pub_params, &query, db.as_slice());
        println!(
            "  process_query (1 sub-db): {:9.2} ms  (resp {} B)",
            ms(t.elapsed()),
            r.len()
        );
    }
}
