//! One-attempt network optimization using the earlier conservative noise model.
//! The legacy probability helpers below retain their 0.2.0 model.
//! The optimizer uses [`log2_query_failure_bound`].
//!
//! The failure estimates are upper bounds **under the independence heuristic** used for parameter
//! selection in §5.1 and Remark 2.18 of [Menon and Wu's Spiral paper]. The model
//! treats fresh errors and keys as having the sampler's Gaussian width. It
//! estimates noise-induced decoding errors for an honest query and server.
//! The same-key retry estimate has an additional fixed-setup rounding assumption,
//! described in [`log2_all_queries_fail_bound`].
//!
//! The [upstream estimator] uses a sparse secret and an empirical simplification
//! in coefficient expansion. The crates.io release samples dense Gaussian keys,
//! splits coefficients into unsigned gadget digits, and packs scalar results.
//!
//! [Menon and Wu's Spiral paper]: https://eprint.iacr.org/2022/368.pdf
//! [upstream estimator]: https://github.com/menonsamir/spiral-rs/blob/335aebf9f5a487f46a1f20ad2f4300618ad24628/src/noise_estimate.rs

use crate::client::PubParamId;
use crate::keyword_pir::{CuckooKpirParams, get_cuckoo_params};
use crate::spiral_db_utils::get_spiral_treepir_params;
use spiral_rs::{
    discrete_gaussian::{DiscreteGaussian, NUM_WIDTHS},
    gadget::get_bits_per,
    noise_estimate::NoiseEstimator,
    params::{Params, Q2_VALUES},
};
use std::f64::consts::{LN_2, PI};

/// Estimated total payload in bytes for one authentication using the project's
/// cuckoo and Spiral presets at Merkle tree heights 19 through 28.
/// See [`total_network_bytes_with_params`] for the messages counted.
///
/// ```
/// use zk_passkeys::error_estimates::total_network_bytes;
/// assert_eq!(total_network_bytes(20), 1_925_192);
/// assert_eq!(total_network_bytes(28), 4_870_128);
/// ```
pub fn total_network_bytes(height: usize) -> usize {
    let (tree, _, setup) = crate::spiral_db_utils::protocol_params(height);
    total_network_bytes_with_params(&get_cuckoo_params(height), tree)
        + setup.setup_bytes() - tree.setup_bytes()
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
/// Bounds use the independence heuristic documented by the earlier model.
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
        get_spiral_treepir_params(height), &preset, log2_failure_target,
    )
}

