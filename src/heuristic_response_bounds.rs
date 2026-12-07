//! Paper-style Gaussian independence model, with shared unsigned-digit means.
//!
//! This is a heuristic, not an unconditional correctness certificate. Fresh
//! errors and the centered residuals of nonzero ciphertext gadget digits are
//! modeled as independent Gaussian innovations. Nonzero masks use the usual
//! uniform-radix model (mean <= B/2, centered second moment <= B^2/4).
//! Zero ciphertexts can instead give nonzero mean *differences* during folding.
//!
//! The old model whitened every multiplication. That loses a real dependency:
//! all GSW columns use the SAME conversion key. Write J=1+X+...+X^(d-1).
//! A conversion digit's mean contributes (B_conv/2) J e. A folding digit
//! difference can have mean +/-B_gsw/2. Reuse across columns and folds therefore
//! contributes a shared J^2 e term, with weights added BEFORE squaring.
//! We retain the paper's white variance bound as well (deliberately counting
//! some noise twice), plus J terms for the remaining shared contributions.
//!
//! Supremum bounds keep those correlations. For white Gaussian coefficients
//! of width sigma (variance sigma^2/(2*pi)), E||H e||_infinity is at most
//! sigma/(2*sqrt(2*d)) sum_k |H(zeta_k)|, by Fourier inversion and the Rayleigh
//! mean. Here |J(zeta_k)|=1/|sin(pi*(2k+1)/(2d))|, sum |J|^2=d^2, and
//! ||J^2||_2^2=d(d^2+2)/3. Triangle inequalities cover shared sources; Gaussian
//! Lipschitz concentration bounds the tail of the resulting global envelope.
//! No independent-attempt improvement is claimed.

use crate::response_bounds;
use spiral_rs::{
    client::HAMMING_WEIGHT,
    gadget::get_bits_per,
    params::{Params, Q2_VALUES},
};
use std::{
    collections::HashMap,
    f64::consts::{LN_2, PI},
    sync::{Mutex, OnceLock},
};

fn cached(
    key: usize,
    cache: &OnceLock<Mutex<HashMap<usize, f64>>>,
    f: impl FnOnce() -> f64,
) -> f64 {
    *cache
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(key)
        .or_insert_with(f)
}

fn j_absolute_sum(d: usize) -> f64 {
    static CACHE: OnceLock<Mutex<HashMap<usize, f64>>> = OnceLock::new();
    cached(d, &CACHE, || {
        (0..d)
            .map(|k| {
                (PI * (2 * k + 1) as f64 / (2 * d) as f64)
                    .sin()
                    .abs()
                    .recip()
            })
            .sum()
    })
}

// E max_i |Z_i| for M standard-width Gaussian coordinates; no independence
// between coordinates is needed. Take the better of the MGF bound and a
// Mills-ratio tail integral. The latter matters for the largest old preset.
fn white_max_factor(m: usize) -> f64 {
    static CACHE: OnceLock<Mutex<HashMap<usize, f64>>> = OnceLock::new();
    cached(m, &CACHE, || {
        let mgf = ((2.0 * m as f64).ln() / PI).sqrt();
        let (mut lo, mut hi) = (0.0, mgf);
        for _ in 0..64 {
            let a = (lo + hi) / 2.0;
            if (m as f64 / PI).ln() - a.ln() - PI * a * a > 0.0 {
                lo = a;
            } else {
                hi = a;
            }
        }
        mgf.min(hi + 1.0 / (2.0 * PI * hi))
    })
}

fn digit_sums(p: &Params, t: usize) -> (f64, f64) {
    let bits = get_bits_per(p, t);
    let mask = (1u64 << bits) - 1;
    let mut sum = 0.0;
    let mut square = 0.0;
    for offset in (0..64).step_by(bits).take(t) {
        let b = mask.min(p.modulus >> offset) as f64;
        sum += b;
        square += b * b;
    }
    (sum, square)
}

pub(crate) struct Model {
    // E(max noise), with the deterministic decoding allowances included.
    mean_envelope: f64,
    // 2*pi times an upper bound on the squared Gaussian Lipschitz constant.
    lipschitz_width_squared: f64,
}

