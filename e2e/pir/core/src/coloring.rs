//! TreePIR colouring: every non-root node of the (swapped) tree gets a colour in `0..height`
//! and an index within that colour, such that the siblings along any root-to-leaf path all have
//! distinct colours. One Spiral sub-database per colour then answers one query per path node.
//!
//! Ported from the prototype's re-implementation of TreePIR (https://github.com/newPIR/TreePIR).
//! Node indices are 1-based heap order: root 1, children of `i` are `2i` and `2i+1`, leaf `l`
//! is node `(1 << height) + l`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubDbIdx {
  pub color: u8,
  pub idx: u32,
}

/// `(color, idx)` packed as `color << 27 | idx`; idx < 2^27 holds for every supported height.
pub type PackedColor = u32;

pub fn pack(c: SubDbIdx) -> PackedColor {
  ((c.color as u32) << 27) | c.idx
}

pub fn unpack(p: PackedColor) -> SubDbIdx {
  SubDbIdx { color: (p >> 27) as u8, idx: p & ((1 << 27) - 1) }
}

#[derive(Clone, Copy, Debug)]
struct NumColor {
  num_left: usize,
  color: u8,
}
type ColorSequence = Vec<NumColor>;

pub fn node_of_leaf(leaf: u32, height: u8) -> usize {
  (1usize << height) + leaf as usize
}

/// The sibling of a node (what TreePIR calls the swapped index).
pub fn sibling(node: usize) -> usize {
  node ^ 1
}

/// A balanced, feasible, sorted colour sequence for a tree of this height.
fn color_seq(height: usize) -> ColorSequence {
  let num_nodes = (1usize << (height + 1)) - 2;
  let small = num_nodes / height;
  let num_large = num_nodes - small * height;
  let mut seq = Vec::with_capacity(height);
  for i in 0..height - num_large {
    seq.push(NumColor { color: i as u8, num_left: small });
  }
  for i in height - num_large..height {
    seq.push(NumColor { color: i as u8, num_left: small + 1 });
  }
  seq
}

/// Splits an h-feasible sequence into two (h-1)-feasible ones for the two subtrees.
fn feasible_split(seq: ColorSequence) -> (ColorSequence, ColorSequence) {
  assert!(seq.len() > 1, "feasible_split needs at least two colours");
  let mut left = Vec::with_capacity(seq.len() - 1);
  let mut right = Vec::with_capacity(seq.len() - 1);

  let (assigned, mut left_sum, mut right_sum) = if seq[0].num_left == 2 {
    let down = seq[1].num_left >> 1;
    let up = down + (seq[1].num_left % 2);
    left.push(NumColor { num_left: down, color: seq[1].color });
    right.push(NumColor { num_left: up, color: seq[1].color });
    (1, down, up)
  } else {
    let left_first = seq[1].num_left - 1;
    let right_first = seq[0].num_left - 1;
    left.push(NumColor { num_left: left_first, color: seq[1].color });
    right.push(NumColor { num_left: right_first, color: seq[0].color });
    if seq.len() == 2 {
      (1, left_first, right_first)
    } else {
      let second_total = seq[2].num_left + seq[0].num_left - seq[1].num_left;
      let down = second_total >> 1;
      let up = down + (second_total % 2);
      let left_second = up;
      let right_second = seq[1].num_left - seq[0].num_left + down;
      left.push(NumColor { num_left: left_second, color: seq[2].color });
      right.push(NumColor { num_left: right_second, color: seq[2].color });
      (2, left_first + left_second, right_first + right_second)
    }
  };

  for c in seq.iter().skip(assigned + 1) {
    let down = c.num_left >> 1;
    let up = down + (c.num_left % 2);
    let (l, r) = if left_sum < right_sum { (up, down) } else { (down, up) };
    left.push(NumColor { num_left: l, color: c.color });
    right.push(NumColor { num_left: r, color: c.color });
    left_sum += l;
    right_sum += r;
  }
  left.sort_by_key(|c| c.num_left);
  right.sort_by_key(|c| c.num_left);
  (left, right)
}

fn child_colors(seq: &ColorSequence) -> (u8, u8) {
  let left = seq[0].color;
  let right = if seq[0].num_left == 2 { seq[0].color } else { seq[1].color };
  (left, right)
}

