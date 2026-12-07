//! Conservative correctness bounds for the pinned Spiral implementation.
//!
//! No independence between homomorphic errors, gadget digits, reused keys, or
//! modulus-switching residues is assumed. If every freshly sampled error
//! coefficient has magnitude at most b, triangle inequalities give a uniform
//! response-error bound A*b. We union-bound the exceptional sampler outcomes
//! using the actual integer CDF, including its inclusive comparisons.
//!
//! For unsigned decomposition define D(t) = d * sum_j max_digit_j. Then
//! ||sum_j digit_j * error_j||_infinity <= D(t)*b in the negacyclic ring.
//! Expansion maps R to 2R + D(t), irrespective of reuse or correlation.
//! Regev-to-GSW has odd error O and even error at most d*O + 2D(t_conv).
//! Each fold adds D(t_gsw)*(even+odd), and packing adds n*D(t_conv).
//! Ternary secret coefficients have absolute value at most 1, so each secret
//! polynomial has l1 norm at most d. This also covers repeated key generation.
//!
//! Write q1=4p, q2=Q2_VALUES[q2_bits], and r=q mod p. Decoding is guaranteed
//! if (q1/q)*A*b + (q1/q2)*d/2 + 1/2 + (q1/q)*r/2 < 2.
//! The last three terms bound first-row rounding times the packing secret,
//! lower-row rounding, and floor(q/p) embedding. We test this inequality with
//! checked integers, with a strict threshold for ties. There is no fitted
//! variance or empirical safety factor. An inability to certify returns 1.

use spiral_rs::{
    discrete_gaussian::{DiscreteGaussian, NUM_WIDTHS},
    gadget::get_bits_per,
    params::{Params, Q2_VALUES},
};

pub(crate) struct CoefficientSampler {
    // tails[b] counts u64 draws for which the sampler returns |e| > b.
    tails: Vec<u128>,
}

impl CoefficientSampler {
    pub(crate) fn new(width: f64) -> Option<Self> {
        let support = (width * NUM_WIDTHS as f64).ceil();
        // Fail closed for invalid or impractically large sampler tables.
        if !width.is_finite() || width <= 0.0 || support > 65_536.0 {
            return None;
        }
        Self::from_cdf(&DiscreteGaussian::init(width))
    }

    fn from_cdf(sampler: &DiscreteGaussian) -> Option<Self> {
        let maximum = usize::try_from(sampler.max_val).ok()?;
        let mut masses = vec![0u128; maximum + 1];
        let mut previous = 0;
        for (i, &cutoff) in sampler.cdf_table.iter().enumerate() {
            let cumulative = cutoff as u128 + 1;
            let mass = cumulative.checked_sub(previous)?;
            *masses.get_mut(i.abs_diff(maximum))? += mass;
            previous = cumulative;
        }
        // Draws above the final cutoff return zero, so contribute to no tail.
        let mut tails = vec![0; maximum + 1];
        let mut tail = 0;
        for magnitude in (1..=maximum).rev() {
            tail += masses[magnitude];
            tails[magnitude - 1] = tail;
        }
        Some(Self { tails })
    }

    fn log2_union(&self, magnitude: u128, samples: u128) -> f64 {
        let tail = usize::try_from(magnitude)
            .ok()
            .and_then(|b| self.tails.get(b))
            .copied()
            .unwrap_or(0);
        if tail == 0 || samples == 0 {
            return f64::NEG_INFINITY;
        }
        let denominator = 1u128 << 64;
        if samples > denominator / tail {
            return 0.0;
        }
        let numerator = samples * tail;
        // Round UP to a power of two with integers. A rounded floating log
        // could otherwise claim a probability below the exact CDF mass.
        (ceil_log2(numerator) as f64 - 64.0).min(0.0)
    }
}

fn ceil_log2(value: u128) -> u32 {
    if value <= 1 {
        0
    } else {
        u128::BITS - (value - 1).leading_zeros()
    }
}

