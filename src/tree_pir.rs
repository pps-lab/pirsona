//! This module contains the client and server-side coloring algorithms presented in TreePIR
//!  (see https://ieeexplore.ieee.org/document/11023294, https://github.com/newPIR/TreePIR)
use crate::tree_indexing::*;

type Color = usize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubDbIdx {
    pub color: Color,
    pub idx: usize,
}

#[derive(Clone, Copy, Debug)]
struct NumColor {
    num_left: usize,
    color: Color,
}
type ColorSequence = Vec<NumColor>; // Color, number left
pub type TreeColoring = Vec<SubDbIdx>; // Since the root has no color, this starts at the left child of the root
pub type ColorIndices = Vec<usize>; // Indices for each color

//-------------------------------
//------- Util Functions --------
//-------------------------------

/// Returns a balanced, feasible, and sorted ColorSequence for a tree with the given height, which uses the colors 0 to height-1
fn get_color_seq(height: usize) -> ColorSequence {
    let num_nodes: usize = (1 << (height + 1)) - 2;
    let color_small_num = num_nodes / height;
    let num_nodes_large_color = num_nodes - color_small_num * height;

    let mut seq: ColorSequence = Vec::with_capacity(height);
    for i in 0..height - num_nodes_large_color {
        seq.push(NumColor {
            color: i,
            num_left: color_small_num,
        });
    }

    for i in height - num_nodes_large_color..height {
        seq.push(NumColor {
            color: i,
            num_left: color_small_num + 1,
        });
    }

    seq
}

//-------------------------------
//------- Feasible Split --------
//-------------------------------

