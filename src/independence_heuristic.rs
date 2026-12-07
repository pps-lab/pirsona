//! Historical independence heuristic used to select the network presets.
//! Its Gaussian secret model predates the pinned ternary-key implementation.
use spiral_rs::{
    discrete_gaussian::{DiscreteGaussian, NUM_WIDTHS},
    gadget::get_bits_per,
    params::{Params, Q2_VALUES},
};
use std::f64::consts::{LN_2, PI};

// Includes the deterministic rounding and embedding allowance in q1 units.
pub(super) fn response_error_tail(
    params: &Params,
    moments: &[KeySquareMoment],
    threshold: f64,
) -> f64 {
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
pub(super) fn response_noise_envelope(params: &Params, log2_exceedance: f64) -> f64 {
    assert!(log2_exceedance.is_finite() && log2_exceedance < 0.0);
    let Some(moments) = key_moments(params) else {
        return f64::INFINITY;
    };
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

// Log MGF of the squared norm of one polynomial from the crate's sampler.
pub(super) struct KeySquareMoment {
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
pub(super) fn key_moments(params: &Params) -> Option<[KeySquareMoment; 3]> {
    if !params.noise_width.is_finite() || !(1e-6..=16384.0).contains(&params.noise_width) {
        return None;
    }
    Some([1.0 / 64.0, 1.0 / 8.0, 0.5].map(|fraction| KeySquareMoment::new(params, fraction)))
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
