//! One-attempt network optimization using the project's original independence heuristic.
//! Its Gaussian-key model reproduces the historical estimates. Sparse boundary
//! queries have exceeded its predictions. The separate correctness certificate
//! is available through [`log2_query_failure_certificate`].

use crate::client::PubParamId;
use crate::heuristic_response_bounds::Model;
use crate::independence_heuristic::{self, KeySquareMoment, key_moments};
use crate::keyword_pir::{CuckooKpirParams, get_cuckoo_params};
use crate::response_bounds::{self, CoefficientSampler};
use crate::spiral_db_utils::get_spiral_treepir_params;
use spiral_rs::{
    gadget::get_bits_per,
    params::{Params, Q2_VALUES},
};

/// Identifies the conditional model in generated data; historical estimates
/// must not silently be relabeled as current-model bounds.
pub const FAILURE_BOUND_MODEL: &str = "independence_gaussian_keys_v1";

/// Estimated total payload in bytes for one authentication using the project's
/// cuckoo and Spiral presets at Merkle tree heights 19 through 28.
/// See [`total_network_bytes_with_params`] for the messages counted.
///
/// ```
/// use zk_passkeys::error_estimates::total_network_bytes;
/// assert_eq!(total_network_bytes(20), 1_925_192);
/// assert_eq!(total_network_bytes(28), 4_968_432);
/// ```
pub fn total_network_bytes(height: usize) -> usize {
    let (tree, _, setup) = crate::spiral_db_utils::protocol_params(height);
    total_network_bytes_with_params(&get_cuckoo_params(height), tree) + setup.setup_bytes()
        - tree.setup_bytes()
}

/// Estimated payload in both directions, using the supplied Spiral parameters
/// for KPIR and TreePIR. The cuckoo parameters supply the Merkle tree height.
/// Counts one shared setup upload, both request identifiers, the queries and
/// responses for all tables and tree levels, a full stash, and Vega's split
/// signature and accumulator proofs. Transport framing is excluded.
///
/// # Panics
///
/// Panics for heights outside 19 through 28. At odd heights the proof size is
/// estimated using the next measured height.
pub fn total_network_bytes_with_params(cuckoo: &CuckooKpirParams, spiral: &Params) -> usize {
    let height = cuckoo.height();
    pir_attempt_bytes(cuckoo, cuckoo.num_tables(), spiral) + vega_proof_bytes(height)
}

fn vega_proof_bytes(height: usize) -> usize {
    // Serialized split proof lengths from m5_vega_prove_results.json.
    79_908
        + match height {
            19..=26 => 73_620,
            27..=28 => 74_044,
            _ => panic!("unsupported Merkle tree height {height}"),
        }
}

fn pir_attempt_bytes(cuckoo: &CuckooKpirParams, tables: usize, spiral: &Params) -> usize {
    // spiral_rs::server::encode pads each individual response to a 64-bit word.
    let q1_bits = spiral_rs::arith::log2_ceil(4 * spiral.pt_modulus) as usize;
    let response_bits = spiral.instances
        * spiral.poly_len
        * spiral.n
        * (spiral.q2_bits as usize + q1_bits * spiral.n);
    let response_bytes = response_bits.div_ceil(64) * size_of::<u64>();
    let stash_bytes = cuckoo.stash_size() * cuckoo.kpir_entry_bits().div_ceil(8);
    spiral.setup_bytes()
        + 2 * size_of::<PubParamId>()
        + (tables + cuckoo.height()) * (spiral.query_bytes() + response_bytes)
        + stash_bytes
}

/// A one-attempt retrieval plan for a credential present in the database.
#[derive(Debug)]
pub struct NetworkPlan {
    pub height: usize,
    /// Use this many cuckoo tables and the remaining fields of get_cuckoo_params(height).
    pub cuckoo_tables: usize,
    pub spiral: Params,
    /// Includes the first attempt.
    pub max_attempts: usize,
    pub log2_attempt_failure_bound: f64,
    pub log2_final_failure_bound: f64,
    /// Upper estimate in application bytes, including one Vega proof pair.
    pub expected_network_bytes: f64,
}

