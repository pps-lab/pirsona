// The credential tree's height: 20 as deployed; the benchmarks also run 22, 24, 26 and 28 (with the
// PIR service filling the rest of the tree, see README.md, "Synthetic fill"). TREE_HEIGHT sets it for every part.
const TREE_DEPTH = Number(process.env.TREE_HEIGHT || 20);
if (!Number.isInteger(TREE_DEPTH) || TREE_DEPTH < 1 || TREE_DEPTH > 32) throw new Error(`TREE_HEIGHT must be an integer in 1..32, got ${process.env.TREE_HEIGHT}`);
const EMPTY_LEAF = "0x" + "0".repeat(64);

// Poseidon over the P-256 base field, from the same Rust code the Vega circuit uses
// (vega/core/src/poseidon.rs, built by `npm run build:vega`). Field elements are
// 0x-prefixed 32-byte big-endian hex. The Noir circuit hashes with BN254 Poseidon2
// instead, so Noir proofs no longer match this tree's root (kept for benchmarking only).
let vega = null;
function getVega() {
  if (!vega) vega = require('./vega/pkg/node/pop_vega.js');
  return vega;
}

async function computeKeyCommitment(pubKeyX, pubKeyY) {
  return getVega().commitment(Uint8Array.from(pubKeyX), Uint8Array.from(pubKeyY));
}

async function poseidonHashTwo(left, right) {
  return getVega().merkleNode(left, right);
}

// --- Zero hash cache (for empty subtrees) ---

let zeroHashes = null;
async function getZeroHashes() {
  if (zeroHashes) return zeroHashes;
  zeroHashes = new Array(TREE_DEPTH + 1);
  zeroHashes[0] = EMPTY_LEAF;
  for (let i = 1; i <= TREE_DEPTH; i++) {
    zeroHashes[i] = await poseidonHashTwo(zeroHashes[i - 1], zeroHashes[i - 1]);
  }
  return zeroHashes;
}

// --- Merkle tree (fixed depth 20) ---

// `entries` is an iterable of [leafIndex, leaf] pairs (0 <= leafIndex < 2^20). Indices need not be
// contiguous: credentials keep their leaf index for life and a deleted one leaves a hole, which
// hashes as the empty leaf like any unpopulated slot.
async function buildMerkleTree(entries) {
  const zeros = await getZeroHashes();

  // levels[0] = leaf level, levels[TREE_DEPTH] = root
  const levels = new Array(TREE_DEPTH + 1);

  // Sparse leaf level — only store the populated leaves
  const leafLevel = new Map();
  for (const [index, leaf] of entries) {
    if (!Number.isInteger(index) || index < 0 || index >= 2 ** TREE_DEPTH) throw new Error(`leaf index out of range: ${index}`);
    leafLevel.set(index, leaf);
  }
  levels[0] = leafLevel;

  // Build up level by level
  for (let depth = 0; depth < TREE_DEPTH; depth++) {
    const currentLevel = levels[depth];
    const nextLevel = new Map();

    // Collect all parent indices that need computing
    const parentIndices = new Set();
    for (const idx of currentLevel.keys()) {
      parentIndices.add(idx >> 1);
    }

    for (const parentIdx of parentIndices) {
      const leftIdx = parentIdx * 2;
      const rightIdx = parentIdx * 2 + 1;
      const left = currentLevel.has(leftIdx) ? currentLevel.get(leftIdx) : zeros[depth];
      const right = currentLevel.has(rightIdx) ? currentLevel.get(rightIdx) : zeros[depth];
      nextLevel.set(parentIdx, await poseidonHashTwo(left, right));
    }

    levels[depth + 1] = nextLevel;
  }

  const root = levels[TREE_DEPTH].has(0) ? levels[TREE_DEPTH].get(0) : zeros[TREE_DEPTH];
  return { levels, root, depth: TREE_DEPTH };
}

function getMerkleProof(tree, leafIndex) {
  const pathElements = [];
  const pathIndices = [];
  let idx = leafIndex;

  for (let i = 0; i < TREE_DEPTH; i++) {
    const siblingIdx = idx ^ 1;
    const level = tree.levels[i];
    // If sibling not in sparse map, use zero hash for that level
    const sibling = level.has(siblingIdx) ? level.get(siblingIdx) : zeroHashes[i];
    pathElements.push(sibling);
    pathIndices.push(idx & 1);
    idx = idx >> 1;
  }

  return { pathElements, pathIndices, root: tree.root };
}

module.exports = {
  EMPTY_LEAF,
  computeKeyCommitment,
  buildMerkleTree,
  getMerkleProof,
  getZeroHashes,
  TREE_DEPTH,
};
