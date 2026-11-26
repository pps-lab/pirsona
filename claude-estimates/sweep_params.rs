//! Sweep Spiral parameter sets: public-parameter size, compressibility, keygen and server
//! answer time, and the noise margin (pre- and post-modulus-switch), so we can pick a smaller
//! upload without hurting correctness.
use rand::Rng;
use spiral_rs::client::{Client, PublicParameters, Query};
use spiral_rs::params::Params;
use spiral_rs::poly::*;
use spiral_rs::server::*;
use spiral_rs::util::params_from_json;
use std::time::Instant;

fn json(nu1: usize, nu2: usize, tgsw: usize, tconv: usize, tl: usize, tr: usize, q2: usize) -> String {
  format!(r#"{{"n": 1, "nu_1": {nu1}, "nu_2": {nu2}, "p": 256, "q2_bits": {q2}, "t_gsw": {tgsw}, "t_conv": {tconv}, "t_exp_left": {tl}, "t_exp_right": {tr}, "instances": 1}}"#)
}

fn breakdown(p: &Params) -> String {
  let pk = p.n * p.t_conv;
  let l = p.g() * p.t_exp_left;
  let r = (p.stop_round() + 1) * p.t_exp_right;
  let c = 2 * p.t_conv;
  format!("polys: pack {pk} left {l} (g={}) right {r} (rounds={}) conv {c}", p.g(), p.stop_round() + 1)
}

/// Replicates process_query, returning the packed ciphertext before modulus switching.
fn answer_ntt<'a>(params: &'a Params, pp: &PublicParameters<'a>, q: &Query<'a>, db: &[u64]) -> PolyMatrixNTT<'a> {
  let dim0 = 1 << params.db_dim_1;
  let num_per = 1 << params.db_dim_2;
  let (v_reg, v_folding) = expand_query(params, pp, q);
  let v_folding_neg = get_v_folding_neg(params, &v_folding);
  let mut inter: Vec<_> = (0..num_per).map(|_| PolyMatrixNTT::zero(params, 2, 1)).collect();
  let mut inter_raw: Vec<_> = (0..num_per).map(|_| PolyMatrixRaw::zero(params, 2, 1)).collect();
  multiply_reg_by_database(&mut inter, db, v_reg.as_slice(), params, dim0, num_per);
  for i in 0..inter.len() {
    from_ntt(&mut inter_raw[i], &inter[i]);
  }
  fold_ciphertexts(params, &mut inter_raw, &v_folding, &v_folding_neg);
  pack(params, &vec![inter_raw[0].clone()], &pp.v_packing)
}

fn erfc(x: f64) -> f64 {
  // Abramowitz-Stegun 7.1.26 is too coarse in the tail; use the asymptotic form for x > 3.
  if x > 3.0 {
    let t = (-x * x).exp() / (x * std::f64::consts::PI.sqrt());
    t * (1.0 - 1.0 / (2.0 * x * x) + 3.0 / (4.0 * x.powi(4)))
  } else {
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let y = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    y * (-x * x).exp()
  }
}

