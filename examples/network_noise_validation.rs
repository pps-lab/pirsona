//! Serial response-noise validation for the selected protocol presets.
//! Usage: height tree|kpir|regular268 dense|sparse trials [trial_offset [histogram_csv]].
use spiral_rs::client::Client;
use zk_passkeys::{
    error_estimates::{FAILURE_BOUND_MODEL, log2_query_failure_bound, response_noise_envelope},
    keyword_pir::get_cuckoo_params,
    spiral_db_utils::{SpiralDb, get_spiral_mb_params, items_per_ctxt, protocol_params},
};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let height: usize = args[0].parse().unwrap();
    let role = &args[1];
    let workload = &args[2];
    let trials: usize = args[3].parse().unwrap();
    let offset: usize = args.get(4).map(|s| s.parse().unwrap()).unwrap_or(0);
    assert!(matches!(workload.as_str(), "dense" | "sparse"));
    let histogram_path = args.get(5);
    let (tree, kpir, setup) = protocol_params(height);
    let regular = if role == "regular268" {
        assert_eq!(height, 26);
        Some(get_spiral_mb_params(268))
    } else {
        None
    };
    let setup = regular.as_ref().unwrap_or(setup);
    let params = match role.as_str() {
        "tree" => tree,
        "kpir" => kpir,
        "regular268" => regular.as_ref().unwrap(),
        _ => panic!("invalid role"),
    };
    assert_eq!(params.pt_modulus, 256);
    let polynomials = params.instances * params.n * params.n;
    let mut histogram = histogram_path.map(|_| vec![vec![0_u64; 8001]; polynomials]);
    assert_eq!(params.item_size(), polynomials * params.poly_len);
    let tail = -40.0 - ((height + get_cuckoo_params(height).num_tables()) as f64).log2();
    let envelope = response_noise_envelope(params, tail);
    let estimate = log2_query_failure_bound(params);
    let make_poly = |index: usize| {
        let mut bytes = vec![0; params.poly_len];
        fastrand::Rng::with_seed(268 + index as u64).fill(&mut bytes);
        bytes
    };
    let db = if workload == "dense" {
        SpiralDb::from_packed_data_iterator(
            params,
            (0..params.num_items() * polynomials).map(make_poly),
        )
    } else {
        let mut db = SpiralDb::make_empty(params);
        let per_item = items_per_ctxt(params, 32);
        db.set_hash_at_idx(params, [42; 32], 17 * per_item);
        db.set_hash_at_idx(params, [43; 32], params.num_items() * per_item - 1);
        db
    };
    println!(
        "height,role,workload,trial,nu1,nu2,setup_nu1,setup_nu2,t_exp_left,t_exp_right,t_gsw,t_conv,q2_bits,index,max_noise_q1,envelope_q1,envelope_tail_log2,failure_estimate_log2,inside_envelope,decode_ok,model"
    );
    for trial in offset..offset + trials {
        let index = if workload == "sparse" || trial % 3 == 1 {
            params.num_items() - 1
        } else if trial % 3 == 0 {
            0
        } else {
            fastrand::Rng::with_seed(trial as u64).usize(..params.num_items())
        };
        let expected = if workload == "dense" {
            (index * polynomials..(index + 1) * polynomials)
                .flat_map(make_poly)
                .collect::<Vec<_>>()
        } else {
            let mut bytes = vec![0; params.item_size()];
            let last = bytes.len() - 32;
            bytes[last..].fill(43);
            bytes
        };
        let seed: [u8; 32] = rand::random();
        let mut setup_client = Client::init(setup);
        let keys = setup_client.generate_keys_from_seed(seed);
        let mut client = Client::init(params);
        client.generate_secret_keys_from_seed(seed);
        // The server uses the required expansion prefixes of the shared setup.
        let response = db.process_query(params, &keys, &client.generate_query(index));
        let mut maximum = 0.0_f64;
        let decoded = client.decode_response_with_coefficients(&response, |i, r, q2| {
            let period = (4 * params.pt_modulus) as i64 * q2;
            let delta = r - 4 * q2 * i64::from(expected[i]);
            let centered = (delta + period / 2).rem_euclid(period) - period / 2;
            let absolute_noise = centered.unsigned_abs() as f64 / q2 as f64;
            maximum = maximum.max(absolute_noise);
            if let Some(counts) = &mut histogram {
                counts[i / params.poly_len]
                    [((absolute_noise * 1000.0).floor() as usize).min(8000)] += 1;
            }
        });
        let decode_ok = decoded[..expected.len()] == expected;
        println!(
            "{height},{role},{workload},{trial},{},{},{},{},{},{},{},{},{},{index},{maximum:.9},{envelope:.9},{tail:.9},{estimate:.9},{},{decode_ok},{FAILURE_BOUND_MODEL}",
            params.db_dim_1,
            params.db_dim_2,
            setup.db_dim_1,
            setup.db_dim_2,
            params.t_exp_left,
            params.t_exp_right,
            params.t_gsw,
            params.t_conv,
            params.q2_bits,
            maximum <= envelope
        );
    }
    if let (Some(path), Some(counts)) = (histogram_path, histogram) {
        use std::io::Write;
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        writeln!(out, "entry,lower,upper,count").unwrap();
        for (entry, bins) in counts.into_iter().enumerate() {
            for (index, count) in bins.into_iter().enumerate() {
                let lower = index as f64 / 1000.0;
                let upper = if index == 8000 {
                    f64::INFINITY
                } else {
                    (index + 1) as f64 / 1000.0
                };
                writeln!(out, "{entry},{lower},{upper},{count}").unwrap();
            }
        }
    }
}
