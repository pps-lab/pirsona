#[inline(always)]
pub fn arr_idx(node_idx: usize) -> usize {node_idx - 1}

/// Generates the leaf index corresponding to a given node index
#[inline(always)]
pub fn leaf_idx(node_idx: usize, height: usize) -> usize {node_idx - (1 << height)}

/// Generates the node index corresponding to a given leaf index
#[inline(always)]
pub fn node_idx(leaf_idx: usize, height: usize) -> usize {leaf_idx + (1 << height)}

/// Generates node index in the swapped Merkle tree
#[inline(always)]
pub fn swapped_idx(node_idx: usize) -> usize {node_idx ^ 0x1}

// macro_rules! impl_ops {
//     ($t: ty) => {
//         impl $t {
//             pub fn new(idx: usize) -> Self {Self(idx)}
//         }

//         impl std::ops::Add for $t {
//             type Output = Self;

//             fn add(self, rhs: Self) -> Self::Output {
//                 Self(self.0 + rhs.0)
//             }
//         }

//         impl std::ops::Add<usize> for $t {
//             type Output = Self;

//             fn add(self, rhs: usize) -> Self::Output {
//                 Self(self.0 + rhs)
//             }
//         }
        
//         impl std::ops::Shl for $t {
//             type Output = Self;

//             fn shl(self, rhs: Self) -> Self::Output {
//                 Self(self.0 << rhs.0)
//             }
//         }

//         impl std::ops::Shr for $t {
//             type Output = Self;

//             fn shr(self, rhs: Self) -> Self::Output {
//                 Self(self.0 >> rhs.0)
//             }
//         }
//     };
// }

// pub struct NodeIdx (usize);
// pub struct LeafIdx (usize);
// pub struct SwappedNodeIdx(usize);

// impl_ops!(NodeIdx);
// impl_ops!(LeafIdx);

// // Conversions between the various types of indices

// impl Into<SwappedNodeIdx> for NodeIdx {
//     fn into(self) -> SwappedNodeIdx {
//         SwappedNodeIdx(self.0 ^ 0b1)
//     }
// }

// impl Into<NodeIdx> for SwappedNodeIdx {
//     fn into(self) -> NodeIdx {
//         NodeIdx(self.0 ^ 1)
//     }
// }

// impl NodeIdx {
//     fn leaf_idx(height: usize){

//     }
// }

// impl LeafIdx {

// }