impl Model {
    pub(crate) fn new(p: &Params) -> Option<Self> {
        if !response_bounds::supports(p) {
            return None;
        }
        let d = p.poly_len as f64;
        let fresh = p.noise_width.powi(2);
        // Tiny widths magnify finite-CDF quantization atoms; the exact sampler
        // certificate handles those instead of a continuous Gaussian proxy.
        if !fresh.is_finite() || p.noise_width < 1.0 {
            return None;
        }
        let (_, conv_square) = digit_sums(p, p.t_conv);
        let (gsw_sum, gsw_square) = if p.db_dim_2 > 0 {
            digit_sums(p, p.t_gsw)
        } else {
            (0.0, 0.0)
        };
        let mut regev = fresh;
        let mut odd = fresh;
        let mut even = fresh;
        let mut shared_j = 0.0;
        let mut shared_j2 = 0.0;
        // Honest fresh key generation produces exactly 2*HAMMING_WEIGHT
        // nonzero +/-1 coefficients. Gaussian-key moments from the crates.io
        // version must not be used for this ternary-key implementation.
        let h = (2 * HAMMING_WEIGHT) as f64;
        let conversion = 2.0 * d * conv_square * fresh;
        if p.expand_queries {
            let (_, left) = digit_sums(p, p.t_exp_left);
            let (_, right) = digit_sums(p, p.t_exp_right);
            if p.g() > 0 {
                let first = if p.db_dim_2 > 0 { right } else { left };
                regev = 4.0 * fresh + d * first * fresh;
                for _ in 1..p.g() {
                    regev = 4.0 * regev + d * left * fresh;
                }
            }
            if p.db_dim_2 > 0 {
                odd = 4.0 * fresh + d * right * fresh;
                for _ in 0..p.stop_round() {
                    odd = 4.0 * odd + d * right * fresh;
                }
                even = h * odd + conversion;
                let weight = p.db_dim_2 as f64 * gsw_sum / 2.0;
                // All columns/folds can share the same expansion errors. The
                // even and odd source errors may be correlated too.
                let expansion = weight * (h.sqrt() + 1.0) * odd.sqrt();
                let conversion_residual = weight * (conversion / 4.0).sqrt();
                shared_j = expansion + conversion_residual;
                // Two conversion rows use each unsigned gadget digit. Reuse
                // is coherent across GSW columns and across folding steps.
                shared_j2 = weight * (fresh * conv_square / 2.0).sqrt();
            }
        }
        let first = p.num_expanded() as f64 * d * (p.pt_modulus as f64 / 2.0).powi(2) * regev;
        let fold = p.db_dim_2 as f64 * d * gsw_square * (even + odd);
        let packing = p.n as f64 * d * conv_square * fresh;
        let scale = 4.0 * p.pt_modulus as f64 / p.modulus as f64;
        let q2 = Q2_VALUES[p.q2_bits as usize] as f64;
        // First-row rounding is modeled as independent centered half-unit
        // residues, with a fixed-weight ternary secret: Hoeffding gives width
        // squared pi*h/2. Lower-row rounding costs a deterministic 1/2.
        let rounding = (4.0 * p.pt_modulus as f64 / q2).powi(2) * PI * h / 2.0;
        let white = (scale * scale * (first + fold + packing) + rounding).sqrt();
        shared_j *= scale;
        shared_j2 *= scale;
        // Packing keys are independent of the query. Their unsigned means
        // produce one additional J term, even for direct upload.
        // Sum over all output rows/packing keys so the envelope also covers
        // every packed matrix entry and instance using those same keys.
        shared_j += scale * (p.n * p.n) as f64 * (fresh * conv_square / 4.0).sqrt();
        let coefficients = p
            .instances
            .checked_mul(p.n)?
            .checked_mul(p.n)?
            .checked_mul(p.poly_len)?;
        let mean_white = white * white_max_factor(coefficients);
        let mean_j = shared_j * j_absolute_sum(p.poly_len) / (2.0 * (2.0 * d).sqrt());
        let mean_j2 = shared_j2 * d.powf(1.5) / (2.0 * 2.0_f64.sqrt());
        let j2_norm_squared = d * (d * d + 2.0) / 3.0;
        // Triangle inequality does not assume these groups are independent.
        let width = white + shared_j * d.sqrt() + shared_j2 * j2_norm_squared.sqrt();
        let allowance = 0.5 + scale * (p.modulus % p.pt_modulus) as f64 / 2.0;
        let result = Self {
            mean_envelope: allowance + mean_white + mean_j + mean_j2,
            lipschitz_width_squared: width * width,
        };
        if !result.mean_envelope.is_finite() || !result.lipschitz_width_squared.is_finite() {
            None
        } else {
            Some(result)
        }
    }

    pub(crate) fn envelope(&self, log2_tail: f64) -> f64 {
        self.mean_envelope + (-log2_tail * LN_2 * self.lipschitz_width_squared / PI).sqrt()
    }
}
