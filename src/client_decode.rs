//! Response decoding, vendored from `spiral_rs::client::Client::decode_response` so that the
//! q2 parameter set and the NTT of the secret key are computed once per client instead of once
//! per decoded response (11 + height per presence check, in single-threaded wasm).
//!
//! For `n > 1` a response packs an `n × n` matrix of plaintext polynomials: the first row holds
//! `n` q2-rescaled polynomials, the rest `n * n` q1-rescaled ones, and entry `(i, j)` decrypts
//! with `sk[i] * first[j]` (`sk` is the `n × 1` GSW secret key), exactly as
//! `spiral_rs::client::Client::decode_response`. The plaintext is the polynomials row-major.

use crate::config::PirConfig;
use rand_chacha::ChaCha20Rng;
use rand_chacha::rand_core::SeedableRng;
use spiral_rs::aligned_memory::AlignedMemory64;
use spiral_rs::arith::{barrett_coeff_u64, log2_ceil, recenter};
use spiral_rs::discrete_gaussian::DiscreteGaussian;
use spiral_rs::ntt::{ntt_forward, ntt_inverse};
use spiral_rs::params::{Params, Q2_VALUES};
use spiral_rs::poly::{PolyMatrix, PolyMatrixRaw};
use spiral_rs::util::read_arbitrary_bits;

pub struct DecodeCtx {
  q2_params: Params,
  /// NTT (mod q2) of each of the `n` polynomials of the GSW secret key. Every buffer handed to
  /// spiral-rs's NTT is an `AlignedMemory64`: its AVX2 path loads with `_mm256_load_si256`, which
  /// faults on a `Vec<u64>` that is not 32-byte aligned (builds with `-C target-cpu=native`).
  sk_ntt: Vec<AlignedMemory64>,
  n: usize,
  q1: u64,
  q2: u64,
  p: u64,
}

impl DecodeCtx {
  /// `seed` is the seed the spiral client's secret keys were generated from
  /// (`Client::generate_keys_from_seed`): the GSW key is the first thing sampled from it.
  pub fn new(cfg: &'static PirConfig, seed: [u8; 32]) -> Self {
    let params = &cfg.spiral;
    let q2 = Q2_VALUES[params.q2_bits as usize];
    let q2_params = Params::init(
      params.poly_len,
      &vec![q2],
      params.noise_width,
      params.n,
      params.pt_modulus,
      params.q2_bits,
      params.t_conv,
      params.t_exp_left,
      params.t_exp_right,
      params.t_gsw,
      params.expand_queries,
      params.db_dim_1,
      params.db_dim_2,
      params.instances,
      params.db_item_size,
    );
    let dims = params.get_sk_gsw();
    let mut sk_gsw = PolyMatrixRaw::zero(params, dims.0, dims.1);
    let dg = DiscreteGaussian::init(params.noise_width);
    dg.sample_matrix(&mut sk_gsw, &mut ChaCha20Rng::from_seed(seed));
    let poly_len = params.poly_len;
    let sk_ntt = (0..params.n)
      .map(|r| {
        let mut v = AlignedMemory64::new(poly_len);
        for (z, o) in v.as_mut_slice().iter_mut().enumerate() {
          *o = recenter(sk_gsw.data[r * poly_len + z], params.modulus, q2);
        }
        ntt_forward(&q2_params, v.as_mut_slice());
        v
      })
      .collect();
    DecodeCtx { q2_params, sk_ntt, n: params.n, q1: 4 * params.pt_modulus, q2, p: params.pt_modulus }
  }

  /// Decodes one encoded Spiral response into the item's plaintext bytes (one per coefficient,
  /// `n * n` polynomials row-major).
  pub fn decode(&self, data: &[u8]) -> Vec<u8> {
    let len = self.q2_params.poly_len;
    let n = self.n;
    let q1_bits = log2_ceil(self.q1) as usize;
    let q2_bits = log2_ceil(self.q2) as usize;
    let mut first: Vec<AlignedMemory64> = (0..n).map(|_| AlignedMemory64::new(len)).collect();
    let mut rest = vec![0u64; n * n * len];
    let mut bit_offs = 0;
    for row in first.iter_mut() {
      for v in row.as_mut_slice().iter_mut() {
        *v = read_arbitrary_bits(data, bit_offs, q2_bits);
        bit_offs += q2_bits;
      }
    }
    for v in rest.iter_mut() {
      *v = read_arbitrary_bits(data, bit_offs, q1_bits);
      bit_offs += q1_bits;
    }
    for row in first.iter_mut() {
      ntt_forward(&self.q2_params, row.as_mut_slice());
    }

    let q1 = self.q1 as i64;
    let q2 = self.q2 as i64;
    let p = self.p as i128;
    let denom = (self.q2 * (self.q1 / self.p)) as i64;
    let mut out = vec![0u8; n * n * len];
    let mut prod = AlignedMemory64::new(len);
    for i in 0..n {
      for j in 0..n {
        for ((o, f), s) in prod.as_mut_slice().iter_mut().zip(first[j].as_slice()).zip(self.sk_ntt[i].as_slice()) {
          *o = barrett_coeff_u64(&self.q2_params, *f * *s, 0);
        }
        ntt_inverse(&self.q2_params, prod.as_mut_slice());
        let base = (i * n + j) * len;
        for z in 0..len {
          let mut val_first = prod[z] as i64;
          if val_first >= q2 / 2 {
            val_first -= q2;
          }
          let mut val_rest = rest[base + z] as i64;
          if val_rest >= q1 / 2 {
            val_rest -= q1;
          }
          let r = val_first * q1 + val_rest * q2;
          let sign: i64 = if r >= 0 { 1 } else { -1 };
          let mut res = ((r + sign * (denom / 2)) as i128) / (denom as i128);
          res = (res + (denom as i128 / p) * p + 2 * p) % p;
          out[base + z] = res as u8;
        }
      }
    }
    out
  }
}