/// Minimizes one-attempt traffic using [`log2_query_failure_bound`].
/// The union bound covers every instance in all TreePIR and KPIR responses.
/// Keeps the existing cuckoo layout, plaintext capacity, ring and item size.
/// Searches expanded queries, dimension splits, gadget lengths and q2 up to
/// 28 bits. Version 1 enables shared expansion keys when the lengths match.
/// Only presets meeting the target under the documented heuristic are
/// admitted; `None` means no candidate meets that model's target.
/// The local Spiral patch retains original packing with version-1 key reuse.
pub fn optimize_expected_network_bytes(
    height: usize,
    log2_failure_target: f64,
) -> Option<NetworkPlan> {
    if !(19..=28).contains(&height) || !log2_failure_target.is_finite() || log2_failure_target > 0.0
    {
        return None;
    }
    let preset = get_cuckoo_params(height);
    optimize_network_params(
        get_spiral_treepir_params(height),
        &preset,
        log2_failure_target,
    )
}

/// Search a fixed-capacity size preset with an explicit system query budget.
/// The returned plan always uses one attempt and all supplied cuckoo tables.
pub fn optimize_network_params(
    spiral: Params,
    preset: &CuckooKpirParams,
    log2_failure_target: f64,
) -> Option<NetworkPlan> {
    optimize_network_params_for_dimension(spiral, preset, log2_failure_target, None)
}

/// Minimize traffic at a fixed first dimension, or search all dimensions.
pub fn optimize_network_params_for_dimension(
    mut spiral: Params,
    preset: &CuckooKpirParams,
    log2_failure_target: f64,
    first_dimension: Option<usize>,
) -> Option<NetworkPlan> {
    if !log2_failure_target.is_finite() || log2_failure_target > 0.0 {
        return None;
    }
    let tables = preset.num_tables();
    spiral.version = 1;
    let dimensions = spiral.db_dim_1 + spiral.db_dim_2;
    let moments = key_moments(&spiral)?;
    // Lengths with the same radix decompose into identical nonzero digits.
    // The shortest length uses the fewest key polynomials and selector slots.
    let mut lengths = Vec::new();
    let mut previous_bits = usize::MAX;
    for length in 1..=spiral.modulus_log2 as usize {
        let bits = get_bits_per(&spiral, length);
        if bits != previous_bits && (1u64 << bits) <= spiral.moduli[0].min(spiral.moduli[1]) {
            lengths.push(length);
        }
        previous_bits = bits;
    }
    let mut best: Option<NetworkPlan> = None;
    // A one-dimensional selector can occupy all d slots. With no folding the
    // server supplies the left keys to both expansion branches, so use equal
    // decomposition lengths. t_gsw has no effect in this case.
    if dimensions <= spiral.poly_len_log2 && first_dimension.is_none_or(|d| d == dimensions) {
        spiral.db_dim_1 = dimensions;
        spiral.db_dim_2 = 0;
        for &left in &lengths {
            spiral.t_exp_left = left;
            spiral.t_exp_right = left;
            for &conv in &lengths {
                spiral.t_conv = conv;
                search_response_moduli(
                    &moments,
                    &mut spiral,
                    preset,
                    tables,
                    log2_failure_target,
                    &mut best,
                );
            }
        }
    }
    for first in 0..dimensions.min(spiral.poly_len_log2) {
        if first_dimension.is_some_and(|d| d != first) {
            continue;
        }
        spiral.db_dim_1 = first;
        spiral.db_dim_2 = dimensions - first;
        for &gsw in &lengths {
            spiral.t_gsw = gsw;
            // 0.2.0 interleaves Regev and GSW slots and builds each GSW
            // gadget power with a u64 shift in Client::generate_query.
            let half_slots = 1usize << (spiral.g() - 1);
            if spiral.g() > spiral.poly_len_log2
                || spiral.num_expanded().max(gsw * spiral.db_dim_2) > half_slots
                || (gsw - 1) * get_bits_per(&spiral, gsw) >= 64
            {
                continue;
            }
            for &left in &lengths {
                spiral.t_exp_left = left;
                for &right in &lengths {
                    spiral.t_exp_right = right;
                    for &conv in &lengths {
                        spiral.t_conv = conv;
                        search_response_moduli(
                            &moments,
                            &mut spiral,
                            preset,
                            tables,
                            log2_failure_target,
                            &mut best,
                        );
                    }
                }
            }
        }
    }
    best
}

