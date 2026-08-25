//! Prints the tier-split frontier, so the choice benchmarked at each height is
//! auditable rather than asserted.
use zcash_pir::comms::{optimal_split, split_frontier};
use zcash_pir::ypir::DEPLOYED_POLY_LEN;

fn main() {
    for depth in [19usize, 20, 22, 24, 26, 28] {
        let best = optimal_split(depth, DEPLOYED_POLY_LEN);
        println!("\ndepth {depth}  (chosen: {}+{})", best.tier0_layers, best.tier1_layers);
        println!("  t      rows      row B    tier0 B    query B     resp B   steady B");
        for (split, c) in split_frontier(depth, DEPLOYED_POLY_LEN) {
            let mark = if split == best { "*" } else { " " };
            println!(
                "{mark} {:2}  {:>8}  {:>9}  {:>9}  {:>9}  {:>9}  {:>9}",
                split.tier0_layers,
                split.tier1_rows(),
                split.tier1_row_bytes(),
                c.tier0_broadcast,
                c.upload(),
                c.response,
                c.steady_state()
            );
        }
    }
}