fn main() {
  let sets: Vec<(&str, String)> = std::env::args()
    .skip(1)
    .map(|a| {
      let v: Vec<usize> = a.split(',').map(|x| x.parse().unwrap()).collect();
      let s: &'static str = Box::leak(a.clone().into_boxed_str());
      (s, json(v[0], v[1], v[2], v[3], v[4], v[5], *v.get(6).unwrap_or(&20)))
    })
    .collect();
  let trials: usize = std::env::var("TRIALS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
  for (name, js) in sets {
    let params: &'static Params = Box::leak(Box::new(params_from_json(&js)));
    let target = 1234 % params.num_items();
    // DBSET=<set>: build the database under another parameter set (same dims) to check that
    // one server database can answer clients of both sets.
    let db_params: &'static Params = match std::env::var("DBSET") {
      Ok(v) => { let v: Vec<usize> = v.split(',').map(|x| x.parse().unwrap()).collect(); Box::leak(Box::new(params_from_json(&json(v[0], v[1], v[2], v[3], v[4], v[5], 20)))) }
      Err(_) => params,
    };
    let (item_db, db) = generate_random_db_and_get_item(db_params, target);
    let mut item = PolyMatrixRaw::zero(params, 1, 1);
    item.data.as_mut_slice().copy_from_slice(item_db.data.as_slice());
    let mut sq_pre = 0f64;
    let mut sq_post = 0f64;
    let mut max_post = 0f64;
    let mut max_pre = 0f64;
    let mut n_pre = 0usize;
    let mut errors = 0usize;
    let mut keygen_ms = 0.0;
    let mut answer_ms = Vec::new();
    let mut deser_ms = 0.0;
    let mut pp_bytes = Vec::new();
    for t in 0..trials {
      let mut client = Client::init(params);
      let seed: [u8; 32] = rand::thread_rng().gen();
      let t0 = Instant::now();
      let pp = client.generate_keys_from_seed(seed);
      let ser = pp.serialize();
      keygen_ms += t0.elapsed().as_secs_f64() * 1e3;
      assert_eq!(ser.len(), params.setup_bytes());
      let t0 = Instant::now();
      let pp2 = PublicParameters::deserialize(params, &ser);
      deser_ms += t0.elapsed().as_secs_f64() * 1e3;
      if t == 0 {
        pp_bytes = ser;
      }
      let q = client.generate_query(target);
      let qser = q.serialize();
      let q2 = Query::deserialize(params, &qser);
      let t0 = Instant::now();
      let resp = process_query(params, &pp2, &q2, db.as_slice());
      answer_ms.push(t0.elapsed().as_secs_f64() * 1e3);
      let dec = client.decode_response(&resp);
      post_noise(params, &client, &resp, &item, &mut sq_post, &mut max_post);
      for z in 0..params.poly_len {
        if dec[z] as u64 != item.data[z] {
          errors += 1;
        }
      }
      // Noise before modulus switching.
      let ct = answer_ntt(params, &pp2, &q2, db.as_slice());
      let d = client.decrypt_matrix_gsw(&ct).raw();
      let qm = params.modulus as f64;
      let delta = qm / params.pt_modulus as f64;
      for z in 0..params.poly_len {
        let v = d.data[z] as f64;
        let m = item.data[z] as f64;
        let mut e = v - m * delta;
        e = e.rem_euclid(qm);
        if e > qm / 2.0 {
          e -= qm;
        }
        sq_pre += e * e;
        max_pre = max_pre.max(e.abs());
        n_pre += 1;
      }
    }
    let sigma = (sq_pre / n_pre as f64).sqrt();
    let delta = params.modulus as f64 / params.pt_modulus as f64;
    // Per-coefficient failure probability if pre-switch noise alone were Gaussian (bound: delta/2).
    let p_fail = erfc((delta / 2.0) / (sigma * 2f64.sqrt()));
    let sigma_post = (sq_post / n_pre as f64).sqrt();
    let p_fail_post = erfc(0.5 / (sigma_post * 2f64.sqrt()));
    let dir = std::env::var("OUT").unwrap_or("/tmp".into());
    std::fs::write(format!("{dir}/pp_{}.bin", name.replace(',', "_")), &pp_bytes).unwrap();
    answer_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
      "{name}: setup {:.2} MB, query {} B, resp {} B, items {} | {} | keygen {:.0} ms, deser {:.0} ms, answer(1 thread? no, rayon) median {:.0} ms | errors {errors}/{} | pre-switch noise sigma 2^{:.1}, max 2^{:.1}, delta/2 = 2^{:.1}, margin {:.1} bits, p_fail/coeff ~ {:.1e} | post-switch sigma {:.4} (of 0.5), max {:.3}, p_fail/coeff ~ {:.1e}, per check (31 x 2048 coeffs) ~ {:.1e}",
      params.setup_bytes() as f64 / 1048576.0,
      params.query_bytes(),
      resp_bytes(params),
      params.num_items(),
      breakdown(params),
      keygen_ms / trials as f64,
      deser_ms / trials as f64,
      answer_ms[answer_ms.len() / 2],
      trials * params.poly_len,
      sigma.log2(),
      max_pre.log2(),
      (delta / 2.0).log2(),
      (delta / 2.0).log2() - sigma.log2(),
      p_fail,
      sigma_post, max_post, p_fail_post, p_fail_post * 31.0 * 2048.0
    );
  }
}