// Checked upper bound for one unsigned gadget decomposition's total l1 norm.
fn gadget_l1(params: &Params, digits: usize) -> Option<u128> {
    if digits == 0 {
        return None;
    }
    let bits = get_bits_per(params, digits);
    if bits == 0 || bits >= 64 {
        return None;
    }
    let coverage = digits.checked_mul(bits)?;
    if coverage < 64 && (1u128 << coverage) <= params.modulus as u128 {
        return None;
    }
    let mask = (1u64 << bits) - 1;
    let mut sum = 0u128;
    for digit in 0..digits.min(64usize.div_ceil(bits)) {
        // automorph_poly may represent -0 as q: include q itself.
        sum = sum.checked_add(mask.min(params.modulus >> (digit * bits)) as u128)?;
    }
    sum.checked_mul(params.poly_len as u128)
}

struct ErrorBudget {
    samples: u128,
    // All error bounds are over the common denominator 2*q*q2.
    noise_step: u128,
    rounding: u128,
    denominator: u128,
    radius: u128,
    q1: u128,
}

pub(crate) fn supports(params: &Params) -> bool {
    ErrorBudget::new(params).is_some()
}

impl ErrorBudget {
    fn new(params: &Params) -> Option<Self> {
        let d = params.poly_len as u128;
        let n = params.n as u128;
        let p = params.pt_modulus as u128;
        let q = params.modulus as u128;
        let q1 = p.checked_mul(4)?;
        // The pinned scalar/AVX2 NTT paths and the optimizer use small moduli.
        // Unsupported parameter families receive the trivial bound, not a guess.
        if params.poly_len < 512
            || !params.poly_len.is_power_of_two()
            || params.instances == 0
            || n == 0
            || p <= 1
            || !params.pt_modulus.is_power_of_two()
            || q1 >= q
            || params.crt_count != 2
            || params.poly_len > 8192 / params.crt_count
            || params.poly_len_log2 != params.poly_len.ilog2() as usize
            || !(14..=28).contains(&params.q2_bits)
            || params.moduli[..params.crt_count]
                .iter()
                .any(|&v| v == 0 || v > (1 << 28))
        {
            return None;
        }
        if q != (params.moduli[0] as u128).checked_mul(params.moduli[1] as u128)?
            || q % 2 == 0
            || params.modulus_log2 != (u128::BITS - (q - 1).leading_zeros()) as u64
        {
            return None;
        }
        // The database layout and matrix constructors use usize arithmetic.
        // Certify only shapes whose shifts, products and Rust slices fit.
        let first_count_usize = 1usize.checked_shl(params.db_dim_1.try_into().ok()?)?;
        let folding_count = 1usize.checked_shl(params.db_dim_2.try_into().ok()?)?;
        let database_bytes = first_count_usize
            .checked_mul(folding_count)?
            .checked_mul(params.instances)?
            .checked_mul(params.n)?
            .checked_mul(params.n)?
            .checked_mul(params.poly_len)?
            .checked_mul(8)?;
        let packing_bytes = params
            .n
            .checked_add(1)?
            .checked_mul(params.t_conv)?
            .checked_mul(params.poly_len)?
            .checked_mul(params.crt_count)?
            .checked_mul(8)?;
        if database_bytes > isize::MAX as usize || packing_bytes > isize::MAX as usize {
            return None;
        }
        let q2 = *Q2_VALUES.get(params.q2_bits as usize)? as u128;
        if q2 == 0 || q2 >= q || (q2 - 1) % (2 * d) != 0 {
            return None;
        }
        // decode_response forms r and adds half its plaintext denominator in
        // i64 before widening to i128. Exclude families that could overflow it.
        if q1
            .checked_mul(q2.checked_add(1)?)?
            .checked_add(q2.checked_mul(2)?)?
            > i64::MAX as u128
        {
            return None;
        }
        let first_count = first_count_usize as u128;
        let conv = gadget_l1(params, params.t_conv)?;
        let mut regev = 1u128;
        let mut odd = 1u128;
        let mut even = 1u128;
        let mut polynomials = n.checked_mul(n)?.checked_mul(params.t_conv as u128)?;
        if params.db_dim_2 > 0 {
            let bits = get_bits_per(params, params.t_gsw.max(1));
            if params.t_gsw == 0 || (params.t_gsw - 1).checked_mul(bits)? >= 64 {
                return None;
            }
        }
        if params.expand_queries {
            let right_slots = (params.t_gsw as u128).checked_mul(params.db_dim_2 as u128)?;
            let g = ceil_log2(first_count.checked_add(right_slots)?);
            let stop = ceil_log2(right_slots);
            let slots = 1u128.checked_shl(g)?;
            if slots > d
                || (right_slots > 0 && first_count.max(right_slots).checked_mul(2)? > slots)
                || (right_slots == 0 && params.t_exp_left != params.t_exp_right)
                // stop_round=0 disables stopping in coefficient_expansion.
                // A single right slot is scaled correctly only if expansion
                // ends after its first round.
                || (right_slots == 1 && g != 1)
            {
                return None;
            }
            let left = gadget_l1(params, params.t_exp_left)?;
            let right = gadget_l1(params, params.t_exp_right)?;
            // coefficient_expansion uses to_ntt_no_reduce for these digits.
            for digits in [params.t_exp_left, params.t_exp_right] {
                let bits = get_bits_per(params, digits);
                if params.moduli[..params.crt_count]
                    .iter()
                    .any(|&m| (1u64 << bits) > m)
                {
                    return None;
                }
            }
            for round in 0..g {
                let switch = if round == 0 && right_slots > 0 {
                    right
                } else {
                    left
                };
                regev = regev.checked_mul(2)?.checked_add(switch)?;
            }
            if right_slots > 0 {
                for _ in 0..=stop {
                    odd = odd.checked_mul(2)?.checked_add(right)?;
                }
                even = d.checked_mul(odd)?.checked_add(conv.checked_mul(2)?)?;
            }
            polynomials = polynomials
                .checked_add((g as u128).checked_mul(params.t_exp_left as u128)?)?
                .checked_add((params.t_conv as u128).checked_mul(2)?)?
                .checked_add(1)?; // Fresh encrypted query.
            if params.version == 0 || params.t_exp_left != params.t_exp_right {
                polynomials = polynomials
                    .checked_add((stop as u128 + 1).checked_mul(params.t_exp_right as u128)?)?;
            }
        } else {
            polynomials = polynomials.checked_add(first_count)?.checked_add(
                (params.db_dim_2 as u128)
                    .checked_mul(params.t_gsw as u128)?
                    .checked_mul(2)?,
            )?;
        }
        let mut amplification = first_count
            .checked_mul(d)?
            .checked_mul(p / 2)?
            .checked_mul(regev)?;
        if params.db_dim_2 > 0 {
            // G-C and C have opposite error terms; unsigned digit differences
            // are bounded by one digit maximum, even when adaptive/correlated.
            let folding = gadget_l1(params, params.t_gsw)?
                .checked_mul(even.checked_add(odd)?)?
                .checked_mul(params.db_dim_2 as u128)?;
            amplification = amplification.checked_add(folding)?;
        }
        amplification = amplification.checked_add(n.checked_mul(conv)?)?;
        let denominator = q.checked_mul(q2)?.checked_mul(2)?;
        let noise_step = q1
            .checked_mul(q2)?
            .checked_mul(2)?
            .checked_mul(amplification)?;
        let rounding = q1
            .checked_mul(q)?
            .checked_mul(d)?
            .checked_add(q.checked_mul(q2)?)?
            .checked_add(q1.checked_mul(q2)?.checked_mul(q % p)?)?;
        Some(Self {
            samples: polynomials.checked_mul(d)?,
            noise_step,
            rounding,
            denominator,
            radius: denominator.checked_mul(2)?,
            q1,
        })
    }

