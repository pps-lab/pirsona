// Generates ../tests/vectors/merkle.json (the repository root's tests): a small depth-20 tree built by merkle.js with
// explicit leaf indices (holes and an explicitly empty leaf included), its zero hashes, root and one
// inclusion proof. The Rust PIR tree (../src/merkle.rs) must reproduce it bit for bit.
//   node test/gen-pir-merkle-vector.js
// Needs `npm run build:vega` (vega/pkg/node) for the Poseidon implementation.
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const merkle = require('../merkle.js');

const DEPTH = merkle.TREE_DEPTH;
// Fixed P-256 keys so the vector is reproducible.
function keyAt(i) {
  const priv = crypto.createHash('sha256').update(`pir-vector-${i}`).digest();
  const ecdh = crypto.createECDH('prime256v1');
  ecdh.setPrivateKey(priv);
  const pub = ecdh.getPublicKey(); // 0x04 || x || y
  return { x: pub.subarray(1, 33), y: pub.subarray(33, 65) };
}
const hex = b => '0x' + Buffer.from(b).toString('hex');

(async () => {
  const entries = [
    { index: 0 }, { index: 1 }, { index: 2 }, { index: 5 }, { index: 6, empty: true },
    { index: 1023 }, { index: 1024 }, { index: 77777 }, { index: (1 << DEPTH) - 1 },
  ];
  const leaves = [];
  for (let i = 0; i < entries.length; i++) {
    const e = entries[i];
    if (e.empty) {
      leaves.push({ index: e.index, x: null, y: null, leaf: merkle.EMPTY_LEAF });
      continue;
    }
    const { x, y } = keyAt(i);
    leaves.push({ index: e.index, x: hex(x), y: hex(y), leaf: await merkle.computeKeyCommitment(x, y) });
  }
  const tree = await merkle.buildMerkleTree(leaves.map(l => [l.index, l.leaf]));
  const proofIndex = 77777;
  const proof = merkle.getMerkleProof(tree, proofIndex);
  const out = {
    depth: DEPTH,
    zeros: await merkle.getZeroHashes(),
    leaves,
    root: tree.root,
    proof: { index: proofIndex, pathElements: proof.pathElements, pathIndices: proof.pathIndices },
  };
  const dest = path.join(__dirname, '..', '..', 'tests', 'vectors', 'merkle.json');
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.writeFileSync(dest, JSON.stringify(out, null, 2) + '\n');
  console.log(`wrote ${dest} root=${tree.root}`);
})().catch(e => { console.error(e); process.exit(1); });
