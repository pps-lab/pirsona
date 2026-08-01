//! This module contains the client and server-side coloring algorithms presented in TreePIR
//!  (see https://ieeexplore.ieee.org/document/11023294, https://github.com/newPIR/TreePIR)
use crate::tree_indexing::*;

type Color = usize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubDbIdx {
    pub color: Color,
    pub idx: usize
}

#[derive(Clone, Copy, Debug)]
struct NumColor {
    num_left: usize,
    color: Color
}
type ColorSequence = Vec<NumColor>;     // Color, number left
pub type TreeColoring = Vec<SubDbIdx>;  // Since the root has no color, this starts at the left child of the root
pub type ColorIndices = Vec<usize>; // Indices for each color

//-------------------------------
//------- Util Functions --------
//-------------------------------

/// Returns a balanced, feasible, and sorted ColorSequence for a tree with the given height, which uses the colors 0 to height-1
fn get_color_seq(height: usize) -> ColorSequence{
    let num_nodes: usize = (1 << (height + 1)) - 2;
    let color_small_num = num_nodes/height;
    let num_nodes_large_color = num_nodes - color_small_num * height;

    let mut seq: ColorSequence = Vec::with_capacity(height);
    for i in 0..height - num_nodes_large_color {
        seq.push(NumColor { color: i, num_left: color_small_num });
    }

    for i in height - num_nodes_large_color..height {
        seq.push(NumColor { color: i , num_left: color_small_num + 1});
    }

    seq
}

//-------------------------------
//------- Feasible Split --------
//-------------------------------

/// This algorithm splits a (sorted) h-feasible sequence into two (sorted) (h−1)-feasible ones,
///  which will be used for coloring the subtrees (h ≥ 2). This "consumes" two colors.
/// Same algorithm as the paper and TreePIR's implementation
fn feasible_split(seq: ColorSequence) -> (ColorSequence, ColorSequence){
    if seq.len() <= 1 {panic!("Input to feasible_split has length {}, which is too small", seq.len());}

    let mut left_seq: ColorSequence = Vec::with_capacity(seq.len() - 1);
    let mut right_seq: ColorSequence = Vec::with_capacity(seq.len() - 1);

    // First 1 or 2 colors are assigned manually
    let (assigned, mut left_sum, mut right_sum) = if seq[0].num_left == 2 { // None of the first color will be left
        let round_down = seq[1].num_left >> 1;
        let round_up = round_down + (seq[1].num_left % 2);

        left_seq.push(NumColor { num_left: round_down, color: seq[1].color});
        right_seq.push(NumColor { num_left: round_up, color: seq[1].color});

        (1, round_down, round_up)
    } else {
        // We use up one of the first color and one of the second color
        let left_first = seq[1].num_left - 1;
        let right_first = seq[0].num_left - 1;
        left_seq.push(NumColor { num_left: left_first, color: seq[1].color});
        right_seq.push(NumColor { num_left: right_first, color: seq[0].color});

        if seq.len() == 2 {
            (1, left_first, right_first)
        } else {
            let second_entry_total = seq[2].num_left + seq[0].num_left - seq[1].num_left;
            let round_down = second_entry_total >> 1;
            let round_up = round_down + (second_entry_total % 2);
            
            let left_second = round_up;
            let right_second = seq[1].num_left - seq[0].num_left + round_down;

            left_seq.push(NumColor { num_left:left_second, color: seq[2].color});
            right_seq.push(NumColor { num_left: right_second, color: seq[2].color});

            (2, left_first + left_second, right_first + right_second)
        }
    };

    // Assigns the remaining colors in the sequence
    for i in assigned+1 .. seq.len() {
        let round_down = seq[i].num_left >> 1;
        let round_up = round_down + (seq[i].num_left % 2);

        if left_sum < right_sum {
            left_seq.push(NumColor {num_left: round_up, color: seq[i].color} );
            right_seq.push(NumColor { num_left: round_down, color: seq[i].color});
        } else {
            left_seq.push(NumColor { num_left: round_down, color: seq[i].color});
            right_seq.push(NumColor { num_left: round_up, color: seq[i].color});
        }

        // Updates sums
        left_sum += left_seq.last().unwrap().num_left;
        right_sum += right_seq.last().unwrap().num_left;
    }

    // Sorts the color sequences
    left_seq.sort_by(|a, b| a.num_left.cmp(&b.num_left));
    right_seq.sort_by(|a, b| a.num_left.cmp(&b.num_left));

    (left_seq, right_seq)
}

//------------------------------------------------
//------- Server-side coloring algorithms --------
//------------------------------------------------

pub mod server_coloring {
    use crate::tree_pir::{ColorSequence, SubDbIdx, TreeColoring, feasible_split, get_color_seq, swapped_idx, ColorIndices};

