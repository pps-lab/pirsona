use spiral_rs::util::params_from_json;
use zk_passkeys::{error_estimates::log2_query_failure_bound,spiral_db_utils::*};
fn main(){
 for (h,j,a,b,t) in [(19,MB_2_NETWORK,8,3,6),(22,MB_17_NETWORK,8,6,6),(23,MB_34_NETWORK,8,6,11),(25,MB_134_NETWORK,8,7,6)] {
  let tree=params_from_json(&j.replace(char::from(39), "\""));
  let mut p=tree.clone();p.db_dim_1=a;p.db_dim_2=b;
  println!("{h} {} {} {}",log2_query_failure_bound(&tree),log2_query_failure_bound(&p), ((h as f64)*log2_query_failure_bound(&tree).exp2()+(t as f64)*log2_query_failure_bound(&p).exp2()).log2());
 }
}
