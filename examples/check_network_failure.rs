use zk_passkeys::{
    error_estimates::{log2_protocol_failure_bound, log2_query_failure_bound},
    keyword_pir::get_cuckoo_params,
    spiral_db_utils::protocol_params,
};
fn main() {
    for height in 19..=28 {
        let (tree, kpir, _) = protocol_params(height);
        let tables = get_cuckoo_params(height).num_tables();
        println!(
            "{height},{tables},{:.6},{:.6}",
            log2_query_failure_bound(tree),
            log2_protocol_failure_bound(height, tree, kpir, tables)
        );
    }
}