fn search_response_moduli(
    moments: &[KeySquareMoment],
    spiral: &mut Params,
    cuckoo: &CuckooKpirParams,
    tables: usize,
    log2_failure_target: f64,
    best: &mut Option<NetworkPlan>,
) {
    spiral.version = usize::from(spiral.t_exp_left == spiral.t_exp_right);
    let height = cuckoo.height();
    let proof = vega_proof_bytes(height);
    let Some(responses) = height.checked_add(tables) else {
        return;
    };
    // Rounding decreases monotonically with the actual response modulus. If
    // even the largest supported q2 cannot certify this shape, skip its sweep.
    if Q2_VALUES[28] < spiral.modulus {
        let saved_q2 = spiral.q2_bits;
        spiral.q2_bits = 28;
        let best_bound =
            (query_failure_with_moments(spiral, moments) + (responses as f64).log2()).min(0.0);
        spiral.q2_bits = saved_q2;
        if best_bound >= log2_failure_target {
            return;
        }
    }
    // Holding the other settings fixed, response bytes grow with q2_bits.
    // The proof is budgeted once.
    for bits in spiral_rs::params::MIN_Q2_BITS..=28 {
        spiral.q2_bits = bits;
        let attempt = pir_attempt_bytes(cuckoo, tables, spiral);
        if best
            .as_ref()
            .is_some_and(|plan| (attempt + proof) as f64 >= plan.expected_network_bytes)
        {
            break;
        }
        if Q2_VALUES[bits as usize] == Q2_VALUES[bits as usize - 1] {
            continue;
        }
        // A union bound needs no independence between sub-database queries.
        let log2_failure =
            (query_failure_with_moments(spiral, moments) + (responses as f64).log2()).min(0.0);
        if log2_failure.is_nan() || log2_failure >= log2_failure_target {
            continue;
        }
        let expected = (attempt + proof) as f64;
        if best
            .as_ref()
            .is_none_or(|plan| expected < plan.expected_network_bytes)
        {
            *best = Some(NetworkPlan {
                height,
                cuckoo_tables: tables,
                spiral: spiral.clone(),
                max_attempts: 1,
                log2_attempt_failure_bound: log2_failure,
                log2_final_failure_bound: log2_failure,
                expected_network_bytes: expected,
            });
        }
    }
}

/// Compatibility alias for the revised conditional single-query bound.
/// The upstream variance heuristic is intentionally not exposed as a bound.
pub fn spiral_query_failure_bound(params: &Params) -> f64 {
    log2_query_failure_bound(params)
}

/// Historical independence estimates for each parameter set, in input order.
pub fn log2_query_failure_bounds(params_list: &[Params]) -> Vec<f64> {
    params_list.iter().map(log2_query_failure_bound).collect()
}

/// Historical single-response log2 failure estimate, including all instances.
/// This assumes independent homomorphic noise and the historical Gaussian-key
/// distribution. The sparse height-28 counterexample exceeds its prediction.
pub fn log2_query_failure_bound(params: &Params) -> f64 {
    key_moments(params).map_or(0.0, |moments| query_failure_with_moments(params, &moments))
}

fn query_failure_with_moments(params: &Params, moments: &[KeySquareMoment]) -> f64 {
    if !response_bounds::supports(params) {
        return 0.0;
    }
    independence_heuristic::response_error_tail(params, moments, 2.0).min(0.0)
}

/// Unconditional worst-case log2 certificate for the pinned implementation,
/// assuming valid arithmetic tables, honestly generated keys/queries, centered
/// database coefficients bounded by p/2, and uniform-u64 sampler draws.
/// Uses checked integer norm propagation and exact sampler CDF tails. Does not
/// assume independent homomorphic errors, digits, rounding residues, or retries.
/// Zero means not certified; it does not predict a 100% failure rate.
pub fn log2_query_failure_certificate(params: &Params) -> f64 {
    let Some(sampler) = CoefficientSampler::new(params.noise_width) else {
        return 0.0;
    };
    response_bounds::log2_failure(params, &sampler)
}

/// Conditional union bound for any TreePIR or KPIR query failing in one
/// authentication. Shared public parameters require no query independence.
/// Sums the per-query estimates with their actual multiplicities in log space.
pub fn log2_protocol_failure_bound(
    height: usize,
    tree: &Params,
    kpir: &Params,
    tables: usize,
) -> f64 {
    if height.checked_add(tables).is_none() {
        return 0.0;
    };
    let tree_bound = if height == 0 {
        f64::NEG_INFINITY
    } else {
        log2_query_failure_bound(tree)
    };
    let kpir_bound = if tables == 0 {
        f64::NEG_INFINITY
    } else {
        log2_query_failure_bound(kpir)
    };
    let tree_term = tree_bound + (height as f64).log2();
    let kpir_term = kpir_bound + (tables as f64).log2();
    let larger = tree_term.max(kpir_term);
    if larger == f64::NEG_INFINITY {
        return larger;
    }
    (larger + (tree_term.min(kpir_term) - larger).exp2().ln_1p() / std::f64::consts::LN_2).min(0.0)
}