fn resp_bytes(p: &Params) -> usize {
  let q1_bits = spiral_rs::arith::log2_ceil(4 * p.pt_modulus) as usize;
  let bits = p.instances * (p.q2_bits as usize * p.n * p.poly_len + q1_bits * p.n * p.n * p.poly_len);
  bits.div_ceil(64) * 8
}

/// Post-modulus-switch error in units of the decoding step (failure at |err| >= 0.5).
fn post_noise(params: &Params, client: &Client, data: &[u8], item: &PolyMatrixRaw, sq: &mut f64, mx: &mut f64) {
  use spiral_rs::arith::*;
  use spiral_rs::params::Q2_VALUES;
  use spiral_rs::util::read_arbitrary_bits;
  let p = params.pt_modulus;
  let q1 = 4 * p;
  let q1_bits = log2_ceil(q1) as usize;
  let q2 = Q2_VALUES[params.q2_bits as usize];
  let q2_bits = params.q2_bits as usize;
  let q2_params: &'static Params = Box::leak(Box::new(Params::init(params.poly_len, &vec![q2], params.noise_width, params.n, params.pt_modulus, params.q2_bits, params.t_conv, params.t_exp_left, params.t_exp_right, params.t_gsw, params.expand_queries, params.db_dim_1, params.db_dim_2, params.instances, params.db_item_size)));
  let sk = client_sk_gsw(params, client);
  let mut sk_q2 = PolyMatrixRaw::zero(q2_params, 1, 1);
  for i in 0..params.poly_len { sk_q2.data[i] = recenter(sk.data[i], params.modulus, q2); }
  let mut first = PolyMatrixRaw::zero(q2_params, 1, 1);
  let mut rest = vec![0u64; params.poly_len];
  let mut off = 0;
  for i in 0..params.poly_len { first.data[i] = read_arbitrary_bits(data, off, q2_bits); off += q2_bits; }
  for i in 0..params.poly_len { rest[i] = read_arbitrary_bits(data, off, q1_bits); off += q1_bits; }
  let prod = (&sk_q2.ntt() * &first.ntt()).raw();
  let denom = (q2 * (q1 / p)) as f64;
  for i in 0..params.poly_len {
    let mut a = prod.data[i] as i64; if a >= q2 as i64 / 2 { a -= q2 as i64; }
    let mut b = rest[i] as i64; if b >= q1 as i64 / 2 { b -= q1 as i64; }
    let r = (a as f64) * q1 as f64 + (b as f64) * q2 as f64; // ~ q2*q1 * (m/p) + err
    let m = item.data[i] as f64;
    let modv = q2 as f64 * q1 as f64;
    let mut e = (r - m * denom).rem_euclid(modv);
    if e > modv / 2.0 { e -= modv; }
    let e = e / denom;
    *sq += e * e;
    *mx = mx.max(e.abs());
  }
}

/// Re-derives sk_gsw: Client keeps it private, but decrypt_matrix_gsw of a unit ciphertext exposes it.
fn client_sk_gsw<'a>(params: &'a Params, client: &Client<'a>) -> PolyMatrixRaw<'a> {
  // ct = (1, 0): decrypt gives sk_full * ct = first column of sk_full = sk_gsw (row-major [sk | I]).
  let mut ct = PolyMatrixRaw::zero(params, 2, 1);
  ct.data[0] = 1;
  client.decrypt_matrix_gsw(&ct.ntt()).raw()
}