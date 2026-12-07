//! Response decoding, vendored from `spiral_rs::client::Client::decode_response` so that the
//! q2 parameter set and the NTT of the secret key are computed once per client instead of once
//! per decoded response (31 per presence check, in single-threaded wasm).

use crate::config::PirConfig;
use rand_chacha::ChaCha20Rng;
use rand_chacha::rand_core::SeedableRng;
use spiral_rs::arith::{barrett_coeff_u64, log2_ceil, recenter};
use spiral_rs::discrete_gaussian::DiscreteGaussian;
use spiral_rs::ntt::{ntt_forward, ntt_inverse};
use spiral_rs::params::{Params, Q2_VALUES};
use spiral_rs::poly::{PolyMatrix, PolyMatrixRaw};
use spiral_rs::util::read_arbitrary_bits;

pub struct DecodeCtx {
  q2_params: Params,
  /// NTT (mod q2) of the GSW secret key.
  sk_ntt: Vec<u64>,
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
    let mut sk_ntt = vec![0u64; params.poly_len];
    for (i, v) in sk_ntt.iter_mut().enumerate() {
      *v = recenter(sk_gsw.data[i], params.modulus, q2);
    }
    ntt_forward(&q2_params, &mut sk_ntt);
    DecodeCtx { q2_params, sk_ntt, q1: 4 * params.pt_modulus, q2, p: params.pt_modulus }
  }

  /// Decodes one encoded Spiral response into the item's plaintext bytes (one per coefficient).
  pub fn decode(&self, data: &[u8]) -> Vec<u8> {
    let n = self.q2_params.poly_len;
    let q1_bits = log2_ceil(self.q1) as usize;
    let q2_bits = log2_ceil(self.q2) as usize;
    let mut first_row = vec![0u64; n];
    let mut rest = vec![0u64; n];
    let mut bit_offs = 0;
    for v in first_row.iter_mut() {
      *v = read_arbitrary_bits(data, bit_offs, q2_bits);
      bit_offs += q2_bits;
    }
    for v in rest.iter_mut() {
      *v = read_arbitrary_bits(data, bit_offs, q1_bits);
      bit_offs += q1_bits;
    }
    ntt_forward(&self.q2_params, &mut first_row);
    for (v, s) in first_row.iter_mut().zip(&self.sk_ntt) {
      *v = barrett_coeff_u64(&self.q2_params, *v * *s, 0);
    }
    ntt_inverse(&self.q2_params, &mut first_row);

    let q1 = self.q1 as i64;
    let q2 = self.q2 as i64;
    let p = self.p as i128;
    let denom = (self.q2 * (self.q1 / self.p)) as i64;
    let mut out = vec![0u8; n];
    for i in 0..n {
      let mut val_first = first_row[i] as i64;
      if val_first >= q2 / 2 {
        val_first -= q2;
      }
      let mut val_rest = rest[i] as i64;
      if val_rest >= q1 / 2 {
        val_rest -= q1;
      }
      let r = val_first * q1 + val_rest * q2;
      let sign: i64 = if r >= 0 { 1 } else { -1 };
      let mut res = ((r + sign * (denom / 2)) as i128) / (denom as i128);
      res = (res + (denom as i128 / p) * p + 2 * p) % p;
      out[i] = res as u8;
    }
    out
  }
}
