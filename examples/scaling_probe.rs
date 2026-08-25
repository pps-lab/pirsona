//! How does ONE sub-database Spiral query scale with cores?
//!
//! This is the number that sets KPIR / TreePIR wall-clock latency: our code runs
//! the sub-database queries under an outer par_iter, so on a box with far more
//! cores than sub-databases (11 for KPIR, `height` for TreePIR) each sub-database
//! query has cores to spare. If a single query does not scale, extra cores are wasted.
//!
//! Run with:  cargo run --release --example scaling_probe -- 24 26

use rayon::prelude::*;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::client::Client as SpiralClient;
use spiral_rs::client::{PublicParameters, Query};
use spiral_rs::params::Params;
use spiral_rs::poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, from_ntt};
use spiral_rs::server::{
    encode, expand_query, get_v_folding_neg, pack, process_query,
};
use std::time::Instant;
use zk_passkeys::spiral_db_utils::get_spiral_treepir_params;

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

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

            let mut s00 = 0u128;
            let mut s01 = 0u128;
            let mut s10 = 0u128;
            let mut s11 = 0u128;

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

                s00 += ((v_a0_lo as u64) * (b_lo as u64)) as u128;
                s01 += ((v_a1_lo as u64) * (b_lo as u64)) as u128;
                s10 += ((v_a0_hi as u64) * (b_hi as u64)) as u128;
                s11 += ((v_a1_hi as u64) * (b_hi as u64)) as u128;
            }

            out_i.data[z] = (s00 % m0) as u64;
            out_i.data[crt_count * poly_len + z] = (s01 % m0) as u64;
            out_i.data[poly_len + z] = (s10 % m1) as u64;
            out_i.data[crt_count * poly_len + poly_len + z] = (s11 % m1) as u64;
        }
    });
}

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

fn process_query_par(
    params: &Params,
    public_params: &PublicParameters,
    query: &Query,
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
            let v_ct: Vec<PolyMatrixRaw> = (0..(params.n * params.n))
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
                    fold_ciphertexts_par(params, &mut intermediate_raw, &v_folding, &v_folding_neg);
                    intermediate_raw.swap_remove(0)
                })
                .collect();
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

    for height in heights {
        let params = get_spiral_treepir_params(height);
        let dim0 = 1usize << params.db_dim_1;
        let num_per = 1usize << params.db_dim_2;
        let db_words = params.instances * params.n * params.n * dim0 * num_per * params.poly_len;

        println!(
            "\n===== height {} (n={} nu1={} nu2={}, {:.2} GB of u64 per sub-db) =====",
            height,
            params.n,
            params.db_dim_1,
            params.db_dim_2,
            (db_words * 8) as f64 / 1e9
        );

        let mut db = AlignedMemory64::new(db_words);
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

        println!(
            "  {:>7}  {:>14}  {:>14}  {:>8}",
            "threads", "spiral_rs (ms)", "inner-par (ms)", "speedup"
        );

        for threads in [1usize, 2, 4, 8, 15] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();

            let reps = if height >= 26 { 2 } else { 3 };

            let t_base = pool.install(|| {
                // warm up
                std::hint::black_box(process_query(&params, &pub_params, &query, db.as_slice()));
                let t = Instant::now();
                for _ in 0..reps {
                    std::hint::black_box(process_query(
                        &params,
                        &pub_params,
                        &query,
                        db.as_slice(),
                    ));
                }
                ms(t.elapsed()) / reps as f64
            });

            let t_par = pool.install(|| {
                std::hint::black_box(process_query_par(
                    &params,
                    &pub_params,
                    &query,
                    db.as_slice(),
                ));
                let t = Instant::now();
                for _ in 0..reps {
                    std::hint::black_box(process_query_par(
                        &params,
                        &pub_params,
                        &query,
                        db.as_slice(),
                    ));
                }
                ms(t.elapsed()) / reps as f64
            });

            println!(
                "  {:>7}  {:>14.2}  {:>14.2}  {:>7.2}x",
                threads,
                t_base,
                t_par,
                t_base / t_par
            );
        }
    }
}