    /// Uses original feasible_split function
    fn color_splitting_recursive (root_node_idx: usize, height: usize, color_seq: ColorSequence,
        color_indices: &mut ColorIndices, tree_coloring: &mut TreeColoring) { //color_indices stores the sub-database indices so far for each color.
        if height <= 0 {return;}

        let left_child = root_node_idx << 1;
        let right_child = left_child + 1;

        // Finds the desired colors for children 
        let left_color = color_seq[0].color;
        let right_color = if color_seq[0].num_left == 2 {color_seq[0].color} else {color_seq[1].color};

        if height == 1 { // This is the final level coloring 
            tree_coloring[swapped_idx(left_child)-2] = SubDbIdx { color: left_color, idx: color_indices[left_color]};
            color_indices[left_color] += 1;
            
            tree_coloring[swapped_idx(right_child)-2] = SubDbIdx { color: right_color, idx: color_indices[right_color]};
            color_indices[right_color] += 1;
        } else {
            let (left_seq, right_seq) = feasible_split(color_seq);
            color_splitting_recursive(left_child, height-1, left_seq, color_indices, tree_coloring);

            tree_coloring[swapped_idx(left_child)-2] = SubDbIdx { color: left_color, idx: color_indices[left_color]};
            color_indices[left_color] += 1;
            
            tree_coloring[swapped_idx(right_child)-2] = SubDbIdx { color: right_color, idx: color_indices[right_color]};
            color_indices[right_color] += 1;

            color_splitting_recursive(right_child, height-1, right_seq, color_indices, tree_coloring);
        }
    }

    pub fn get_tree_coloring(height: usize) -> TreeColoring {
        let color_seq = get_color_seq(height);

        let len = (1 << (height + 1)) - 2;
        let mut tree_coloring: TreeColoring = vec![SubDbIdx {color: 0, idx: 0}; len];
        let mut color_indices = vec![0; color_seq.len()];

        color_splitting_recursive(1, height, color_seq, &mut color_indices, &mut tree_coloring);
        tree_coloring
    }
}

//------------------------------------------------
//------- Client-side coloring algorithms --------
//------------------------------------------------

pub mod client_coloring {
    use crate::tree_pir::{ColorIndices, SubDbIdx, feasible_split, get_color_seq};
    /// Returns a vector of the sub-database indices the client should query, in the
    ///  order of the Merkle path (starting at the root, going to the leaf)
    pub fn get_sub_indices(height: usize, leaf_idx: usize) -> Vec<SubDbIdx> {
        let mut color_seq = get_color_seq(height);
        
        let mut count: ColorIndices = vec![0; height];
        let mut result = Vec::with_capacity(height);

        // Will give us "directions" for which directions to take to get to the leaf represented by node_idx;
        let mut remaining_path = leaf_idx.reverse_bits() >> (usize::BITS - (height as u32));

        for _ in 0..height-1 {
            // Finds the desired colors for children 
            let left_color = color_seq[0].color;
            let right_color = if color_seq[0].num_left == 2 {color_seq[0].color} else {color_seq[1].color};

            let (left_seq, right_seq) = feasible_split(color_seq);

            let node_color;
            if remaining_path % 2 == 0 { // We go left in the tree
                color_seq = left_seq;
                node_color = left_color;
            } else { // We go right in the tree
                for c in left_seq {
                    count[c.color] += c.num_left;
                }
                count[left_color] += 1;
                color_seq = right_seq;
                node_color = right_color;
            }

            result.push(SubDbIdx { color: node_color, idx: count[node_color]});
            remaining_path = remaining_path >> 1;
        }

        // For the last node, we can't call feasible_split
        // Finds the desired colors for children 
        let last_color = color_seq[0].color;

        if remaining_path % 2 == 0 {
            result.push(SubDbIdx { color: last_color, idx: count[last_color]});
        } else {
            result.push(SubDbIdx { color: last_color, idx: count[last_color] + 1});
        }

        result
    }
}

pub mod database {
    use crate::merkle_tree::MerkleTree;
    use super::*;
    use spiral_rs::{params::Params, aligned_memory::AlignedMemory64};

    struct TreePirDatabase {
        tree: MerkleTree,
        tree_coloring: TreeColoring,

        // Spiral Parameters
        spiral_params: Params,
        sub_databases: Vec<AlignedMemory64> // First index is the color of the sub-database, second index is sub-database index
    }

    impl TreePirDatabase {
        /// Initializes an empty database with capacity for up to 2^15 users. 
        /// Below 2^15 users simply sending the entire Merkle tree to every user has smaller communication
        ///     costs than our protocol, so we ignore that use case 
        pub fn new() -> Self {
            todo!()
        }

