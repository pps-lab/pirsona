//! Diagnose correctness for fixed, highly structured database contents.
//! Runs serially; does not modify presets or the Spiral dependency.
use spiral_rs::client::Client;
use zk_passkeys::spiral_db_utils::{SpiralDb, get_spiral_mb_params, get_spiral_treepir_params};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let size = args.first().map(|s| s.parse().unwrap()).unwrap_or(4);
    let family = args.get(1).map(String::as_str).unwrap_or("old");
    let byte: u8 = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(128);
    let trials = args.get(3).map(|s| s.parse().unwrap()).unwrap_or(3);
    let mut p = if family == "old" {
        get_spiral_mb_params(size)
    } else {
        assert!(family == "network" || family == "rejected");
        if family == "rejected" {
            assert_eq!(size, 1000);
        }
        let height = match size {
            2 => 19,
            4 => 20,
            8 => 21,
            17 => 22,
            34 => 23,
            67 => 24,
            134 => 25,
            268 => 26,
            536 => 27,
            1000 => 28,
            _ => panic!("unsupported network size {size}"),
        };
        get_spiral_treepir_params(height)
    };
    if family == "rejected" {
        p.t_exp_left = 9;
        p.t_exp_right = 9;
        p.t_gsw = 12;
        p.t_conv = 3;
        p.q2_bits = 22;
    }
    eprintln!("Creating size {size}, {family}, byte {byte}");
    let polys = p.instances * p.n * p.n;
    let db = SpiralDb::from_packed_data_iterator(
        &p,
        (0..p.num_items() * polys).map(|_| vec![byte; p.poly_len]),
    );
    for trial in 0..trials {
        let mut client = Client::init(&p);
        let keys = client.generate_keys();
        let query = client.generate_query(p.num_items() - 1);
        let response = db.process_query(&p, &keys, &query);
        let q1 = (4 * p.pt_modulus) as i64;
        let mut maximum = 0_f64;
        let mut square = 0_f64;
        let mut count = 0;
        let decoded = client.decode_response_with_coefficients(&response, |_, r, q2| {
            let period = q1 * q2;
            let error = (r - 4 * q2 * i64::from(byte) + period / 2).rem_euclid(period) - period / 2;
            let error = error as f64 / q2 as f64;
            maximum = maximum.max(error.abs());
            square += error * error;
            count += 1;
        });
        let wrong = decoded
            .iter()
            .take(p.item_size())
            .filter(|&&x| x != byte)
            .count();
        println!(
            "{size},{family},{byte},{trial},{maximum},{},{wrong}",
            (square / count as f64).sqrt()
        );
    }
}
