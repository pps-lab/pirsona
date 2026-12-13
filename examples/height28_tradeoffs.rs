//! Investigate gadget and response-modulus tradeoffs at the current height-28
//! database shapes. With `bench`, evaluate supplied tuples (exp,gsw,conv,q2)
//! serially against one shared database. Production presets are not modified.
use spiral_rs::{client::Client, gadget::get_bits_per, params::Params};
use std::time::Instant;
use zk_passkeys::{
    error_estimates::{
        log2_protocol_failure_bound, log2_query_failure_bounds, total_network_bytes_with_params,
    },
    keyword_pir::get_cuckoo_params,
    spiral_db_utils::{SpiralDb, get_spiral_treepir_params},
};

fn candidate(base: &Params, exp: usize, gsw: usize, conv: usize, q2: u64) -> Params {
    let mut p = base.clone();
    p.t_exp_left = exp;
    p.t_exp_right = exp;
    p.t_gsw = gsw;
    p.t_conv = conv;
    p.q2_bits = q2;
    p
}

fn main() {
    let base = get_spiral_treepir_params(28);
    let cuckoo = get_cuckoo_params(28);
    let args: Vec<_> = std::env::args().skip(1).collect();
    let bench = args.first().is_some_and(|x| x == "bench");
    let mut candidates = vec![base.clone()];
    if bench {
        for tuple in &args[1..] {
            let t: Vec<usize> = tuple.split(',').map(|x| x.parse().unwrap()).collect();
            assert_eq!(t.len(), 4);
            candidates.push(candidate(&base, t[0], t[1], t[2], t[3] as u64));
        }
    } else {
        // Retain only the shortest length for each radix; longer lengths add
        // zero gadget digits, increasing work and key sizes without lowering noise.
        let mut lengths = Vec::new();
        let mut bits = usize::MAX;
        for length in 2..=32 {
            let radix_bits = get_bits_per(&base, length);
            if radix_bits != bits && radix_bits <= 27 {
                lengths.push(length);
            }
            bits = radix_bits;
        }
        for &exp in &lengths {
            if !(6..=16).contains(&exp) {
                continue;
            }
            for &gsw in &lengths {
                if !(4..=29).contains(&gsw) || (gsw - 1) * get_bits_per(&base, gsw) >= 64 {
                    continue;
                }
                for &conv in &[3, 4, 5, 6] {
                    for q2 in 18..=24 {
                        candidates.push(candidate(&base, exp, gsw, conv, q2));
                    }
                }
            }
        }
    }
    let failures = log2_query_failure_bounds(&candidates);
    let mut feasible = Vec::new();
    for (params, failure) in candidates.into_iter().zip(failures) {
        let system_failure = log2_protocol_failure_bound(28, &params, &params, cuckoo.num_tables());
        if system_failure >= -40.0 {
            continue;
        }
        feasible.push((params, failure, system_failure));
    }
    println!(
        "exp,gsw,conv,q2,public_bytes,total_bytes,log2_query_failure,log2_system_failure,mean_ms,samples_ms"
    );
    if !bench {
        for (p, failure, system) in feasible {
            println!(
                "{},{},{},{},{},{},{failure},{system},,",
                p.t_exp_left,
                p.t_gsw,
                p.t_conv,
                p.q2_bits,
                p.setup_bytes(),
                total_network_bytes_with_params(&cuckoo, &p)
            );
        }
        return;
    }
    if feasible.is_empty() {
        eprintln!("No candidate meets the revised conditional model target; no benchmark run");
        return;
    }
    let per_item = base.instances * base.n * base.n;
    let make_poly = |i: usize| {
        let mut poly = vec![0; base.poly_len];
        fastrand::Rng::with_seed(268 + i as u64).fill(&mut poly);
        poly
    };
    eprintln!("Creating one database for {} candidates", feasible.len());
    let db =
        SpiralDb::from_packed_data_iterator(&base, (0..base.num_items() * per_item).map(make_poly));
    let target = base.num_items() * 2 / 3;
    let expected: Vec<u8> = (target * per_item..(target + 1) * per_item)
        .flat_map(make_poly)
        .collect();
    for (p, failure, system) in feasible {
        eprintln!(
            "Measuring ({},{},{},{})",
            p.t_exp_left, p.t_gsw, p.t_conv, p.q2_bits
        );
        let mut client = Client::init(&p);
        let keys = client.generate_keys_from_seed([42; 32]);
        assert_eq!(keys.serialize().len(), p.setup_bytes());
        let query = client.generate_query(target);
        let warm = db.process_query(&p, &keys, &query);
        assert_eq!(&client.decode_response(&warm)[..p.item_size()], expected);
        let mut samples = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let response = db.process_query(&p, &keys, &query);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(
                &client.decode_response(&response)[..p.item_size()],
                expected
            );
        }
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        println!(
            "{},{},{},{},{},{},{failure},{system},{mean},{}",
            p.t_exp_left,
            p.t_gsw,
            p.t_conv,
            p.q2_bits,
            p.setup_bytes(),
            total_network_bytes_with_params(&cuckoo, &p),
            samples
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .join(";")
        );
    }
}