/// Envelope for the maximum centered coefficient error in q1=4p units, at
/// the supplied log2 exceedance probability. Includes deterministic rounding
/// and embedding allowances. An envelope >=2 does not certify decoding.
/// Uses the same heuristic as [`log2_query_failure_bound`]; it is not an
/// unconditional prediction. Unsupported parameter families return infinity.
pub fn response_noise_envelope(params: &Params, log2_exceedance: f64) -> f64 {
    assert!(log2_exceedance.is_finite() && log2_exceedance < 0.0);
    if !response_bounds::supports(params) {
        return f64::INFINITY;
    }
    independence_heuristic::response_noise_envelope(params, log2_exceedance)
}

/// Diagnostic envelope from the shared-noise model used in sparse-boundary tests.
pub fn shared_noise_envelope(params: &Params, log2_exceedance: f64) -> f64 {
    assert!(log2_exceedance.is_finite() && log2_exceedance < 0.0);
    response_bounds::envelope(params, log2_exceedance)
        .min(Model::new(params).map_or(f64::INFINITY, |m| m.envelope(log2_exceedance)))
}

/// Bound for all k attempts failing with a shared setup. For k>=1 the event is
/// a subset of the first attempt failing, so retain the single-query bound.
/// No independence of retries, shared-key errors or rounding is assumed.
/// Zero attempts return 0.0, since the empty intersection has probability 1.
///
/// ```
/// use zk_passkeys::{error_estimates::{log2_all_queries_fail_bound, log2_query_failure_bound}, spiral_db_utils::get_spiral_mb_params};
/// let params = get_spiral_mb_params(268);
/// assert_eq!(log2_all_queries_fail_bound(&params, 3), log2_query_failure_bound(&params));
/// ```
pub fn log2_all_queries_fail_bound(params: &Params, k: usize) -> f64 {
    if k == 0 {
        0.0
    } else {
        log2_query_failure_bound(params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spiral_db_utils::{get_spiral_kpir_params, get_spiral_mb_params};

    #[test]
    fn historical_presets_are_not_certified_by_the_corrected_bound() {
        for height in 19..=28 {
            let tree = get_spiral_treepir_params(height);
            let kpir = get_spiral_kpir_params(height);
            assert_eq!(log2_query_failure_certificate(&tree), 0.0);
            assert_eq!(log2_query_failure_certificate(&kpir), 0.0);
            assert!(
                log2_protocol_failure_bound(
                    height,
                    &tree,
                    &kpir,
                    get_cuckoo_params(height).num_tables()
                ) < -40.0
            );
        }
    }

    #[test]
    fn paper_presets_have_nontrivial_conditional_bounds() {
        for size in [1, 2, 4, 8, 17, 34, 67, 134, 268, 536, 1000] {
            let bound = log2_query_failure_bound(&get_spiral_mb_params(size));
            assert!(bound.is_finite() && bound < 0.0, "size {size}: {bound}");
        }
    }

    #[test]
    fn sparse_boundary_counterexample_is_not_certified() {
        let mut p = get_spiral_treepir_params(28);
        p.t_exp_left = 9;
        p.t_exp_right = 9;
        p.t_gsw = 12;
        p.t_conv = 3;
        p.q2_bits = 22;
        // This formerly claimed 2^-55.46 despite repeated sparse-boundary
        // retrieval failures. A correctness certificate must reject it.
        assert!((log2_query_failure_bound(&p) + 55.46).abs() < 0.02);
        assert_eq!(log2_query_failure_certificate(&p), 0.0);
        assert!(shared_noise_envelope(&p, -40.0) >= 2.0);
    }

    #[test]
    fn optimizer_only_admits_plans_meeting_the_conditional_target() {
        let mut base = get_spiral_mb_params(1);
        base.db_dim_1 = 1;
        base.db_dim_2 = 1;
        let cuckoo = get_cuckoo_params(20);
        let plan = optimize_network_params(base, &cuckoo, -40.0).unwrap();
        assert_eq!(plan.max_attempts, 1);
        assert_eq!(plan.cuckoo_tables, cuckoo.num_tables());
        let bound = log2_protocol_failure_bound(20, &plan.spiral, &plan.spiral, plan.cuckoo_tables);
        assert!((bound - plan.log2_final_failure_bound).abs() < 1e-10);
        assert!(bound < -40.0);
        assert_eq!(
            plan.expected_network_bytes,
            total_network_bytes_with_params(&cuckoo, &plan.spiral) as f64
        );
    }

    #[test]
    fn exact_sampler_quantization_can_give_a_nontrivial_finite_bound() {
        let mut p = get_spiral_mb_params(1);
        p.db_dim_1 = 4;
        p.db_dim_2 = 0;
        p.t_exp_right = p.t_exp_left;
        p.noise_width = 1e-8;
        // Inclusive CDF comparisons assign a single u64 draw to the negative
        // endpoint even when its analytic Gaussian mass rounds to zero.
        let bound = log2_query_failure_certificate(&p);
        assert!(bound.is_finite() && (-64.0..0.0).contains(&bound));
        assert!(response_bounds::envelope(&p, bound) < 2.0);
    }

    #[test]
    fn direct_queries_and_shared_instances() {
        let expanded = get_spiral_mb_params(4);
        let mut direct = expanded.clone();
        direct.expand_queries = false;
        let bounds = log2_query_failure_bounds(&[expanded, direct.clone()]);
        assert!(bounds[0] < 0.0);
        assert!(bounds[1].is_finite() && bounds[1] < bounds[0]);
        assert!(response_noise_envelope(&direct, -100.0) < 2.0);
        direct.instances = 4;
        assert_eq!(log2_query_failure_certificate(&direct), f64::NEG_INFINITY);
        assert_eq!(log2_all_queries_fail_bound(&direct, 0), 0.0);
        assert_eq!(
            log2_all_queries_fail_bound(&direct, 100),
            log2_query_failure_bound(&direct)
        );
        direct.q2_bits = 14;
        assert_eq!(log2_query_failure_bound(&direct), 0.0);
        assert!(log2_query_failure_bounds(&[]).is_empty());
    }

    #[test]
    fn protocol_union_bounds_fail_closed_and_cover_empty_events() {
        let mut p = get_spiral_mb_params(4);
        assert_eq!(log2_protocol_failure_bound(0, &p, &p, 0), f64::NEG_INFINITY);
        assert_eq!(log2_protocol_failure_bound(usize::MAX, &p, &p, 1), 0.0);
        assert_eq!(spiral_query_failure_bound(&p), log2_query_failure_bound(&p));
        p.expand_queries = false;
        assert!(
            (log2_protocol_failure_bound(28, &p, &p, 11)
                - (log2_query_failure_bound(&p) + 39.0_f64.log2()))
            .abs()
                < 1e-10
        );
        p.noise_width = f64::NAN;
        assert_eq!(log2_query_failure_bound(&p), 0.0);
    }

    #[test]
    fn conservative_presets_keep_shared_keys_and_network_budget() {
        for (height, old_conv, old_q2) in [(26, 3, 19), (28, 4, 20)] {
            let (tree, kpir, setup) = crate::spiral_db_utils::protocol_params(height);
            assert_eq!(tree, kpir);
            assert_eq!(tree, setup);
            assert_eq!(tree.t_exp_left, tree.t_exp_right);
            let mut previous = tree.clone();
            previous.t_conv = old_conv;
            previous.q2_bits = old_q2;
            let before = total_network_bytes_with_params(&get_cuckoo_params(height), &previous);
            let after = total_network_bytes(height);
            assert!(
                after * 10 <= before * 11,
                "height {height}: {before} -> {after}"
            );
            eprintln!(
                "height {height}: public {} -> {}, total {before} -> {after}",
                previous.setup_bytes(),
                setup.setup_bytes()
            );
        }
    }

    #[test]
    fn custom_network_bytes_count_each_response_instance() {
        let cuckoo = get_cuckoo_params(20);
        let mut spiral = get_spiral_mb_params(4);
        spiral.instances = 2;
        assert_eq!(
            total_network_bytes_with_params(&cuckoo, &spiral),
            7_651_144 + 31 * 7_680
        );
    }
}
