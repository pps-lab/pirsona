use zk_passkeys::{
    error_estimates::optimize_network_params, keyword_pir::get_cuckoo_params,
    spiral_db_utils::get_spiral_mb_params,
};
fn main() {
    for (size, height) in [
        (1, 19),
        (2, 19),
        (4, 20),
        (8, 21),
        (17, 22),
        (34, 23),
        (67, 24),
        (134, 25),
        (268, 26),
        (536, 27),
        (1000, 28),
    ] {
        let Some(plan) =
            optimize_network_params(get_spiral_mb_params(size), &get_cuckoo_params(height), -40.)
        else {
            eprintln!("No one-attempt candidate meets the conditional model target for size {size} at height {height}");
            continue;
        };
        let p = plan.spiral;
        let name = if size == 1000 {
            "GB_1".to_string()
        } else {
            format!("MB_{size}")
        };
        println!(
            "/// One attempt, {} responses, system log2 failure bound {:.6}, {} bytes.",
            height + plan.cuckoo_tables,
            plan.log2_final_failure_bound,
            plan.expected_network_bytes
        );
        println!(
            "pub const {name}_NETWORK: &str = r#\"{{'n': {}, 'nu_1': {}, 'nu_2': {}, 'p': {}, 'q2_bits': {}, 't_gsw': {}, 't_conv': {}, 't_exp_left': {}, 't_exp_right': {}, 'instances': {}, 'db_item_size': {}, 'version': {}}}\"#;\n",
            p.n,
            p.db_dim_1,
            p.db_dim_2,
            p.pt_modulus,
            p.q2_bits,
            p.t_gsw,
            p.t_conv,
            p.t_exp_left,
            p.t_exp_right,
            p.instances,
            p.db_item_size,
            p.version
        );
    }
}
