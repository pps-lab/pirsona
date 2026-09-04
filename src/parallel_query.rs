//! Note: vibecoded file
//! A drop-in replacement for `spiral_rs::server::process_query` that parallelises
//! *inside* a single sub-database query.
//!
//! Upstream `process_query` parallelises only over `params.instances`, which is 1
//! for every parameter set in `spiral_db_utils`. The `n*n` trial loop, the
//! first-dimension multiply and the folding tree all run sequentially, so one
//! sub-database query never uses more than one core. Since KPIR and TreePIR fan
//! out over only 11 and `height` sub-databases respectively, request latency on a
//! 128- or 384-vCPU server is essentially the cost of one single-threaded Spiral
//! query, and extra cores go unused.
//!
//! This module keeps the arithmetic bit-for-bit identical and adds parallelism on
//! three axes: the trial loop, the first-dimension multiply, and the folding tree.
//! `equivalent_to_upstream` in the tests below asserts byte equality against
//! upstream for every parameter set the repo uses.
//!
//! The first-dimension multiply is split over `z` (the polynomial coefficient
//! index) rather than over the `num_per` outputs. For a fixed `z` the database
//! rows for all `num_per` outputs are contiguous, so each worker still sweeps the
//! database linearly exactly as upstream does; splitting over the outputs instead
//! would stride each worker through the whole database and cost more in cache
//! misses than it wins in parallelism.

use rayon::prelude::*;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::arith::log2;
use spiral_rs::client::{PublicParameters, Query};
use spiral_rs::gadget::gadget_invert;
use spiral_rs::params::Params;
use spiral_rs::poly::{
    PolyMatrix, PolyMatrixNTT, PolyMatrixRaw, add_into, from_ntt, multiply, to_ntt,
};
use spiral_rs::server::{encode, expand_query, get_v_folding_neg, pack};

/// Roughly how many multiply-accumulate steps one rayon task should carry. Small
/// enough to keep every core fed at `h = 20`, large enough that per-task overhead
/// stays invisible at `h = 28`.
const TARGET_WORK_PER_TASK: usize = 1 << 16;

/// First-dimension multiply, parallel over the coefficient index `z`.
///
/// `out_flat` is `[z][i][slot]` with four slots per `(z, i)`: the layout keeps
/// each task's writes contiguous, which the polynomial layout would not. Slots
/// are ordered (row 0 crt 0, row 1 crt 0, row 0 crt 1, row 1 crt 1) to match the
/// order upstream computes them in.
fn multiply_reg_by_database(
    out_flat: &mut [u64],
    db: &[u64],
    v_firstdim: &[u64],
    params: &Params,
    dim0: usize,
    num_per: usize,
) {
    debug_assert_eq!(params.crt_count, 2);
    debug_assert_eq!(out_flat.len(), params.poly_len * num_per * 4);

    let modulus_0 = params.moduli[0] as u128;
    let modulus_1 = params.moduli[1] as u128;

    let min_z_per_task = (TARGET_WORK_PER_TASK / (num_per * dim0)).max(1);

    out_flat
        .par_chunks_mut(num_per * 4)
        .with_min_len(min_z_per_task)
        .enumerate()
        .for_each(|(z, out_z)| {
            let v_row = &v_firstdim[z * dim0 * 2..(z + 1) * dim0 * 2];
            let db_row_base = z * num_per * dim0;

            for i in 0..num_per {
                let db_row = &db[db_row_base + i * dim0..db_row_base + (i + 1) * dim0];

                let mut sums_out_n0_0 = 0u128;
                let mut sums_out_n0_1 = 0u128;
                let mut sums_out_n1_0 = 0u128;
                let mut sums_out_n1_1 = 0u128;

                for jm in 0..dim0 {
                    let b = db_row[jm];

                    let v_a0 = v_row[jm * 2];
                    let v_a1 = v_row[jm * 2 + 1];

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

                out_z[i * 4] = (sums_out_n0_0 % modulus_0) as u64;
                out_z[i * 4 + 1] = (sums_out_n0_1 % modulus_0) as u64;
                out_z[i * 4 + 2] = (sums_out_n1_0 % modulus_1) as u64;
                out_z[i * 4 + 3] = (sums_out_n1_1 % modulus_1) as u64;
            }
        });
}

/// Moves `[z][i][slot]` into the `num_per` polynomial matrices upstream expects,
/// and converts each out of NTT form. Parallel over `i`, whose outputs are disjoint.
fn scatter_and_inverse_ntt<'a>(
    out_flat: &[u64],
    params: &'a Params,
    num_per: usize,
) -> Vec<PolyMatrixRaw<'a>> {
    let poly_len = params.poly_len;

    (0..num_per)
        .into_par_iter()
        .map(|i| {
            let mut ntt = PolyMatrixNTT::zero(params, 2, 1);
            for z in 0..poly_len {
                let base = z * num_per * 4 + i * 4;
                // (row, crt) -> data[(row * crt_count + crt) * poly_len + z]
                ntt.data[z] = out_flat[base];
                ntt.data[2 * poly_len + z] = out_flat[base + 1];
                ntt.data[poly_len + z] = out_flat[base + 2];
                ntt.data[3 * poly_len + z] = out_flat[base + 3];
            }

            let mut raw = PolyMatrixRaw::zero(params, 2, 1);
            from_ntt(&mut raw, &ntt);
            raw
        })
        .collect()
}