/// This algorithm splits a (sorted) h-feasible sequence into two (sorted) (h−1)-feasible ones,
///  which will be used for coloring the subtrees (h ≥ 2). This "consumes" two colors.
/// Same algorithm as the paper and TreePIR's implementation
fn feasible_split(seq: ColorSequence) -> (ColorSequence, ColorSequence) {
    if seq.len() <= 1 {
        panic!(
            "Input to feasible_split has length {}, which is too small",
            seq.len()
        );
    }

    let mut left_seq: ColorSequence = Vec::with_capacity(seq.len() - 1);
    let mut right_seq: ColorSequence = Vec::with_capacity(seq.len() - 1);

    // First 1 or 2 colors are assigned manually
    let (assigned, mut left_sum, mut right_sum) = if seq[0].num_left == 2 {
        // None of the first color will be left
        let round_down = seq[1].num_left >> 1;
        let round_up = round_down + (seq[1].num_left % 2);

        left_seq.push(NumColor {
            num_left: round_down,
            color: seq[1].color,
        });
        right_seq.push(NumColor {
            num_left: round_up,
            color: seq[1].color,
        });

        (1, round_down, round_up)
    } else {
        // We use up one of the first color and one of the second color
        let left_first = seq[1].num_left - 1;
        let right_first = seq[0].num_left - 1;
        left_seq.push(NumColor {
            num_left: left_first,
            color: seq[1].color,
        });
        right_seq.push(NumColor {
            num_left: right_first,
            color: seq[0].color,
        });

        if seq.len() == 2 {
            (1, left_first, right_first)
        } else {
            let second_entry_total = seq[2].num_left + seq[0].num_left - seq[1].num_left;
            let round_down = second_entry_total >> 1;
            let round_up = round_down + (second_entry_total % 2);

            let left_second = round_up;
            let right_second = seq[1].num_left - seq[0].num_left + round_down;

            left_seq.push(NumColor {
                num_left: left_second,
                color: seq[2].color,
            });
            right_seq.push(NumColor {
                num_left: right_second,
                color: seq[2].color,
            });

            (2, left_first + left_second, right_first + right_second)
        }
    };

    // Assigns the remaining colors in the sequence
    for i in assigned + 1..seq.len() {
        let round_down = seq[i].num_left >> 1;
        let round_up = round_down + (seq[i].num_left % 2);

        if left_sum < right_sum {
            left_seq.push(NumColor {
                num_left: round_up,
                color: seq[i].color,
            });
            right_seq.push(NumColor {
                num_left: round_down,
                color: seq[i].color,
            });
        } else {
            left_seq.push(NumColor {
                num_left: round_down,
                color: seq[i].color,
            });
            right_seq.push(NumColor {
                num_left: round_up,
                color: seq[i].color,
            });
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
    use crate::tree_pir::{
        ColorIndices, ColorSequence, SubDbIdx, TreeColoring, feasible_split, get_color_seq,
        swapped_idx,
    };

    /// Uses original feasible_split function
    fn color_splitting_recursive(
        root_node_idx: usize,
        height: usize,
        color_seq: ColorSequence,
        color_indices: &mut ColorIndices,
        tree_coloring: &mut TreeColoring,
    ) {
        //color_indices stores the sub-database indices so far for each color.
        if height <= 0 {
            return;
        }

        let left_child = root_node_idx << 1;
        let right_child = left_child + 1;

        // Finds the desired colors for children
        let left_color = color_seq[0].color;
        let right_color = if color_seq[0].num_left == 2 {
            color_seq[0].color
        } else {
            color_seq[1].color
        };

        if height == 1 {
            // This is the final level coloring
            tree_coloring[swapped_idx(left_child) - 2] = SubDbIdx {
                color: left_color,
                idx: color_indices[left_color],
            };
            color_indices[left_color] += 1;

            tree_coloring[swapped_idx(right_child) - 2] = SubDbIdx {
                color: right_color,
                idx: color_indices[right_color],
            };
            color_indices[right_color] += 1;
        } else {
            let (left_seq, right_seq) = feasible_split(color_seq);
            color_splitting_recursive(
                left_child,
                height - 1,
                left_seq,
                color_indices,
                tree_coloring,
            );

            tree_coloring[swapped_idx(left_child) - 2] = SubDbIdx {
                color: left_color,
                idx: color_indices[left_color],
            };
            color_indices[left_color] += 1;

            tree_coloring[swapped_idx(right_child) - 2] = SubDbIdx {
                color: right_color,
                idx: color_indices[right_color],
            };
            color_indices[right_color] += 1;

            color_splitting_recursive(
                right_child,
                height - 1,
                right_seq,
                color_indices,
                tree_coloring,
            );
        }
    }

    pub fn get_tree_coloring(height: usize) -> TreeColoring {
        let color_seq = get_color_seq(height);

        let len = (1 << (height + 1)) - 2;
        let mut tree_coloring: TreeColoring = vec![SubDbIdx { color: 0, idx: 0 }; len];
        let mut color_indices = vec![0; color_seq.len()];

        color_splitting_recursive(1, height, color_seq, &mut color_indices, &mut tree_coloring);
        tree_coloring
    }

    #[cfg(test)]
    mod tests {
        use super::{super::*, *};
        use crate::profile_func;
        use pprof::ProfilerGuard;
        use std::collections::HashMap;
        use std::fs::File;

        fn is_feasible(seq: &ColorSequence) -> bool {
            let mut sorted_seq: ColorSequence = seq.clone();
            sorted_seq.sort_by(|a, b| a.num_left.cmp(&b.num_left));

            let mut sum = 0;
            for i in 0..sorted_seq.len() {
                sum += sorted_seq[i].num_left;
                if sum < (2 << (i + 1)) - 2 {
                    return false;
                }
            }

            if sum != (2 << sorted_seq.len()) - 2 {
                return false;
            }

            return true;
        }

        fn is_balanced_seq(seq: &ColorSequence) -> bool {
            let max = seq.iter().fold(0, |acc, a| usize::max(acc, a.num_left));
            let min = seq
                .iter()
                .fold(usize::max_value(), |acc, a| usize::min(acc, a.num_left));

            seq.len() > 0 && max - min <= 1
        }

        fn is_balanced_coloring(coloring: &TreeColoring) -> bool {
            let mut num_per_color: HashMap<Color, usize> = HashMap::new();

            for sub_idx in coloring {
                num_per_color
                    .entry(sub_idx.color)
                    .and_modify(|acc| *acc += 1)
                    .or_insert(1);
            }

            let seq: ColorSequence = num_per_color
                .iter()
                .map(|(c, n)| NumColor {
                    color: *c,
                    num_left: *n,
                })
                .collect();
            is_balanced_seq(&seq)
        }

        fn is_ancestral_recursive(
            node_idx: usize,
            path_colors: Vec<bool>,
            coloring: &TreeColoring,
        ) -> bool {
            let node_level = usize::BITS - 1 - node_idx.leading_zeros();
            if (1 << (node_level + 1)) - 2 == path_colors.len() {
                return true;
            } // This is a leaf node

            let left_child = node_idx << 1;
            let left_color = coloring[swapped_idx(left_child) - 2].color;
            let right_child = left_child + 1;
            let right_color = coloring[swapped_idx(right_child) - 2].color;

            if path_colors[left_color] {
                return false;
            } // Color was already used, so this isn't ancestral
            if path_colors[right_color] {
                return false;
            } // Color was already used, so this isn't ancestral

            let mut left_child_coloring = path_colors.clone();
            left_child_coloring[left_color] = true;
            if !is_ancestral_recursive(left_child, left_child_coloring, &coloring) {
                return false;
            }

            let mut right_child_coloring = path_colors.clone();
            right_child_coloring[right_color] = true;
            if !is_ancestral_recursive(right_child, right_child_coloring, &coloring) {
                return false;
            }

            true
        }

        // Checks if a given coloring is an ancestral coloring of the swapped merkle tree. Assumes colors are 0 .. height
        fn is_ancestral(coloring: &TreeColoring) -> bool {
            let path_colors = vec![false; coloring.len()];

            is_ancestral_recursive(1, path_colors, coloring)
        }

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
            for h in 1..18 {
                let tree_coloring = get_tree_coloring(h);

                assert!(is_ancestral(&tree_coloring)); //Note: this function is slow on larger inputs
                assert!(is_balanced_coloring(&tree_coloring));
            }
        }

        #[test]
        fn profile_server_side_coloring() {
            profile_func!("treepir_server_coloring.svg", {
                for _ in 1..100 {
                    let _ = get_tree_coloring(std::hint::black_box(20));
                }
            });
        }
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

        for _ in 0..height - 1 {
            // Finds the desired colors for children
            let left_color = color_seq[0].color;
            let right_color = if color_seq[0].num_left == 2 {
                color_seq[0].color
            } else {
                color_seq[1].color
            };

            let (left_seq, right_seq) = feasible_split(color_seq);

            let node_color;
            if remaining_path % 2 == 0 {
                // We go left in the tree
                color_seq = left_seq;
                node_color = left_color;
            } else {
                // We go right in the tree
                for c in left_seq {
                    count[c.color] += c.num_left;
                }
                count[left_color] += 1;
                color_seq = right_seq;
                node_color = right_color;
            }

            result.push(SubDbIdx {
                color: node_color,
                idx: count[node_color],
            });
            remaining_path = remaining_path >> 1;
        }

        // For the last node, we can't call feasible_split
        // Finds the desired colors for children
        let last_color = color_seq[0].color;

        if remaining_path % 2 == 0 {
            result.push(SubDbIdx {
                color: last_color,
                idx: count[last_color],
            });
        } else {
            result.push(SubDbIdx {
                color: last_color,
                idx: count[last_color] + 1,
            });
        }

        result
    }

    #[cfg(test)]
    mod tests {
        use super::{super::server_coloring::*, *};
        use crate::profile_func;
        use crate::tree_indexing::*;
        use pprof::ProfilerGuard;
        use rand::RngExt;
        use std::fs::File;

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

        #[test]
        fn test_client_coloring_agrees() {
            let mut rng = rand::rng();

            for height in 1..20 {
                let max_leaf_idx = 1 << height;
                let tree_coloring = get_tree_coloring(height);

                for _ in 0..100 {
                    // Performs 100 trials per database size
                    let leaf_idx = rng.random_range(0..max_leaf_idx);
                    let client_coloring = get_sub_indices(height, leaf_idx);
                    let client_path_indices = merkle_path(height, leaf_idx);

                    // Checks the sub-database indices generated are the same
                    for i in 0..height {
                        assert_eq!(
                            tree_coloring[client_path_indices[i] - 2],
                            client_coloring[i]
                        );
                    }
                }
            }
        }

        #[test]
        fn profile_client_side_coloring() {
            let height = 20;

            profile_func!("treepir_client_coloring.svg", {
                for _ in 1..10000 {
                    let _ = get_sub_indices(std::hint::black_box(height), (1 << height) - 1);
                }
            });
        }
    }
}

pub mod database {
    use super::{server_coloring::*, *};
    use crate::client::{PirResponse, SerializedPubParams, TreePirQuery, TreePirResponse};
    use crate::merkle_tree::MerklePath;
use crate::{
        keyword_pir::PublicKey,
        merkle_tree::{MERKLE_LEAF_DEFAULT_HASH_VALUE, MerkleHash, MerkleTree},
        spiral_db_utils::{SpiralDb, get_spiral_treepir_params},
    };
    use rand::RngExt;
    use rayon::prelude::*;
    use spiral_rs::{
        client::{PublicParameters, Query},
        params::Params,
    };

    pub struct TreePirDatabase {
        tree: MerkleTree,
        tree_coloring: TreeColoring,

        // Spiral Parameters
        spiral_params: Params,
        sub_databases: Vec<SpiralDb>, // First index is the color of the sub-database, second index is sub-database index
    }

    impl TreePirDatabase {
        /// Initializes an empty database with capacity for up to 2^20 users.
        pub fn new(height: usize) -> Self {
            let tree = MerkleTree::new(height);
            let tree_coloring = get_tree_coloring(height);
            let spiral_params = get_spiral_treepir_params(height);

            let mut db = TreePirDatabase {
                tree,
                tree_coloring,
                spiral_params,
                sub_databases: Vec::new(),
            };
            db.gen_sub_databases();

            db
        }

        pub fn get_height(&self) -> usize {
            self.tree.get_height()
        }

        /// Creates a TreePIR database where the keys are 
        pub fn from_keys(public_keys: &Vec<PublicKey>) -> Self {
            let tree = MerkleTree::from_leaves(&public_keys); // Sets up Merkle tree
            let tree_coloring = get_tree_coloring(tree.get_height()); // TreePIR coloring
            let spiral_params = get_spiral_treepir_params(tree.get_height()); // Spiral Initialization

            let mut db = TreePirDatabase {
                tree,
                tree_coloring,
                spiral_params,
                sub_databases: Vec::new(),
            };
            db.gen_sub_databases();

            db
        }

        pub fn random_db(size: usize) -> Self {
            let p_keys: Vec<PublicKey> = (0..size)
                .into_par_iter()
                .map_init(rand::rng, |rng, _| rng.random::<PublicKey>())
                .collect();

            TreePirDatabase::from_keys(&p_keys)
        }

        /// Sets up the sub databases given a valid Merkle tree, tree coloring, and spiral parameters
        fn gen_sub_databases(&mut self) {
            self.sub_databases = Vec::with_capacity(self.tree.get_height());

            let tree_vec: &Vec<[u8; 32]> = self.tree.get_tree_vec();
            let height = self.tree.get_height();
            let max_sub_db_size = tree_vec.len().div_ceil(height);

            // Sets up the hashes that need to be packed into each sub-database
            let mut sub_database_hashes: Vec<Vec<MerkleHash>> =
                vec![vec![MERKLE_LEAF_DEFAULT_HASH_VALUE; max_sub_db_size]; height];

            for i in 1..tree_vec.len() {
                let color = self.tree_coloring[i - 1].color;
                let idx = self.tree_coloring[i - 1].idx;

                sub_database_hashes[color][idx] = tree_vec[i];
            }

            // Generates the sub-databases in parallel
            let mut sub_databases: Vec<Option<SpiralDb>> = Vec::with_capacity(height);
            for _ in 0..height {
                sub_databases.push(None);
            }

            sub_databases
                .par_iter_mut()
                .enumerate()
                .for_each(|(i, sub_db)| {
                    *sub_db = Some(SpiralDb::from_hashes(
                        &self.spiral_params,
                        &sub_database_hashes[i],
                    ))
                });

            self.sub_databases = sub_databases.into_iter().map(Option::unwrap).collect();
        }

        /// Updates the hashes of all ancestors of the given leaf index (including the leaf) in the PIR database
        fn update_ancestor_hashes(&mut self, tree_leaf_idx: usize) {
            let tree = self.tree.get_tree_vec();
            let height = self.tree.get_height();
            let mut updates_by_color: Vec<Vec<(usize, MerkleHash)>> =
                (0..height).map(|_| Vec::new()).collect();

            // Collects updates by sub-database
            let mut node_idx = node_idx(tree_leaf_idx, height); // We'll constantly update the hash at this node
            for _ in 0..height {
                let color = self.tree_coloring[node_idx - 2].color;
                let sub_db_idx = self.tree_coloring[node_idx - 2].idx;

                updates_by_color[color].push((sub_db_idx, tree[arr_idx(node_idx)]));
                node_idx >>= 1;
            }

            // Performs updates on the various Spiral sub-databases in parallel
            self.sub_databases
                .par_iter_mut()
                .zip(updates_by_color)
                .for_each(|(sub_database, updates)| {
                    for (sub_db_idx, hash) in updates {
                        sub_database.set_hash_at_idx(
                            &self.spiral_params,
                            hash,
                            sub_db_idx,
                        );
                    }
                });
        }

        /// Adds a user to the database, returning the leaf index of the insertion
        pub fn add_user(&mut self, public_key: &PublicKey) -> usize {
            let old_height = self.tree.get_height();
            let tree_leaf_idx = self.tree.insert(public_key);

            let new_height = self.tree.get_height();
            if old_height < new_height {
                // Rescales the rest of the database
                self.tree_coloring = get_tree_coloring(new_height);
                self.spiral_params = get_spiral_treepir_params(new_height);
                self.gen_sub_databases();
            } else {
                // Otherwise, just updates the necessary hashes of the PIR database
                self.update_ancestor_hashes(tree_leaf_idx);
            }

            tree_leaf_idx
        }

        /// Removes a user, given their leaf index in the tree.
        pub fn remove(&mut self, leaf_idx: usize) {
            self.tree.remove(leaf_idx);
            self.update_ancestor_hashes(leaf_idx);
        }

        /// Processes a PIR query to a sub-database
        fn process_sub_db_query(
            &self,
            sub_db_idx: usize,
            query: &Query,
            client_params: &PublicParameters,
        ) -> PirResponse {
            self.sub_databases[sub_db_idx].process_query(&self.spiral_params, client_params, query)
        }

        pub fn process_tree_pir_query(&self, request: &TreePirQuery, ser_pub_params: SerializedPubParams) -> TreePirResponse {
            let height = self.tree.get_height();
            assert_eq!(height, request.sub_db_queries.len());

            let mut result: TreePirResponse = vec![vec![]; height]; // Initializes response with dummy values
            let pub_params = &PublicParameters::deserialize(&self.spiral_params, &ser_pub_params);

            result.par_iter_mut().enumerate().for_each(|(i, x)| {
                *x = self.process_sub_db_query(i, &request.sub_db_queries[i], pub_params)
            });

            result
        }

        pub fn valid_path(&self, path: &MerklePath, leaf: &PublicKey, tree_leaf_idx: usize) -> bool {
            self.tree.valid_path(path, leaf, tree_leaf_idx)
        }
    }

    impl PartialEq for TreePirDatabase {
        fn eq(&self, other: &Self) -> bool {
            if self.tree != other.tree {
                return false;
            }
            println!("Trees same");
            if self.tree_coloring != other.tree_coloring {
                return false;
            }
            println!("Colorings same");

            // Compares sub-databases
            if self.sub_databases.len() != other.sub_databases.len() {
                return false;
            }
            println!("num sub-databases is the same");

            // NOTE: sub-databases differ at some point, need to figure out exactly where
            for i in 0..self.sub_databases.len() {
                if self.sub_databases[i] != other.sub_databases[i] {
                    return false;
                }
                println!("sub-databases at idx {} are the same", i);
            }

            true
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::client::Client;
        use crate::keyword_pir::PublicKey;
        use crate::merkle_tree::MerkleHash;
        use crate::spiral_db_utils::get_spiral_treepir_params;
        use crate::{merkle_hash, profile_func};
        use pprof::ProfilerGuard;
        use rand::{self, RngExt};
        use sha2::{Digest, Sha256};
        use std::fs::File;

        /// Returns the node index of a hash within the database. Used for debugging
        fn index_of(db: &TreePirDatabase, hash: &MerkleHash) -> Option<usize> {
            match db.tree.get_tree_vec().iter().position(|&x| x == *hash) {
                Some(x) => Some(x + 1),
                None => None,
            }
        }

        // #[test]
        // fn test_treepir_query() {
        //     let height = 20; // Database Height
        //     let db = TreePirDatabase::random_db(1 << height);

        //     // Picks an arbitrary database element
        //     let mut rng = rand::rng();
        //     let tree_leaf_idx = (rng.random::<u64>() % (1 << height)) as usize;
        //     println!("Retrieving credential at index {}", tree_leaf_idx);

        //     // Client Setup
        //     let params = get_spiral_treepir_params(height);
        //     let mut client = Client::init(&params, height);

        //     let query = client.make_treepir_query(tree_leaf_idx);

        //     println!(
        //         "Serialized query size is: {} bytes",
        //         query.serialize().len()
        //     );

        //     // Processes query
        //     let response = db.process_tree_pir_query(&query);

        //     let mut response_bytes = 0;
        //     for sub_resp in &response {
        //         response_bytes += sub_resp.len();
        //     }
        //     println!("Serialized respoonse size is: {} bytes", response_bytes);

        //     // Processes response
        //     let merkle_path = client.process_treepir_response(response);
        //     todo!("Add fetching public keys to the Merkle tree ");
        //     assert!(db.tree.valid_path(&merkle_path, &[0u8; 33], tree_leaf_idx));
        // }

        /// Tests inserting, then removing, then inserting 10 items.
        #[test]
        fn test_user_insertions_removals() {
            let height = 20;
            let size = (1 << height) - 10;
            let mut rng = rand::rng();

            // Generates random credentials
            let mut p_keys: Vec<PublicKey> = Vec::with_capacity(size);
            for _ in 0..size {
                let cred_id = Vec::from(rng.random::<[u8; 64]>());
                let public_key = rng.random::<PublicKey>();
                p_keys.push(public_key);
            }

            let mut db = TreePirDatabase::from_keys(&p_keys);

            // Inserts more credentials
            for _ in 0..10 {
                let cred_id = Vec::from(rng.random::<[u8; 64]>());
                let public_key = rng.random::<PublicKey>();

                db.add_user(&public_key);
                p_keys.push(public_key);
            }

            let correct_db = TreePirDatabase::from_keys(&p_keys);
            assert!(db == correct_db);
            println!("Initial insertions successful");

            // Removes keys at some indices
            let indices_to_remove: [u64; 10] = rng.random();

            for idx in indices_to_remove {
                db.remove(idx as usize);

                todo!();
                // TODO: this is actually wrong since this value gets hashed later. Won't be correct until public keys are added as the bottom layer of the Merkle tree.
                p_keys[idx as usize] = [0; 33];
            }

            todo!("Add fetching public keys to the Merkle tree ");
            let correct_db = TreePirDatabase::from_keys(&p_keys);
            assert!(db == correct_db);
            println!("Removals successful");

            // Inserts some more credentials
            let new_p_keys: [PublicKey; 10] = rng.random();

            for i in 0..10 {
                db.add_user(&new_p_keys[i]);
            }

            // Checks those credentials were inserted in one of the 10 valid indices
            for p_key in new_p_keys {
                let key_leaf_idx = index_of(&db, &merkle_hash!(&p_key)).unwrap();
                assert!(indices_to_remove.contains(&(key_leaf_idx as u64)));
            }
        }

        //------------------------------------------
        //------- Profiling and Flamegraphs --------
        //------------------------------------------

        // #[test]
        // fn profile_process_treepir_query() {
        //     let height: usize = 20; // Database Height
        //     let db = TreePirDatabase::random_db(1 << height);

        //     // Picks an arbitrary database element
        //     let mut rng = rand::rng();
        //     let leaf_idx = (rng.random::<u64>() % (1 << height)) as usize;

        //     // Client Setup
        //     let params = get_spiral_treepir_params(height);
        //     let mut client = Client::init(&params, height);

        //     let query = client.make_treepir_query(leaf_idx);

        //     // Processes query
        //     profile_func!("process_treepir_query", {
        //         let _ = db.process_tree_pir_query(&query);
        //     });
        // }
    }
}