        pub fn from_creds() -> Self {
            
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use crate::tree_pir::server_coloring::get_tree_coloring;
    use crate::tree_pir::client_coloring::get_sub_indices;
    use super::*;
    use pprof::ProfilerGuard;
    use std::fs::File;
    use rand::{self, RngExt};
    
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

    fn is_balanced_seq (seq: &ColorSequence) -> bool {
        let max = seq.iter().fold(0, |acc, a| usize::max(acc, a.num_left));
        let min = seq.iter().fold(usize::max_value(), |acc, a| usize::min(acc, a.num_left));

        seq.len() > 0 && max - min <= 1 
    }

    fn is_balanced_coloring (coloring: &TreeColoring) -> bool {
        let mut num_per_color: HashMap<Color, usize> = HashMap::new();

        for sub_idx in coloring {
            num_per_color.entry(sub_idx.color).and_modify(|acc| *acc+=1).or_insert(1);
        }

        let seq: ColorSequence = num_per_color.iter().map(|(c, n)| NumColor {color: *c, num_left: *n}).collect();
        is_balanced_seq(&seq)
    }


    fn is_ancestral_recursive(node_idx: usize, path_colors: Vec<bool>, coloring: &TreeColoring) -> bool {
        let node_level = usize::BITS - 1 - node_idx.leading_zeros();
        if  (1 << (node_level + 1)) - 2 == path_colors.len() {return true;}// This is a leaf node
        
        let left_child = node_idx << 1;
        let left_color = coloring[swapped_idx(left_child) - 2].color;
        let right_child = left_child + 1;
        let right_color = coloring[swapped_idx(right_child) - 2].color;

        if path_colors[left_color] {return false;} // Color was already used, so this isn't ancestral
        if path_colors[right_color] {return false;} // Color was already used, so this isn't ancestral
        
        let mut left_child_coloring = path_colors.clone();
        left_child_coloring[left_color] = true;
        if !is_ancestral_recursive(left_child, left_child_coloring, &coloring) {return false;}

        let mut right_child_coloring = path_colors.clone();
        right_child_coloring[right_color] = true;
        if !is_ancestral_recursive(right_child, right_child_coloring, &coloring) {return false;}

        true
    }

    // Checks if a given coloring is an ancestral coloring of the swapped merkle tree. Assumes colors are 0 .. height
    fn is_ancestral(coloring: &TreeColoring) -> bool {
        let path_colors = vec![false; coloring.len()];

        is_ancestral_recursive(1, path_colors, coloring)
    }

    // Returns the node indices of the items along the Merkle path (not including the root)
    fn merkle_path(height: usize, leaf_idx: usize) -> Vec<usize> {
        let mut node_idx = node_idx(leaf_idx, height);
        let mut result = Vec::with_capacity(height);
        
        for _ in 0..height {
            result.push(swapped_idx(node_idx));
            node_idx = node_idx >> 1;
        }

        result.reverse();
        result
    }

    //--------------------------------------------------
    //------- The actual tests and verification --------
    //--------------------------------------------------
    
    #[test]
    fn test_get_coloring() {
        for h in 1..10 {
            let coloring = get_color_seq(h);

            assert!(is_feasible(&coloring));
            assert!(is_balanced_seq(&coloring));
        }
    }

    #[test]
    fn test_server_side_coloring() {
        for h in 1 .. 18 {
            let tree_coloring = get_tree_coloring(h);

            assert!(is_ancestral(&tree_coloring)); //Note: this function is slow on larger inputs
            assert!(is_balanced_coloring(&tree_coloring));
        }
    }

    #[test]
    fn test_client_coloring_agrees() {
        let mut rng = rand::rng();

        for height in 1 .. 20 {
            let max_leaf_idx = 1 << height;
            let tree_coloring = get_tree_coloring(height);

            for _ in 0 .. 100  { // Performs 100 trials per database size
                let leaf_idx = rng.random_range(0..max_leaf_idx);
                let client_coloring = get_sub_indices(height, leaf_idx);
                let client_path_indices = merkle_path(height, leaf_idx);

                // Checks the sub-database indices generated are the same
                for i in 0 .. height {
                    assert_eq!(tree_coloring[client_path_indices[i] - 2], client_coloring[i]);
                }
            }
        }
    }

    //------------------------------------------
    //------- Profiling and Flamegraphs --------
    //------------------------------------------

    #[test]
    fn profile_server_side_coloring() {
        // Starts profiler
        let guard = ProfilerGuard::new(1000).expect("Fatal: OS blocked the profiler!");
        
        for _ in 1 .. 100 {
            let _ = get_tree_coloring(std::hint::black_box(20));
        }

        println!("Building report...");
        if let Ok(report) = guard.report().build() {
            let file = File::create("treepir_server_coloring.svg").unwrap();
            report.flamegraph(file).unwrap();
            println!("Success!");
        } else {
            println!("Error: Profiler ran, but failed to build the report.");
        }
    }

    #[test]
    fn profile_client_side_coloring () {
        // Starts profiler
        let guard = ProfilerGuard::new(1000).expect("Fatal: OS blocked the profiler!");
        
        let height = 20;
        for _ in 1 .. 10000 {
            let _ = get_sub_indices(std::hint::black_box(height), (1 << height) - 1 );
        }

        println!("Building report...");
        if let Ok(report) = guard.report().build() {
            let file = File::create("treepir_server_coloring.svg").unwrap();
            report.flamegraph(file).unwrap();
            println!("Success!");
        } else {
            println!("Error: Profiler ran, but failed to build the report.");
        }
    }
}