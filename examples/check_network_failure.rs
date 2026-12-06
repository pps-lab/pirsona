
use spiral_rs::util::params_from_json;
use zk_passkeys::{error_estimates::log2_query_failure_bound, keyword_pir::get_cuckoo_params, spiral_db_utils::*};
fn main() {
 for (h,json) in [(19,MB_2_NETWORK),(20,MB_4_NETWORK),(21,MB_8_NETWORK),(22,MB_17_NETWORK),(23,MB_34_NETWORK),(24,MB_67_NETWORK),(25,MB_134_NETWORK),(26,MB_268_NETWORK),(27,MB_536_NETWORK),(28,GB_1_NETWORK)] {
  let params=params_from_json(&json.replace(char::from(39), "\""));
  let tables=get_cuckoo_params(h).num_tables();
  let single=log2_query_failure_bound(&params);
  println!("{h},{tables},{single:.6},{:.6}",single+((h+tables) as f64).log2());
 }
}