/// Search a fixed-capacity size preset with an explicit system query budget.
/// The returned plan always uses one attempt and all supplied cuckoo tables.
pub fn optimize_network_params(
    mut spiral: Params,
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
    let moments = key_moments(&spiral);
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
        if first_dimension.is_some_and(|d| d != first) { continue; }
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
    let log2_responses = ((height + tables) as f64).log2();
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
        let log2_failure = single_query_bound(spiral, moments) + log2_responses;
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

/// Upstream log2 failure estimate, union-bounded over response instances.
pub fn spiral_query_failure_bound(params: &Params) -> f64 {
    (params.estimate_log2_err_prob() + (params.instances as f64).log2()).min(0.0)
}

/// Returns one log2 failure-probability bound per parameter set, in input order.
/// Each value covers all coefficients and instances in one Spiral response.
/// A value of `-40.0` means at most 2⁻⁴⁰ under the model. Zero is the trivial
/// upper bound of probability one. Logarithms retain very small probabilities.
///
/// ```
/// use zk_passkeys::{error_estimates::log2_query_failure_bounds, spiral_db_utils::get_spiral_mb_params};
///
/// let params_list = [get_spiral_mb_params(4), get_spiral_mb_params(268)];
/// let bounds = log2_query_failure_bounds(&params_list);
/// assert!(bounds[0] < -90.0 && bounds[1] < -33.0);
/// ```
pub fn log2_query_failure_bounds(params_list: &[Params]) -> Vec<f64> {
    params_list.iter().map(log2_query_failure_bound).collect()
}

/// Returns the log2 bound for one query using a valid `spiral-rs` 0.2.0
/// parameter set and centered plaintext coefficients of magnitude at most p/2.
/// Uses the direct decoder's bounded lower-row rounding error, averages the
/// packed-error width over the sampled Regev key, and budgets for atypical
/// first-round mask digits. This applies the paper's independence heuristic
/// conditional on that key and mask; later gadget inputs need no uniform-digit
/// assumption. The probability includes setup and query randomness.
pub fn log2_query_failure_bound(params: &Params) -> f64 {
    single_query_bound(params, &key_moments(params))
}

fn single_query_bound(params: &Params, moments: &[KeySquareMoment]) -> f64 {
    response_error_tail(params, moments, 2.0)
}

// Includes the deterministic rounding and embedding allowance in q1 units.
fn response_error_tail(params: &Params, moments: &[KeySquareMoment], threshold: f64) -> f64 {
    let full = response_noise(params, false).error_tail(moments, threshold);
    if !params.expand_queries || full <= -MASK_TAIL_BITS {
        return full;
    }
    let ordinary = response_noise(params, true).error_tail(moments, threshold);
    // Union with the exceptional first-round mask event, once per query.
    let larger = ordinary.max(-MASK_TAIL_BITS);
    let smaller = ordinary.min(-MASK_TAIL_BITS);
    full.min(larger + (smaller - larger).exp2().ln_1p() / LN_2)
}

/// Predicted maximum absolute coefficient error in one switched response,
/// in q1 units, at the given log2 exceedance probability under the noise model.
pub fn response_noise_envelope(params: &Params, log2_exceedance: f64) -> f64 {
    assert!(log2_exceedance.is_finite() && log2_exceedance < 0.0);
    let moments = key_moments(params);
    let mut low = 0.0;
    let mut high = 2.0;
    while response_error_tail(params, &moments, high) > log2_exceedance {
        high *= 2.0;
    }
    for _ in 0..48 {
        let mid = (low + high) / 2.0;
        if response_error_tail(params, &moments, mid) <= log2_exceedance {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

const MASK_TAIL_BITS: f64 = 96.0;

// Squared widths and decoding margin in units of q1.
struct ResponseNoise {
    packed_base: f64,
    reg_key_weight: f64,
    max_key_norm_squared: f64,
    rounding: f64,
    margin: f64,
    log2_tails: f64,
}

impl ResponseNoise {
    fn packed(&self, reg_key_norm_squared: f64) -> f64 {
        self.packed_base + self.reg_key_weight * reg_key_norm_squared
    }

    fn error_tail(&self, moments: &[KeySquareMoment], threshold: f64) -> f64 {
        // Client::decode_response rounds the combined rational directly to plaintext.
        // Of the radius 2 in q1 units, reserve 1/2 for lower-row rounding and
        // the embedding remainder already subtracted from self.margin.
        let margin = ((threshold - 2.0) + (self.margin + 0.5)).max(0.0);
        let width = self.packed(self.max_key_norm_squared) + self.rounding;
        let mut best = (self.log2_tails - PI * margin.powi(2) / (width * LN_2)).min(0.0);
        if self.reg_key_weight == 0.0 {
            return best;
        }
        // Apply the paper's independent subgaussian noise model (§3.2, §5.1)
        // conditional on the Regev secret s. The remaining MGF is bounded by
        // exp((base + rounding + weight * ||s||²) * t²/(4π)). The rounding
        // term uses the separately sampled packing secret. Average over s
        // BEFORE applying the coefficient union bound; its large norms retain
        // their probability mass. No distributional fit to gadget digits.
        for moment in moments {
            // Convexity: log E exp(a ||s||²) <= a/λ * log E exp(λ ||s||²)
            // for 0 <= a <= λ. Minimize the resulting quadratic Chernoff
            // exponent over t subject to a = weight*t²/(4π) <= λ.
            let width = self.packed(moment.log_mgf / moment.tilt) + self.rounding;
            let t = (2.0 * PI * margin / width)
                .min((4.0 * PI * moment.tilt / self.reg_key_weight).sqrt());
            best = best.min(self.log2_tails + (t * width / (4.0 * PI) - margin) * t / LN_2);
        }
        best
    }
}

fn response_noise(params: &Params, ordinary_mask: bool) -> ResponseNoise {
    let d = params.poly_len as f64;
    let n = params.n as f64;
    let p = params.pt_modulus as f64;
    let q = params.modulus as f64;
    let q1 = 4.0 * p;
    let q2 = Q2_VALUES[params.q2_bits as usize] as f64;
    assert!(params.noise_width.is_finite() && params.noise_width > 0.0);
    assert!(q > q2 && q2 > 0.0 && q > q1 && p > 1.0);
    assert!(params.instances > 0 && params.n > 0 && params.poly_len.is_power_of_two());

    // Throughout, widths are squared subgaussian parameters in the paper's
    // exp(-π x²/σ²) convention (Def. 2.1). Direct upload encrypts the Regev
    // selector and both columns of each GSW digit freshly (Remark 4.4).
    let fresh = params.noise_width.powi(2);
    let conversion = gadget_norm_squared(params, params.t_conv) * fresh;
    let mut regev = fresh;
    let mut gsw_odd = fresh;
    let mut gsw_even_base = fresh;
    let mut reg_key_weight = 0.0;
    if params.expand_queries {
        let left_switch = gadget_norm_squared(params, params.t_exp_left) * fresh;
        if params.db_dim_2 == 0 {
            if params.g() > 0 {
                let first = initial_switch_norm(params, params.t_exp_left, ordinary_mask) * fresh;
                regev = expanded_width_squared(4.0 * fresh + first, params.g() - 1, left_switch);
            }
        } else {
            // Remark 4.3 and Appendix A, Remark A.5. In coefficient_expansion
            // round zero uses the right key for both children. Even slots then
            // use the left key up to g rounds total. Odd slots stop earlier.
            let right_switch = gadget_norm_squared(params, params.t_exp_right) * fresh;
            let split = 4.0 * fresh
                + initial_switch_norm(params, params.t_exp_right, ordinary_mask) * fresh;
            regev = expanded_width_squared(split, params.g() - 1, left_switch);
            gsw_odd = expanded_width_squared(split, params.stop_round(), right_switch);

            // §3.2, Thm. 3.2 and Remark 4.2. regev_to_gsw copies the odd
            // column. The even column multiplies that error by the Regev
            // secret and adds switching noise from decomposing two polynomials.
            // In Lemma 2.6 the convolution weights for one coefficient are
            // a signed permutation of the secret. Keep their squared norm
            // explicit so the retry calculation can condition on key size.
            reg_key_weight = gsw_odd;
            gsw_even_base = 2.0 * conversion;
        }
    }

    // §5.1, first dimension and folding, specialized to §4.1 SpiralPack.
    // Each scalar dot product has 2^ν1 centered database polynomials. In
    // each fold, precisely one input error survives the plaintext bit select.
    let first_dim = params.num_expanded() as f64 * d * (p / 2.0).powi(2) * regev;
    // fold_ciphertexts uses G - C and C (Thm. 2.19). Their error terms have
    // opposite signs, so each selector error multiplies a difference of
    // unsigned digits. Its magnitude is bounded by the same digit maximum.
    let fold_weight = params.db_dim_2 as f64 * gadget_norm_squared(params, params.t_gsw);
    // §4.1, Thm. 4.7. Each output coefficient receives packing-key errors
    // from n input rows. This step also runs when n = 1.
    let packed_base = first_dim + fold_weight * (gsw_even_base + gsw_odd) + n * conversion;

    // §3.4, Thm. 3.4 and §5.1, Eq. (5.1), in units of q1. The decoding
    // radius is q1/(2p) = 2. Reserve (2 + (q1/q)(q mod p))/2 for bounded
    // rounding/embedding error. Compute the remainder before converting to
    // f64, since the project's 56-bit q exceeds exact f64 integer precision.
    let remainder = (params.modulus % params.pt_modulus) as f64;
    let margin = 1.0 - (q1 / q) * remainder / 2.0;

    // Eq. (5.1) and Def. 2.1. Union-bound the two-sided coefficient tails
    // over all d n² coefficients in *each* returned instance. This union
    // bound also applies when instances share a query or a packing key.
    let coefficients = d * n * n * params.instances as f64;
    let scale_squared = (q1 / q).powi(2);
    let secret_bound = (NUM_WIDTHS as f64 * params.noise_width).ceil();
    ResponseNoise {
        packed_base: scale_squared * packed_base,
        reg_key_weight: scale_squared * fold_weight * reg_key_weight,
        max_key_norm_squared: d * secret_bound.powi(2),
        rounding: (q1 / q2).powi(2) * d * fresh / 4.0,
        margin,
        log2_tails: (2.0 * coefficients).log2(),
    }
}

/// Log2 upper bound under the retry model for all `k` fresh encryptions of
/// the same query failing. The database, index, keys, and public parameters
/// are shared. Probability is over setup and fresh query coins. Replaying the
/// same ciphertext gives the single-query bound for every positive `k`.
/// If `r(S)` is the failure probability for setup `S`, fresh query coins
/// make the joint probability `E[r(S)^k]`. The expectation counts rare keys
/// once for the whole sequence.
///
/// **Additional heuristic.** For each fixed setup, model the first-row
/// modulus-switching residues within each polynomial of a freshly generated
/// response as centered and independent across coefficients. Each residue is
/// bounded by 1/2 by construction (§3.4). This fixed-setup assumption extends
/// the paper's single-query heuristic. Pre-switch errors may be arbitrarily
/// correlated across retries and with the rounding errors.
///
/// Zero attempts return 0 (log2 of one). One attempt uses the single-query estimate.
/// The improvement with more attempts is limited by the shared setup.
///
/// ```
/// use zk_passkeys::{error_estimates::log2_all_queries_fail_bound, spiral_db_utils::get_spiral_mb_params};
///
/// let params = get_spiral_mb_params(268);
/// let log2_bound = log2_all_queries_fail_bound(&params, 3);
/// assert!(log2_bound < -127.0);
/// ```
pub fn log2_all_queries_fail_bound(params: &Params, k: usize) -> f64 {
    if k == 0 {
        return 0.0;
    }
    let single = log2_query_failure_bound(params);
    if k == 1 {
        return single;
    }

    let noise = response_noise(params, false);
    let key = SecretKeyNorm::new(params, noise.reg_key_weight > 0.0);
    let q2 = Q2_VALUES[params.q2_bits as usize] as f64;
    let scale = 4.0 * params.pt_modulus as f64 / q2;
    // Client::decode_response rounds the combined rational once, directly to
    // plaintext. Of the two half-units reserved in Thm. 3.4 for rounding the
    // lower rows and the intermediate Recover result, only the first is spent.
    // The final plaintext rounding is already accounted for by the radius 2.
    let margin = noise.margin + 0.5;

    // Hoeffding for one coefficient of secret * rounding_residues gives
    // P(|error| >= t | setup) <= 2 exp(-2 t²/(scale² ||row||²)).
    // Invert this tail and union-bound over all output coefficients.
    let rounding_threshold = |norm_squared: f64, log2_inv_tail: f64| {
        scale * (0.5 * norm_squared * LN_2 * (noise.log2_tails + log2_inv_tail)).sqrt()
    };
    let certifies = |bits: f64| {
        // Budget δ = 2^(-bits)/4 for a large key row and for a large packed
        // error anywhere in one response (§5.1).
        let log2_inv_delta = bits + 2.0;
        let max_norm_squared = key.squared_norm_bound(log2_inv_delta);
        // Apply §3.2 with the Regev secret fixed, averaging over the other
        // setup coins. This bounds P(large packed error AND nonexceptional
        // Regev key). The packing keys and evaluation noise can still be
        // reused throughout the sequence.
        let packed_threshold =
            (noise.packed(max_norm_squared) * (noise.log2_tails + log2_inv_delta) * LN_2 / PI)
                .sqrt();
        // Split keys at tail probabilities √δ and δ. For typical keys require
        // conditional rounding tail b <= δ^(1/k)/2. In the intermediate group
        // (mass <= √δ), b <= δ^(1/(2k))/2 suffices. Together these groups
        // contribute at most 2δ/2^k <= δ to the expectation of b^k.
        let typical = rounding_threshold(
            key.squared_norm_bound(log2_inv_delta / 2.0),
            1.0 + log2_inv_delta / k as f64,
        );
        let intermediate =
            rounding_threshold(max_norm_squared, 1.0 + log2_inv_delta / (2.0 * k as f64));

        // Let u(S) be the conditional packed-error tail. In either group,
        // the union bound gives r(S) <= min(1, b + u(S)) for one failure.
        // By convexity on [b,1], r(S)^k <= b^k + u(S)/(1-b) <= b^k + 2u(S).
        // Attempts are iid given the full setup S. Averaging and including
        // the exceptional keys gives δ + 2 E[u(S) 1{good setup}] + δ <= 4δ.
        packed_threshold + typical.max(intermediate) < margin
    };

    // The required margin increases with bits. Retain the single-query bound
    // when the joint calculation cannot improve it.
    let mut lower = -single;
    let mut upper = lower.max(1.0) * 2.0;
    while certifies(upper) {
        lower = upper;
        upper *= 2.0;
    }
    for _ in 0..52 {
        let mid = lower + (upper - lower) / 2.0;
        if certifies(mid) {
            lower = mid;
        } else {
            upper = mid;
        }
    }
    -lower
}

// Log MGF of the squared norm of one polynomial from the crate's sampler.
struct KeySquareMoment {
    tilt: f64,
    log_mgf: f64,
}

impl KeySquareMoment {
    fn new(params: &Params, fraction: f64) -> Self {
        let tilt = fraction * PI / params.noise_width.max(1.0).powi(2);
        let sampler = DiscreteGaussian::init(params.noise_width);

        let max_value = sampler.max_val as f64;
        let mut previous = 0_u128;
        let mut excess = 0.0;
        for (i, &cutoff) in sampler.cdf_table.iter().enumerate() {
            // The sampler compares its uniform u64 with an inclusive cutoff.
            // Any leftover mass selects zero and contributes nothing to M - 1.
            let count = cutoff as u128 + 1;
            let mass = (count - previous) as f64 / (1_u128 << 64) as f64;
            let value = i as f64 - max_value;
            excess += mass * (tilt * value.powi(2)).exp_m1();
            previous = count;
        }
        let d = params.poly_len as f64;
        Self {
            tilt,
            log_mgf: d * excess.ln_1p(),
        }
    }
}

// Each positive tilt yields a valid envelope. A few scales cover both small
// and large expansion widths. The network search reuses these for all gadgets.
fn key_moments(params: &Params) -> [KeySquareMoment; 3] {
    [1.0 / 64.0, 1.0 / 8.0, 0.5].map(|fraction| KeySquareMoment::new(params, fraction))
}

// Tail of the largest squared norm among the relevant secret polynomials. For
// one coefficient X, use the actual truncated 0.2.0 sampler to compute
// M = E[exp(λ X²)]. Independence within each d-coefficient row and Markov's
// inequality give P(any large row) <= rows * M^d exp(-λ L) at squared norm L.
struct SecretKeyNorm {
    tilt: f64,
    log_mgf_with_rows: f64,
    maximum: f64,
}

impl SecretKeyNorm {
    fn new(params: &Params, uses_reg_key_in_folding: bool) -> Self {
        let moment = KeySquareMoment::new(params, 0.5);
        let rows = params.n as f64 + f64::from(uses_reg_key_in_folding);
        Self {
            tilt: moment.tilt,
            log_mgf_with_rows: rows.ln() + moment.log_mgf,
            maximum: params.poly_len as f64
                * (NUM_WIDTHS as f64 * params.noise_width).ceil().powi(2),
        }
    }

    fn squared_norm_bound(&self, log2_inv_tail: f64) -> f64 {
        ((self.log_mgf_with_rows + log2_inv_tail * LN_2) / self.tilt).min(self.maximum)
    }
}

// Squared norm bound for the gadget decomposition of one ring element.
// In §2 the digit magnitude is bounded by z/2 for a centered gadget.
// 0.2.0's gadget_invert_rdim masks unsigned bits. Include the actual
// top digit (often partial) and all d coefficients as in Lemma 2.6.
fn gadget_norm_squared(params: &Params, digits: usize) -> f64 {
    assert!(digits > 0);
    let bits = get_bits_per(params, digits);
    let mask = (1u64 << bits) - 1;
    let digit_squares: f64 = (0..u64::BITS as usize)
        .step_by(bits)
        .take(digits)
        .map(|offset| (mask.min(params.modulus >> offset) as f64).powi(2))
        .sum();
    params.poly_len as f64 * digit_squares
}

// Only the first switch acts on the fresh Regev mask. Its two inputs are
// signed permutations of independent u64 % q coefficients (0.2.0,
// get_regev_sample, coefficient_expansion). Later switches keep the full
// digit maxima. Within one coefficient the digits may be dependent.
fn initial_switch_norm(params: &Params, digits: usize, ordinary_mask: bool) -> f64 {
    let maximum = gadget_norm_squared(params, digits);
    if !ordinary_mask {
        return maximum;
    }
    let bits = get_bits_per(params, digits);
    let mask = (1u64 << bits) - 1;
    // Under uniform [0,q], the histogram of each digit is a sequence of full
    // cycles plus a prefix, so E[digit²] <= B(2B+1)/6 for digit maximum B.
    let mean: f64 = (0..64)
        .step_by(bits)
        .take(digits)
        .map(|offset| {
            let b = mask.min(params.modulus >> offset) as f64;
            b * (2.0 * b + 1.0) / 6.0
        })
        .sum();
    let q = params.modulus as f64;
    let d = params.poly_len as f64;
    // Account for modulo bias and for automorph_poly representing -0 as q.
    let density_ratio = (1.0 + q / 2.0f64.powi(64)) * (1.0 + 1.0 / q);
    // Hoeffding across coefficients, then union over the two round-zero
    // children. No independence between the two children is required.
    let deviation = maximum * (((MASK_TAIL_BITS + 1.0) * LN_2) / (2.0 * d)).sqrt();
    maximum.min(d * density_ratio * mean + deviation)
}

// Appendix A, proof of Thm. A.4. Adding an automorphism can double the
// existing error. Key switching adds a fresh gadget-weighted error per round.
fn expanded_width_squared(mut width: f64, rounds: usize, switch: f64) -> f64 {
    for _ in 0..rounds {
        width = 4.0 * width + switch;
    }
    width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spiral_db_utils::get_spiral_mb_params;

    #[test]
    fn network_presets_match_search_and_system_budget() {
        use crate::spiral_db_utils::*;
        use spiral_rs::util::params_from_json;
        let presets = [
            (1, 19, MB_1_NETWORK), (2, 19, MB_2_NETWORK),
            (4, 20, MB_4_NETWORK), (8, 21, MB_8_NETWORK),
            (17, 22, MB_17_NETWORK), (34, 23, MB_34_NETWORK),
            (67, 24, MB_67_NETWORK), (134, 25, MB_134_NETWORK),
            (268, 26, MB_268_NETWORK), (536, 27, MB_536_NETWORK),
            (1000, 28, GB_1_NETWORK),
        ];
        for (size, height, json) in presets {
            let params = params_from_json(&json.replace(char::from(39), "\""));
            let base = get_spiral_mb_params(size);
            let cuckoo = get_cuckoo_params(height);
            let plan = optimize_network_params(base.clone(), &cuckoo, -40.0).unwrap();
            assert_eq!(params.num_items(), base.num_items());
            assert_eq!(params.item_size(), base.item_size());
            assert_eq!(params.t_exp_left, params.t_exp_right);
            assert_eq!(params.version, 1);

            assert!(total_network_bytes_with_params(&cuckoo, &params) as f64 >= plan.expected_network_bytes);
            assert!(log2_query_failure_bound(&params)
                + ((height + cuckoo.num_tables()) as f64).log2() < -40.0);
        }
    }

    #[test]
    fn optimized_network_plans() {
        for height in 19..=28 {
            let plan = optimize_expected_network_bytes(height, -40.0).unwrap();
            let cuckoo = get_cuckoo_params(height);
            assert_eq!(plan.max_attempts, 1);
            assert_eq!(plan.cuckoo_tables, cuckoo.num_tables());
            let bound = log2_query_failure_bound(&plan.spiral)
                + ((height + cuckoo.num_tables()) as f64).log2();
            assert_eq!(plan.log2_final_failure_bound, bound);
            assert!(bound < -40.0);
            assert_eq!(plan.expected_network_bytes,
                total_network_bytes_with_params(&cuckoo, &plan.spiral) as f64);
        }
    }

    #[test]
    fn custom_network_bytes_count_each_response_instance() {
        let cuckoo = get_cuckoo_params(20);
        let mut spiral = get_spiral_mb_params(4);
        spiral.instances = 2;
        // One extra 7,680-byte response instance for each table and tree level.
        assert_eq!(
            total_network_bytes_with_params(&cuckoo, &spiral),
            7_651_144 + 31 * 7_680
        );
    }

    #[test]
    fn small_expansion_lengths() {
        let mut params = get_spiral_mb_params(4);
        for (left, right, bits) in [(8, 8, 14.301972), (5, 8, 12.376997), (4, 8, 0.0)] {
            params.t_exp_left = left;
            params.t_exp_right = right;
            let n = response_noise(&params, false);
            let old = (n.log2_tails
                - PI * n.margin.powi(2) / (LN_2 * (n.packed(n.max_key_norm_squared) + n.rounding)))
                .min(0.0);
            assert_eq!(old, 0.0);
            assert!((log2_query_failure_bound(&params) + bits).abs() < 1e-6);
        }
    }

    #[test]
    fn expanded_and_direct_queries() {
        let expanded = get_spiral_mb_params(268);
        let mut direct = expanded.clone();
        direct.expand_queries = false;
        let bounds = log2_query_failure_bounds(&[expanded, direct]);
        // The expanded case integrates the Regev key; direct upload has no
        // expansion masks or Regev-to-GSW conversion.
        assert!((bounds[0] - -190.6303899411802).abs() < 1e-9);
        assert!((bounds[1] - -272.81414462867446).abs() < 1e-9);
        assert!(log2_query_failure_bounds(&[]).is_empty());
    }

    #[test]
    fn single_dimension_and_instance_union_bound() {
        let mut params = get_spiral_mb_params(1);
        params.db_dim_1 = 6; // Reference case with 64 items and no folding.
        params.db_dim_2 = 0;
        params.t_exp_right = params.t_exp_left;
        let single = log2_query_failure_bound(&params);
        assert!((single - -274.6073414396198).abs() < 1e-9);
        params.instances = 4;
        assert_eq!(log2_query_failure_bound(&params), single + 2.0);
        params.q2_bits = 14;
        assert_eq!(log2_query_failure_bound(&params), 0.0);
    }

    #[test]
    fn repeated_queries_with_shared_setup() {
        let params = get_spiral_mb_params(268);
        assert_eq!(log2_all_queries_fail_bound(&params, 0), 0.0);
        let single = log2_query_failure_bound(&params);
        assert_eq!(log2_all_queries_fail_bound(&params, 1), single);
        // Independent calculation at d=2048 with packed squared width
        // 0.01383722284 + 3.28902016e-8 ||s_reg||² and scalar key MGF ≈√2.
        for (k, expected) in [(2, -103.60557400), (3, -127.73999946), (10, -205.95252225)] {
            let bound = log2_all_queries_fail_bound(&params, k);
            assert!((bound - single.min(expected)).abs() < 1e-6);
        }
        let many = log2_all_queries_fail_bound(&params, usize::MAX);
        assert!((-318.0..-317.0).contains(&many));
    }

    #[test]
    fn retry_bounds_cover_saturation_and_small_probabilities() {
        let mut params = get_spiral_mb_params(268);
        params.q2_bits = 14;
        assert_eq!(log2_all_queries_fail_bound(&params, 2), 0.0);
        params.expand_queries = false;
        params.q2_bits = 22;
        let single = log2_all_queries_fail_bound(&params, 1);
        let two = log2_all_queries_fail_bound(&params, 2);
        assert!(single < -1074.0 && two.is_finite() && two <= single);
    }
}
