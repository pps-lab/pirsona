use spiral_rs::util::params_from_json;
use zk_passkeys::{
    error_estimates::{log2_protocol_failure_bound, log2_query_failure_bound},
    spiral_db_utils::{MB_4_NETWORK, MB_17_NETWORK},
};
fn main() {
    for (h, json, first, second, count) in [
        (20, MB_4_NETWORK, 8, 4, 6),
        (20, MB_4_NETWORK, 7, 5, 6),
        (20, MB_4_NETWORK, 8, 5, 3),
        (22, MB_17_NETWORK, 8, 6, 6),
    ] {
        let tree = params_from_json(&json.replace('\'', "\""));
        let mut kpir = tree.clone();
        kpir.db_dim_1 = first;
        kpir.db_dim_2 = second;
        let a = log2_query_failure_bound(&tree);
        let b = log2_query_failure_bound(&kpir);
        let system = log2_protocol_failure_bound(h, &tree, &kpir, count);
        println!("{h} tree={a} kpir={b} system={system}");
    }
}
