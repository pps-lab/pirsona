//! Isolate noise in sparse boundary retrieval without changing Spiral.
use spiral_rs::{
    client::Client,
    poly::{PolyMatrix, PolyMatrixNTT, PolyMatrixRaw},
    server,
};
use zk_passkeys::spiral_db_utils::get_spiral_treepir_params;

fn show(label: &str, dec: &PolyMatrixRaw<'_>, expected: &[u64]) {
    let q = dec.params.modulus as i128;
    let scale = 4.0 * dec.params.pt_modulus as f64 / q as f64;
    let errors: Vec<_> = dec
        .data
        .as_slice()
        .iter()
        .zip(expected)
        .map(|(&x, &m)| {
            let e = (x as i128 - m as i128 + q / 2).rem_euclid(q) - q / 2;
            e as f64 * scale
        })
        .collect();
    let max = errors.iter().copied().map(f64::abs).fold(0.0, f64::max);
    let rms = (errors.iter().map(|e| e * e).sum::<f64>() / errors.len() as f64).sqrt();
    println!("{label},{max},{rms}");
}

fn main() {
    let family = std::env::args().nth(1).unwrap_or("rejected".into());
    let mut p = get_spiral_treepir_params(28);
    if family == "rejected" || family == "noiseless" {
        p.t_exp_left = 9;
        p.t_exp_right = 9;
        p.t_gsw = 12;
        p.t_conv = 3;
        p.q2_bits = 22;
    } else if family == "old" {
        p.t_exp_left = 8;
        p.t_exp_right = 56;
    }
    if family == "noiseless" {
        p.noise_width = 1e-8;
    }
    let mut client = Client::init(&p);
    let keys = client.generate_keys();
    let target = p.num_items() - 1;
    let query = client.generate_query(target);
    let mut v: Vec<_> = (0..1 << p.g())
        .map(|_| PolyMatrixNTT::zero(&p, 2, 1))
        .collect();
    v[0] = query.ct.as_ref().unwrap().ntt();
    server::coefficient_expansion(
        &mut v,
        p.g(),
        p.stop_round(),
        &p,
        keys.v_expansion_left.as_ref().unwrap(),
        keys.v_expansion_right
            .as_ref()
            .unwrap_or(keys.v_expansion_left.as_ref().unwrap()),
        &p.get_v_neg1(),
        p.t_gsw * p.db_dim_2,
    );
    let mut folding: Vec<_> = (0..p.db_dim_2)
        .map(|_| PolyMatrixNTT::zero(&p, 2, 2 * p.t_gsw))
        .collect();
    let inputs: Vec<_> = (0..p.t_gsw * p.db_dim_2)
        .map(|i| v[2 * i + 1].clone())
        .collect();
    server::regev_to_gsw(
        &mut folding,
        &inputs,
        &keys.v_conversion.as_ref().unwrap()[0],
        &p,
        1,
        0,
    );
    let negative = server::get_v_folding_neg(&p, &folding);
    let mut expected = vec![0; p.poly_len * p.n * p.n];
    let mut ciphertexts = Vec::new();
    for trial in 0..p.n * p.n {
        let mut out: Vec<_> = (0..1 << p.db_dim_2)
            .map(|_| PolyMatrixRaw::zero(&p, 2, 1))
            .collect();
        if trial == 0 || trial == 3 {
            let (item, start, value) = if trial == 0 {
                (17, 0, 42)
            } else {
                (target, p.poly_len - 32, 43)
            };
            let mut data = PolyMatrixRaw::zero(&p, 1, 1);
            data.data.as_mut_slice()[start..start + 32].fill(value);
            let row = item % out.len();
            out[row] = (&v[2 * (item >> p.db_dim_2)] * &data.ntt()).raw();
            if trial == 3 {
                expected[trial * p.poly_len + start..trial * p.poly_len + start + 32]
                    .fill(value * (p.modulus / p.pt_modulus));
            }
        }
        server::fold_ciphertexts(&p, &mut out, &folding, &negative);
        let dec = client.decrypt_matrix_reg(&out[0].ntt()).raw();
        show(
            &format!("folded_{trial}"),
            &dec,
            &expected[trial * p.poly_len..(trial + 1) * p.poly_len],
        );
        ciphertexts.push(out.swap_remove(0));
    }
    let packed = server::pack(&p, &ciphertexts, &keys.v_packing).raw();
    let dec = client.decrypt_matrix_gsw(&packed.ntt()).raw();
    show("packed", &dec, &expected);
    let response = server::encode(&p, &vec![packed]);
    let mut maximum = 0_f64;
    let result = client.decode_response_with_coefficients(&response, |i, r, q2| {
        let m = if expected[i] > 0 { 43 } else { 0 };
        let period = 1024 * q2;
        let e = (r - 4 * q2 * m + period / 2).rem_euclid(period) - period / 2;
        maximum = maximum.max(e.unsigned_abs() as f64 / q2 as f64);
    });
    let wrong = result
        .iter()
        .take(expected.len())
        .enumerate()
        .filter(|&(i, x)| *x != if expected[i] > 0 { 43 } else { 0 })
        .count();
    println!("switched,{maximum},wrong={wrong}");
}
