//! Enumerate shared-key layouts for the current network presets.
use spiral_rs::util::params_from_json;
use zk_passkeys::{
    error_estimates::{log2_query_failure_bound, total_network_bytes_with_params},
    keyword_pir::get_cuckoo_params,
    spiral_db_utils::*,
};

fn main() {
    let presets = [
        (19, MB_2_NETWORK),
        (20, MB_4_NETWORK),
        (21, MB_8_NETWORK),
        (22, MB_17_NETWORK),
        (23, MB_34_NETWORK),
        (24, MB_67_NETWORK),
        (25, MB_134_NETWORK),
        (26, MB_268_NETWORK),
        (27, MB_536_NETWORK),
        (28, GB_1_NETWORK),
    ];
    println!("height,dim1,dim2,tables,buckets,setup_bytes,total_bytes,baseline_bytes,log2_failure");
    for (height, json) in presets {
        let tree = params_from_json(&json.replace(char::from(39), "\""));
        let base = get_cuckoo_params(height);
        let baseline = total_network_bytes_with_params(&base, &tree);
        let base_buckets = base.num_tables() * base.table_size();
        let buckets_per_item = tree.item_size() * 8 / base.bits_per_bucket();
        let original_dimensions = tree.db_dim_1 + tree.db_dim_2;
        for dimensions in original_dimensions.saturating_sub(2)..=original_dimensions + 2 {
            for first in 1..=dimensions.min(tree.poly_len_log2 - 1) {
                let mut candidate = tree.clone();
                candidate.db_dim_1 = first;
                candidate.db_dim_2 = dimensions - first;
                let half_slots = 1usize << (candidate.g() - 1);
                if candidate.g() > candidate.poly_len_log2
                    || candidate
                        .num_expanded()
                        .max(candidate.t_gsw * candidate.db_dim_2)
                        > half_slots
                {
                    continue;
                }
                let buckets = candidate.num_items() * buckets_per_item;
                let tables = base_buckets.div_ceil(buckets);
                let layout = get_cuckoo_params(height).with_table_layout(buckets, tables);
                let capacity = buckets * tables * layout.bucket_size();
                if capacity <= (1usize << height) || capacity >= (2usize << height) {
                    continue;
                }
                let (large, small) = if candidate.num_items() > tree.num_items() {
                    (&candidate, &tree)
                } else {
                    (&tree, &candidate)
                };
                if large.g() < small.g() || large.stop_round() < small.stop_round() {
                    continue;
                }
                let failure = ((height as f64) * log2_query_failure_bound(&tree).exp2()
                    + (tables as f64) * log2_query_failure_bound(&candidate).exp2())
                .log2();
                let total = total_network_bytes_with_params(&layout, &tree) + large.setup_bytes()
                    - tree.setup_bytes();
                if failure < -40.0 && total * 10 <= baseline * 11 {
                    println!(
                        "{height},{first},{},{tables},{buckets},{},{total},{baseline},{failure:.6}",
                        candidate.db_dim_2,
                        large.setup_bytes()
                    );
                }
            }
        }
    }
}
