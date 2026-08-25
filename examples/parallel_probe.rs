//! Preliminary experiment (NOT a proposed implementation): how much of the
//! per-sub-database Spiral latency is recoverable by parallelising *inside* one
//! sub-database query, instead of only across sub-databases.
//!
//! spiral_rs::server::process_query only parallelises over `params.instances`,
//! which is 1 for every parameter set this repo uses. So each sub-database query
//! is single threaded, and the wall clock of a KPIR / TreePIR request is roughly
//! one single-threaded Spiral query no matter how many cores the box has.
//!
//! Run with:  cargo run --release --example parallel_probe -- 24 26

use rayon::prelude::*;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::params::Params;
use spiral_rs::poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt};
use spiral_rs::server::{
    encode, expand_query, get_v_folding_neg, pack,
    process_query,
};
use std::time::Instant;
use zk_passkeys::spiral_db_utils::get_spiral_treepir_params;

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// Same arithmetic as spiral_rs::server::multiply_reg_by_database, but the
/// `num_per` outputs are computed independently, so they can run in parallel.
fn multiply_reg_by_database_par(
    out: &mut [PolyMatrixNTT],
    db: &[u64],
    v_firstdim: &[u64],
    params: &Params,
    dim0: usize,
    num_per: usize,
) {
    let poly_len = params.poly_len;
    let crt_count = params.crt_count;
    let m0 = params.moduli[0] as u128;
    let m1 = params.moduli[1] as u128;

    out.par_iter_mut().enumerate().for_each(|(i, out_i)| {
        for z in 0..poly_len {
            let idx_a_base = z * (dim0 * 2);
            let mut idx_b = z * (num_per * dim0) + i * dim0;

            let mut sums_out_n0_0 = 0u128;
            let mut sums_out_n0_1 = 0u128;
            let mut sums_out_n1_0 = 0u128;
            let mut sums_out_n1_1 = 0u128;

            for jm in 0..dim0 {
                let b = db[idx_b];
                idx_b += 1;

                let v_a0 = v_firstdim[idx_a_base + jm * 2];
                let v_a1 = v_firstdim[idx_a_base + jm * 2 + 1];

                let b_lo = b as u32;
                let b_hi = (b >> 32) as u32;

                let v_a0_lo = v_a0 as u32;
                let v_a0_hi = (v_a0 >> 32) as u32;
                let v_a1_lo = v_a1 as u32;
                let v_a1_hi = (v_a1 >> 32) as u32;

                sums_out_n0_0 += ((v_a0_lo as u64) * (b_lo as u64)) as u128;
                sums_out_n0_1 += ((v_a1_lo as u64) * (b_lo as u64)) as u128;
                sums_out_n1_0 += ((v_a0_hi as u64) * (b_hi as u64)) as u128;
                sums_out_n1_1 += ((v_a1_hi as u64) * (b_hi as u64)) as u128;
            }

            out_i.data[z] = (sums_out_n0_0 % m0) as u64;
            out_i.data[crt_count * poly_len + z] = (sums_out_n0_1 % m0) as u64;
            out_i.data[poly_len + z] = (sums_out_n1_0 % m1) as u64;
            out_i.data[crt_count * poly_len + poly_len + z] = (sums_out_n1_1 % m1) as u64;
        }
    });
}

/// Same arithmetic as spiral_rs::server::fold_ciphertexts; the inner loop over
/// `i` reads v_cts[i] and v_cts[num_per + i] and writes v_cts[i], so the halves
/// can be zipped and run in parallel.
fn fold_ciphertexts_par(
    params: &Params,
    v_cts: &mut Vec<PolyMatrixRaw>,
    v_folding: &Vec<PolyMatrixNTT>,
    v_folding_neg: &Vec<PolyMatrixNTT>,
) {
    use spiral_rs::arith::log2;
    use spiral_rs::gadget::gadget_invert;
    use spiral_rs::poly::{add_into, multiply, to_ntt};

    if v_cts.len() == 1 {
        return;
    }

    let further_dims = log2(v_cts.len() as u64) as usize;
    let ell = v_folding[0].cols / 2;

    let mut num_per = v_cts.len();
    for cur_dim in 0..further_dims {
        num_per = num_per / 2;
        let (lo, hi) = v_cts.split_at_mut(num_per);
        let w_neg = &v_folding_neg[further_dims - 1 - cur_dim];
        let w_pos = &v_folding[further_dims - 1 - cur_dim];

        lo.par_iter_mut()
            .zip(hi[..num_per].par_iter())
            .for_each(|(lo_i, hi_i)| {
                let mut ginv_c = PolyMatrixRaw::zero(params, 2 * ell, 1);
                let mut ginv_c_ntt = PolyMatrixNTT::zero(params, 2 * ell, 1);
                let mut prod = PolyMatrixNTT::zero(params, 2, 1);
                let mut sum = PolyMatrixNTT::zero(params, 2, 1);

                gadget_invert(&mut ginv_c, lo_i);
                to_ntt(&mut ginv_c_ntt, &ginv_c);
                multiply(&mut prod, w_neg, &ginv_c_ntt);
                gadget_invert(&mut ginv_c, hi_i);
                to_ntt(&mut ginv_c_ntt, &ginv_c);
                multiply(&mut sum, w_pos, &ginv_c_ntt);
                add_into(&mut sum, &prod);
                from_ntt(lo_i, &sum);
            });
    }
}

