use spiral_rs::{client::Client, util::params_from_json};
use std::time::Instant;
use zk_passkeys::{error_estimates::log2_query_failure_bound, spiral_db_utils::*};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let size: usize = args[1].parse().unwrap();
    let mode = &args[2];
    let network = match size {
        1 => MB_1_NETWORK,
        2 => MB_2_NETWORK,
        4 => MB_4_NETWORK,
        8 => MB_8_NETWORK,
        17 => MB_17_NETWORK,
        34 => MB_34_NETWORK,
        67 => MB_67_NETWORK,
        134 => MB_134_NETWORK,
        268 => MB_268_NETWORK,
        536 => MB_536_NETWORK,
        1000 => GB_1_NETWORK,
        _ => panic!("size"),
    };
    let mut params = if mode == "old" {
        get_spiral_mb_params(size)
    } else {
        params_from_json(&network.replace('\'', "\""))
    };
    if mode == "previous" {
        match size {
            268 => {
                params.t_conv = 3;
                params.q2_bits = 19;
            }
            1000 => {
                params.t_conv = 4;
            }
            _ => panic!("previous preset benchmark supports 268 and 1000 MB"),
        }
    }
    if mode == "fast" {
        params = get_spiral_mb_params(size);
        params.version = 1;
        params.t_exp_left = 16;
        params.t_exp_right = 16;
        params.t_conv = 4;
    }
    if mode == "compatible" {
        params.version = 0;
    }
    if mode == "candidate" {
        let first: usize = args[3].parse().unwrap();
        let height: usize = args[4].parse().unwrap();
        let plan = zk_passkeys::error_estimates::optimize_network_params_for_dimension(
            get_spiral_mb_params(size), &zk_passkeys::keyword_pir::get_cuckoo_params(height), -40., Some(first)
        ).expect("candidate");
        params = plan.spiral;
    }
    let mut client = Client::init(&params);
    let mut keys = client.generate_keys();
    if mode == "compatible" {
        assert_eq!(params.t_exp_left, params.t_exp_right);
        keys.v_expansion_right = None;
    }
    let setup_bytes = keys.serialize().len();
    let count = params.num_items();
    let target = args.get(3).map(|index| index.parse().unwrap()).unwrap_or(count * 2 / 3);
    assert!(target < count);
    let polys_per_item = params.instances * params.n * params.n;
    let bytes_per_poly = params.item_size() / polys_per_item;
    let mut rng = fastrand::Rng::with_seed(268);
    let mut expected = Vec::new();
    let polys = (0..count * polys_per_item).map(|i| {
        let mut poly = vec![0; bytes_per_poly];
        rng.fill(&mut poly);
        if i / polys_per_item == target {
            expected.extend_from_slice(&poly);
        }
        poly
    });
    let db = SpiralDb::from_packed_data_iterator(&params, polys);
    let query = client.generate_query(target);
    let response = db.process_query(&params, &keys, &query);
    assert_eq!(
        &client.decode_response(&response)[..params.item_size()],
        expected
    );
    let mut times = Vec::new();
    for _ in 0..10 {
        let start = Instant::now();
        let response = db.process_query(&params, &keys, &query);
        times.push(start.elapsed().as_secs_f64() * 1000.);
        std::hint::black_box(response);
    }
    println!(
        "{size},{mode},{setup_bytes},{},{},{},{}",
        log2_query_failure_bound(&params),
        times.iter().sum::<f64>() / 10.,
        format!("{}_{}_{}_{}_{}_{}_{}", params.db_dim_1, params.db_dim_2, params.t_exp_left, params.t_exp_right, params.t_gsw, params.t_conv, params.q2_bits),
        times
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(";")
    );
}