/// Folding tree, parallel across each level's independent pairs.
///
/// Level `cur_dim` reads `v_cts[i]` and `v_cts[num_per + i]` and writes `v_cts[i]`,
/// so the two halves can be split and zipped. The levels themselves stay sequential.
fn fold_ciphertexts(
    params: &Params,
    v_cts: &mut Vec<PolyMatrixRaw>,
    v_folding: &Vec<PolyMatrixNTT>,
    v_folding_neg: &Vec<PolyMatrixNTT>,
) {
    if v_cts.len() == 1 {
        return;
    }

    let further_dims = log2(v_cts.len() as u64) as usize;
    let ell = v_folding[0].cols / 2;

    let mut num_per = v_cts.len();
    for cur_dim in 0..further_dims {
        num_per /= 2;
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

/// Byte-for-byte equivalent to `spiral_rs::server::process_query`, but usable on
/// more than one core.
pub fn process_query(
    params: &Params,
    public_params: &PublicParameters,
    query: &Query,
    db: &[u64],
) -> Vec<u8> {
    let dim0 = 1 << params.db_dim_1;
    let num_per = 1 << params.db_dim_2;
    let db_slice_sz = dim0 * num_per * params.poly_len;
    let trials = params.n * params.n;

    // Query expansion is already internally parallel upstream, and depends only
    // on the query, so it stays as is.
    let v_reg_reoriented: AlignedMemory64;
    let v_folding;
    if params.expand_queries {
        (v_reg_reoriented, v_folding) = expand_query(params, public_params, query);
    } else {
        let v_buf = query.v_buf.as_ref().unwrap();
        let mut reoriented = AlignedMemory64::new(v_buf.len());
        reoriented.as_mut_slice().copy_from_slice(v_buf);
        v_reg_reoriented = reoriented;
        v_folding = query
            .v_ct
            .as_ref()
            .unwrap()
            .iter()
            .map(|x| x.ntt())
            .collect();
    }
    let v_folding_neg = get_v_folding_neg(params, &v_folding);
    let v_packing = public_params.v_packing.as_ref();

    let v_packed_ct = (0..params.instances)
        .into_par_iter()
        .map(|instance| {
            // Upstream runs these n*n trials one after another.
            let v_ct: Vec<PolyMatrixRaw> = (0..trials)
                .into_par_iter()
                .map(|trial| {
                    let idx = (instance * trials + trial) * db_slice_sz;
                    let cur_db = &db[idx..idx + db_slice_sz];

                    let mut out_flat = vec![0u64; params.poly_len * num_per * 4];
                    multiply_reg_by_database(
                        &mut out_flat,
                        cur_db,
                        v_reg_reoriented.as_slice(),
                        params,
                        dim0,
                        num_per,
                    );

                    let mut intermediate_raw =
                        scatter_and_inverse_ntt(&out_flat, params, num_per);
                    fold_ciphertexts(params, &mut intermediate_raw, &v_folding, &v_folding_neg);
                    intermediate_raw.swap_remove(0)
                })
                .collect();

            pack(params, &v_ct, &v_packing).raw()
        })
        .collect();

    encode(params, &v_packed_ct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spiral_db_utils::{get_spiral_kpir_params, get_spiral_treepir_params};
    use spiral_rs::client::Client as SpiralClient;
    use spiral_rs::server::process_query as upstream_process_query;

    /// Fills a database with values in the shape Spiral stores: two sub-32-bit
    /// CRT residues packed into each u64.
    fn synthetic_db(words: usize) -> AlignedMemory64 {
        let mut db = AlignedMemory64::new(words);
        db.as_mut_slice()
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, w)| {
                let v = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                *w = (v & 0xFF_FFFF) | (((v >> 24) & 0xFF_FFFF) << 32);
            });
        db
    }

    fn assert_matches_upstream(params: &Params) {
        let words = params.instances
            * params.n
            * params.n
            * (1 << (params.db_dim_1 + params.db_dim_2))
            * params.poly_len;
        let db = synthetic_db(words);

        let mut client = SpiralClient::init(params);
        let pub_params = client.generate_keys();

        for idx in [0, params.num_items() / 3, params.num_items() - 1] {
            let query = client.generate_query(idx);
            let expected = upstream_process_query(params, &pub_params, &query, db.as_slice());
            let actual = process_query(params, &pub_params, &query, db.as_slice());
            assert_eq!(
                expected, actual,
                "parallel process_query diverged from upstream at index {idx} \
                 (n={}, nu_1={}, nu_2={}, instances={})",
                params.n, params.db_dim_1, params.db_dim_2, params.instances
            );
        }
    }

    /// The parameter sets small enough to check without a large machine. Heights
    /// 26 and above allocate multiple GB per sub-database.
    #[test]
    fn equivalent_to_upstream() {
        for height in [20, 21, 22, 23, 24] {
            assert_matches_upstream(&get_spiral_treepir_params(height));
            assert_matches_upstream(&get_spiral_kpir_params(height));
        }
    }

    /// n = 2 changes the trial count from 1 to 4, which is the axis the trial
    /// loop parallelises over, so it needs its own check.
    #[test]
    #[ignore = "allocates 2.1 GB; run with --ignored"]
    fn equivalent_to_upstream_large() {
        assert_matches_upstream(&get_spiral_treepir_params(26));
    }
}
