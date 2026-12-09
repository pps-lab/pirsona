// The registered credentials: id, public key (COSE) and Merkle leaf index, in memory.
//
// They are also written to a JSON file (CREDENTIALS_FILE, default ./credentials.json) and read
// back at start, so a passkey registered on the benchmark page still works after a restart.
//
// A credential gets an append-only leaf index on insert: deleting one leaves a hole, so the other
// leaves (and the inclusion paths clients hold) never move.
const fs = require('fs');

const FILE = process.env.CREDENTIALS_FILE || 'credentials.json';
const MAX_LEAF_INDEX = 2 ** Number(process.env.TREE_HEIGHT || 20) - 1;

const credentials = new Map(); // id → { id, credential_id, public_key, counter, leaf_index }
let nextLeaf = 0;

try {
  const stored = JSON.parse(fs.readFileSync(FILE, 'utf8'));
  for (const c of stored.credentials) {
    credentials.set(c.id, {
      id: c.id,
      credential_id: Buffer.from(c.credentialId, 'base64url'),
      public_key: Buffer.from(c.publicKey, 'base64url'),
      counter: c.counter,
      leaf_index: c.leafIndex,
    });
  }
  nextLeaf = stored.nextLeaf;
} catch (e) {
  if (e.code !== 'ENOENT') throw new Error(`cannot read ${FILE}: ${e.message}`);
}

function persist() {
  const stored = {
    nextLeaf,
    credentials: [...credentials.values()].map((c) => ({
      id: c.id,
      credentialId: c.credential_id.toString('base64url'),
      publicKey: c.public_key.toString('base64url'),
      counter: c.counter,
      leafIndex: c.leaf_index,
    })),
  };
  fs.writeFileSync(`${FILE}.tmp`, JSON.stringify(stored));
  fs.renameSync(`${FILE}.tmp`, FILE);
}

// Insert or update a credential. The leaf index is assigned once, on insert; a re-save of an
// existing id keeps its index. Returns { leafIndex }. Throws when the tree is full.
function saveCredential(id, credentialID, publicKey, counter) {
  const existing = credentials.get(id);
  if (!existing && nextLeaf > MAX_LEAF_INDEX) throw new Error(`credential set is full (${MAX_LEAF_INDEX + 1} leaves)`);
  const leafIndex = existing ? existing.leaf_index : nextLeaf++;
  credentials.set(id, {
    id, credential_id: Buffer.from(credentialID), public_key: Buffer.from(publicKey), counter, leaf_index: leafIndex,
  });
  persist();
  return { leafIndex };
}

function getCredential(id) {
  const c = credentials.get(id);
  return c ? { credentialID: c.credential_id, credentialPublicKey: c.public_key, counter: c.counter, leafIndex: c.leaf_index } : null;
}

// Every credential, in leaf order.
function getAllCredentials() {
  return [...credentials.values()].sort((a, b) => a.leaf_index - b.leaf_index);
}

// Returns the freed leaf index, or null if there was no such credential.
function deleteCredential(id) {
  const c = credentials.get(id);
  if (!c) return null;
  credentials.delete(id);
  persist();
  return c.leaf_index;
}

module.exports = { MAX_LEAF_INDEX, saveCredential, getCredential, getAllCredentials, deleteCredential };