/// Server side: the colouring of every non-root node, indexed by `node - 2`.
pub fn tree_coloring(height: u8) -> Vec<PackedColor> {
  let h = height as usize;
  let len = (1usize << (h + 1)) - 2;
  let mut out = vec![0; len];
  let mut counters = vec![0u32; h];
  color_recursive(1, h, color_seq(h), &mut counters, &mut out);
  out
}

fn assign(node: usize, color: u8, counters: &mut [u32], out: &mut [PackedColor]) {
  let idx = counters[color as usize];
  counters[color as usize] += 1;
  out[sibling(node) - 2] = pack(SubDbIdx { color, idx });
}

fn color_recursive(root: usize, height: usize, seq: ColorSequence, counters: &mut [u32], out: &mut [PackedColor]) {
  if height == 0 {
    return;
  }
  let left = root << 1;
  let right = left + 1;
  let (left_color, right_color) = child_colors(&seq);
  if height == 1 {
    assign(left, left_color, counters, out);
    assign(right, right_color, counters, out);
  } else {
    let (left_seq, right_seq) = feasible_split(seq);
    color_recursive(left, height - 1, left_seq, counters, out);
    assign(left, left_color, counters, out);
    assign(right, right_color, counters, out);
    color_recursive(right, height - 1, right_seq, counters, out);
  }
}

/// Client side: the `(color, idx)` of the sibling of every node on the path to `leaf`, from the
/// root's child down to the leaf. No communication, O(height^2) work.
pub fn path_sub_indices(height: u8, leaf: u32) -> Vec<SubDbIdx> {
  let h = height as usize;
  let mut seq = color_seq(h);
  let mut count = vec![0u32; h];
  let mut result = Vec::with_capacity(h);
  // Directions from the root: bit i of `remaining` is the turn at depth i.
  let mut remaining = (leaf as u64).reverse_bits() >> (64 - h);
  for _ in 0..h - 1 {
    let (left_color, right_color) = child_colors(&seq);
    let (left_seq, right_seq) = feasible_split(seq);
    let node_color;
    if remaining % 2 == 0 {
      seq = left_seq;
      node_color = left_color;
    } else {
      for c in &left_seq {
        count[c.color as usize] += c.num_left as u32;
      }
      count[left_color as usize] += 1;
      seq = right_seq;
      node_color = right_color;
    }
    result.push(SubDbIdx { color: node_color, idx: count[node_color as usize] });
    remaining >>= 1;
  }
  let last = seq[0].color;
  let extra = if remaining % 2 == 0 { 0 } else { 1 };
  result.push(SubDbIdx { color: last, idx: count[last as usize] + extra });
  result
}

/// Sibling nodes along the path to `leaf`, root's child first.
pub fn path_siblings(height: u8, leaf: u32) -> Vec<usize> {
  let mut node = node_of_leaf(leaf, height);
  let mut out = Vec::with_capacity(height as usize);
  for _ in 0..height {
    out.push(sibling(node));
    node >>= 1;
  }
  out.reverse();
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::HashSet;

  #[test]
  fn client_and_server_agree() {
    for height in 1..=14u8 {
      let coloring = tree_coloring(height);
      let per_color = {
        let mut counts = vec![0usize; height as usize];
        for &p in &coloring {
          counts[unpack(p).color as usize] += 1;
        }
        counts
      };
      let (min, max) = (per_color.iter().min().unwrap(), per_color.iter().max().unwrap());
      assert!(max - min <= 1, "unbalanced at height {height}");
      let leaves = 1u32 << height;
      let step = (leaves / 64).max(1);
      for leaf in (0..leaves).step_by(step as usize).chain([leaves - 1]) {
        let client = path_sub_indices(height, leaf);
        let siblings = path_siblings(height, leaf);
        let colors: HashSet<u8> = client.iter().map(|c| c.color).collect();
        assert_eq!(colors.len(), height as usize, "path colours repeat at height {height} leaf {leaf}");
        for i in 0..height as usize {
          assert_eq!(unpack(coloring[siblings[i] - 2]), client[i], "height {height} leaf {leaf} level {i}");
        }
      }
    }
  }

  #[test]
  fn indices_are_dense_per_color() {
    let height = 10u8;
    let coloring = tree_coloring(height);
    let mut seen: Vec<HashSet<u32>> = vec![HashSet::new(); height as usize];
    for &p in &coloring {
      let c = unpack(p);
      assert!(seen[c.color as usize].insert(c.idx));
    }
    for s in &seen {
      let max = *s.iter().max().unwrap() as usize;
      assert_eq!(max + 1, s.len());
    }
  }
}