    fn safe_magnitude(&self) -> Option<u128> {
        let available = self.radius.checked_sub(self.rounding)?.checked_sub(1)?;
        if self.noise_step == 0 {
            return Some(u128::MAX);
        }
        Some(available / self.noise_step)
    }

    fn envelope(&self, magnitude: u128) -> f64 {
        let cap = (self.q1 as f64).next_up() / 2.0;
        let Some(numerator) = self
            .noise_step
            .checked_mul(magnitude)
            .and_then(|n| n.checked_add(self.rounding))
        else {
            return cap;
        };
        // Outward rounding of a positive rational; the centered error also
        // always lies in [-q1/2,q1/2], independently of the noise model.
        let bound =
            ((numerator as f64).next_up() / (self.denominator as f64).next_down()).next_up();
        bound.min(cap)
    }
}

pub(crate) fn log2_failure(params: &Params, sampler: &CoefficientSampler) -> f64 {
    let Some(budget) = ErrorBudget::new(params) else {
        return 0.0;
    };
    let Some(magnitude) = budget.safe_magnitude() else {
        return 0.0;
    };
    if (sampler.tails.len() as u128) * 2 >= params.modulus as u128 {
        return 0.0;
    }
    sampler.log2_union(magnitude, budget.samples)
}

pub(crate) fn envelope(params: &Params, log2_exceedance: f64) -> f64 {
    let Some(sampler) = CoefficientSampler::new(params.noise_width) else {
        return f64::INFINITY;
    };
    let Some(budget) = ErrorBudget::new(params) else {
        return f64::INFINITY;
    };
    if (sampler.tails.len() as u128) * 2 >= params.modulus as u128 {
        return f64::INFINITY;
    }
    for magnitude in 0..sampler.tails.len() {
        if sampler.log2_union(magnitude as u128, budget.samples) <= log2_exceedance {
            return budget.envelope(magnitude as u128);
        }
    }
    unreachable!("The finite sampler support has zero exceedance probability")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spiral_db_utils::get_spiral_mb_params;

    #[test]
    fn sampler_counts_inclusive_cutoffs_and_zero_fallback_exactly() {
        let sampler = CoefficientSampler::from_cdf(&DiscreteGaussian {
            max_val: 1,
            cdf_table: vec![0, 2, 5],
        })
        .unwrap();
        // One draw returns -1, two return 0, three return +1; all remaining
        // u64 values fall through to zero. P(|e|>0) = 4/2^64 exactly.
        assert_eq!(sampler.tails, vec![4, 0]);
        assert_eq!(sampler.log2_union(0, 1), -62.0);
        assert_eq!(sampler.log2_union(0, 2), -61.0);
        assert_eq!(sampler.log2_union(0, 3), -60.0); // Round 12 up to 16.
        assert_eq!(sampler.log2_union(1, u128::MAX), f64::NEG_INFINITY);
        assert_eq!(sampler.log2_union(0, u128::MAX), 0.0);
    }

    #[test]
    fn zero_noise_does_not_certify_a_rounding_budget_that_already_exceeds_radius() {
        let mut p = get_spiral_mb_params(4);
        p.expand_queries = false;
        p.q2_bits = 14;
        assert!(ErrorBudget::new(&p).unwrap().safe_magnitude().is_none());
    }

    #[test]
    fn direct_queries_can_be_certified_for_every_sampler_outcome() {
        let mut p = get_spiral_mb_params(4);
        p.expand_queries = false;
        let sampler = CoefficientSampler::new(p.noise_width).unwrap();
        assert_eq!(log2_failure(&p, &sampler), f64::NEG_INFINITY);
        assert!(envelope(&p, -100.0) < 2.0);
        p.instances = 4;
        // The same fresh query and setup coins serve every response instance;
        // the max-coefficient event already covers them simultaneously.
        assert_eq!(log2_failure(&p, &sampler), f64::NEG_INFINITY);
    }

    #[test]
    fn invalid_parameters_fail_closed() {
        let mut p = get_spiral_mb_params(4);
        let sampler = CoefficientSampler::new(p.noise_width).unwrap();
        p.db_dim_1 = usize::MAX;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        assert!(envelope(&p, -40.0).is_infinite());
        p = get_spiral_mb_params(4);
        p.pt_modulus = 1 << 40;
        p.q2_bits = 28;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        assert!(envelope(&p, -40.0).is_infinite());
        p = get_spiral_mb_params(4);
        p.db_dim_2 = usize::BITS as usize;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        assert!(envelope(&p, -40.0).is_infinite());
        p = get_spiral_mb_params(4);
        p.crt_count = 1;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        p = get_spiral_mb_params(4);
        p.db_dim_1 = 4;
        p.db_dim_2 = 1;
        p.t_gsw = 1;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        p = get_spiral_mb_params(4);
        p.pt_modulus = 255;
        assert_eq!(log2_failure(&p, &sampler), 0.0);
        assert!(CoefficientSampler::new(f64::NAN).is_none());
        assert!(CoefficientSampler::new(f64::INFINITY).is_none());
        assert!(CoefficientSampler::new(0.0).is_none());
    }
}
