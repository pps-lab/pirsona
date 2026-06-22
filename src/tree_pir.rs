//! This module adds the client and server-side coloring algorithms presented in TreePIR
//!  (see https://ieeexplore.ieee.org/document/11023294, https://github.com/newPIR/TreePIR)

type Color = u8;
pub struct SubDbIdx {
    color: Color,
    idx: usize
}

#[derive(Clone, Copy, Debug)]
struct NumColor {
    color: Color,
    num_left: usize
}
type ColorSequence = Vec<NumColor>; // Color, number left
pub type TreeColoring = Vec<SubDbIdx>; // Since the root has no color, this starts at the left child of the root

//-------------------------------
//------- Util Functions --------
//-------------------------------

fn get_color_seq(height: u8) -> ColorSequence{
    let u_height= height as usize;
    let num_nodes: usize = (1 << (u_height + 1)) - 2;
    let color_small_num = num_nodes/u_height;
    let num_nodes_large_color = num_nodes - color_small_num * u_height;

    let mut seq: ColorSequence = Vec::with_capacity(u_height);
    for i in 0..u_height - num_nodes_large_color {
        seq.push(NumColor { color: i as u8, num_left: color_small_num });
    }

    for i in u_height - num_nodes_large_color..u_height {
        seq.push(NumColor { color:i as u8, num_left: color_small_num + 1});
    }

    seq
}

//-------------------------------
//------- Feasible Split --------
//-------------------------------

fn feasible_split() {
    todo!()
}

//------------------------------------------------
//------- Server-side coloring algorithms --------
//------------------------------------------------

pub mod server {
    use crate::tree_pir::TreeColoring;

    fn color_splitting_recursive (root: usize, height: u8, coloring: TreeColoring) {
        todo!()
    }

    pub fn get_coloring(height: u8) -> TreeColoring {
        todo!()
    }
}

//------------------------------------------------
//------- Client-side coloring algorithms --------
//------------------------------------------------

pub mod client {
    fn update_count() {
        todo!()
    }

    pub fn get_sub_indices() {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use super::*;
    //-------------------------------------------------------
    //------- Utilities for testing and verification --------
    //-------------------------------------------------------

    fn is_feasible(seq: &ColorSequence) -> bool {
        let mut sorted_seq: ColorSequence = seq.clone();
        sorted_seq.sort_by(|a, b| a.num_left.cmp(&b.num_left));
        
        let mut sum = 0;
        for i in 0..sorted_seq.len() {
            sum += sorted_seq[i].num_left;
            if sum < (2 << (i+1)) - 2 { return false; }
        }

        if sum != (2 << sorted_seq.len()) - 2 {return false; }

        return true;
    }

    fn is_balanced_seq (seq: ColorSequence) -> bool {
        let max = seq.iter().fold(0, |acc, a| usize::max(acc, a.num_left));
        let min = seq.iter().fold(usize::max_value(), |acc, a| usize::min(acc, a.num_left));

        seq.len() > 0 && max - min <= 1 
    }

    fn is_balanced_coloring (coloring: TreeColoring) -> bool {
        let mut num_per_color: HashMap<Color, usize> = HashMap::new();

        for sub_idx in coloring {
            num_per_color.entry(sub_idx.color).and_modify(|acc| *acc+=1).or_insert(1);
        }


        let seq: ColorSequence = num_per_color.iter().map(|(c, n)| NumColor {color: *c, num_left: *n}).collect();
        is_balanced_seq(seq)
    }


    fn is_ancestral(coloring: TreeColoring) -> bool {
        todo!()
    }

    //--------------------------------------------------
    //------- The actual tests and verification --------
    //--------------------------------------------------
    #[test]
    fn test_get_coloring() {
        for h in 1..10 {
            let coloring = get_color_seq(h);

            assert!(is_feasible(&coloring));
            assert!(is_balanced_seq(coloring));
        }
    }

    #[test]
    fn test_server_side_coloring() {
        todo!()
    }

    #[test]
    fn test_client_side_coloring_small_db() {

    }

    #[test]
    fn test_colorings_agree() {

    }
}