/// A process_query that additionally parallelises over the n*n trials, over the
/// first-dimension multiply, and over the folding tree.
fn process_query_par(
    params: &Params,
    public_params: &spiral_rs::client::PublicParameters,
    query: &spiral_rs::client::Query,
    db: &[u64],
) -> Vec<u8> {
    let dim0 = 1 << params.db_dim_1;
    let num_per = 1 << params.db_dim_2;
    let db_slice_sz = dim0 * num_per * params.poly_len;

    let (v_reg_reoriented, v_folding) = expand_query(params, public_params, query);
    let v_folding_neg = get_v_folding_neg(params, &v_folding);
    let v_packing = public_params.v_packing.as_ref();

    let v_packed_ct = (0..params.instances)
        .into_par_iter()
        .map(|instance| {
            // Parallel over the n*n trials, which spiral_rs runs sequentially.
            let mut v_ct: Vec<PolyMatrixRaw> = (0..(params.n * params.n))
                .into_par_iter()
                .map(|trial| {
                    let idx = (instance * (params.n * params.n) + trial) * db_slice_sz;
                    let cur_db = &db[idx..(idx + db_slice_sz)];

                    let mut intermediate: Vec<PolyMatrixNTT> = (0..num_per)
                        .map(|_| PolyMatrixNTT::zero(params, 2, 1))
                        .collect();
                    multiply_reg_by_database_par(
                        &mut intermediate,
                        cur_db,
                        v_reg_reoriented.as_slice(),
                        params,
                        dim0,
                        num_per,
                    );

                    let mut intermediate_raw: Vec<PolyMatrixRaw> = intermediate
                        .par_iter()
                        .map(|x| {
                            let mut r = PolyMatrixRaw::zero(params, 2, 1);
                            from_ntt(&mut r, x);
                            r
                        })
                        .collect();

                    fold_ciphertexts_par(
                        params,
                        &mut intermediate_raw,
                        &v_folding,
                        &v_folding_neg,
                    );
                    intermediate_raw.swap_remove(0)
                })
                .collect();
            v_ct.truncate(params.n * params.n);

            pack(params, &v_ct, &v_packing).raw()
        })
        .collect();

    encode(params, &v_packed_ct)
}

fn main() {
    let heights: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let heights = if heights.is_empty() {
        vec![24, 26]
    } else {
        heights
    };

    println!("rayon threads = {}", rayon::current_num_threads());

    for height in heights {
        let params = get_spiral_treepir_params(height);
        let dim0 = 1usize << params.db_dim_1;
        let num_per = 1usize << params.db_dim_2;
        let db_size_words = params.instances * params.n * params.n * dim0 * num_per * params.poly_len;

        println!(
            "\n===== height {} (n={} nu1={} nu2={} inst={}, db {:.2} GB of u64) =====",
            height,
            params.n,
            params.db_dim_1,
            params.db_dim_2,
            params.instances,
            (db_size_words * 8) as f64 / 1e9
        );

        // Random-ish database so the compiler cannot exploit zeros.
        let mut db = AlignedMemory64::new(db_size_words);
        db.as_mut_slice()
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, w)| {
                let v = (i as u64).wrapping_mul(0x9E3779B97F4A7C15);
                *w = (v & 0xFFFFFF) | ((v >> 24) & 0xFFFFFF) << 32;
            });

        let mut client = SpiralClient::init(&params);
        let pub_params = client.generate_keys();
        let query = client.generate_query(params.num_items() / 3);

        // Correctness: the parallel path must produce the same bytes.
        let base = process_query(&params, &pub_params, &query, db.as_slice());
        let par = process_query_par(&params, &pub_params, &query, db.as_slice());
        println!(
            "  identical response: {}  ({} bytes)",
            base == par,
            base.len()
        );

        let reps = if height >= 26 { 3 } else { 5 };

        let t = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(process_query(&params, &pub_params, &query, db.as_slice()));
        }
        let t_base = ms(t.elapsed()) / reps as f64;

        let t = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(process_query_par(&params, &pub_params, &query, db.as_slice()));
        }
        let t_par = ms(t.elapsed()) / reps as f64;

        println!("  spiral_rs process_query : {:9.2} ms", t_base);
        println!("  inner-parallel variant  : {:9.2} ms", t_par);
        println!("  speedup                 : {:9.2}x", t_base / t_par);
    }
}
