// Generate a test vector for the pop_circuit Prover.toml
// Uses real P-256 crypto to create a valid WebAuthn-like signature

import crypto from 'crypto';

// P-256 curve order
const P256_ORDER = BigInt('0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551');
const HALF_ORDER = P256_ORDER / 2n;

// Normalize signature to low-S form (required by Noir/Barretenberg)
// If s > order/2, replace s with order - s
function normalizeSignature(sig) {
  const r = sig.subarray(0, 32);
  const s = sig.subarray(32, 64);

  let sBigInt = BigInt('0x' + Buffer.from(s).toString('hex'));
  if (sBigInt > HALF_ORDER) {
    sBigInt = P256_ORDER - sBigInt;
    const sHex = sBigInt.toString(16).padStart(64, '0');
    const normalizedS = Buffer.from(sHex, 'hex');
    return Buffer.concat([r, normalizedS]);
  }
  return Buffer.from(sig);
}

// Generate a P-256 key pair
const keyPair = crypto.generateKeyPairSync('ec', {
  namedCurve: 'P-256',
});

// Export raw public key (uncompressed: 04 || x || y)
const rawPubKey = keyPair.publicKey.export({ type: 'spki', format: 'der' });
// For P-256 SPKI, the raw key starts at offset 26 (after the ASN.1 header)
// It's 65 bytes: 04 || x(32) || y(32)
const uncompressed = rawPubKey.subarray(rawPubKey.length - 65);
if (uncompressed[0] !== 0x04) throw new Error('Expected uncompressed point');
const pubKeyX = uncompressed.subarray(1, 33);
const pubKeyY = uncompressed.subarray(33, 65);

// Generate a 32-byte challenge
const challenge = crypto.randomBytes(32);

// Base64url encode the challenge (no padding)
const challengeB64 = challenge.toString('base64url');

// Construct a realistic clientDataJSON
const clientDataJSON = JSON.stringify({
  type: 'webauthn.get',
  challenge: challengeB64,
  origin: 'https://site.test',
  crossOrigin: false,
});
const clientDataBytes = Buffer.from(clientDataJSON, 'utf-8');

// The circuit requires the challenge right after {"type":"webauthn.get","challenge":" (byte 36)
const challengeOffset = clientDataJSON.indexOf(challengeB64);
if (challengeOffset !== 36) throw new Error('challenge must start at byte 36');

// Construct authenticatorData (minimal: rpIdHash(32) + flags(1) + counter(4) = 37 bytes)
const rpIdHash = crypto.createHash('sha256').update('site.test').digest();
const flags = Buffer.from([0x05]); // UP=1, UV=1
const counter = Buffer.alloc(4);
counter.writeUInt32BE(1);
const authenticatorData = Buffer.concat([rpIdHash, flags, counter]);

// Construct the signed data per WebAuthn spec:
// signedData = authenticatorData || SHA-256(clientDataJSON)
// The authenticator signs this with ECDSA-SHA256, meaning:
// signature = ECDSA_sign(SHA-256(signedData))
const clientDataHash = crypto.createHash('sha256').update(clientDataBytes).digest();
const signedData = Buffer.concat([authenticatorData, clientDataHash]);

// Sign with ECDSA P-256 + SHA-256 (matching real authenticator behavior)
// crypto.sign('SHA256', data, ...) computes SHA-256(data) then signs the hash
let signature = crypto.sign('SHA256', signedData, { key: keyPair.privateKey, dsaEncoding: 'ieee-p1363' });

// Normalize to low-S form (required by Noir/Barretenberg bigfield arithmetic)
signature = normalizeSignature(signature);

// Verify the normalized signature still works
// Note: Node.js crypto.verify accepts both low-S and high-S, so this should pass
const valid = crypto.verify('SHA256', signedData, { key: keyPair.publicKey, dsaEncoding: 'ieee-p1363' }, signature);
if (!valid) throw new Error('Signature verification failed after normalization!');

const sBigInt = BigInt('0x' + Buffer.from(signature.subarray(32, 64)).toString('hex'));
console.log(`Signature verified (low-S: ${sBigInt <= HALF_ORDER})`);

// Compute Poseidon2 key commitment
// We'll output the field elements and compute the commitment in Noir
// For the Prover.toml, we need to compute it. We'll use a simplified approach:
// output the limbs and let the user compute it, OR we compute it here using a JS poseidon2.

// For now, we'll output a placeholder and compute it by running the circuit.
// The circuit itself computes the commitment, so we need the expected value.
// We'll compute it with a helper Noir program or just use the limbs.

// Actually, the main.nr asserts the computed link == link. So we need the correct value.
// Let's compute the Poseidon2 hash in JS. Since we don't have a JS Poseidon2 lib handy,
// we'll first run with a dummy value, then extract the correct one from the circuit execution.

// Helper: format bytes as Noir array literal
function toNoirArray(buf, padTo = 0) {
  const arr = Array.from(buf);
  if (padTo > arr.length) {
    while (arr.length < padTo) arr.push(0);
  }
  return `[${arr.map(b => `0x${b.toString(16).padStart(2, '0')}`).join(', ')}]`;
}

function toNoirHexArray(buf) {
  return `[${Array.from(buf).map(b => `0x${b.toString(16).padStart(2, '0')}`).join(', ')}]`;
}

// Output Prover.toml format
console.log('\n# === Prover.toml content ===\n');
console.log(`# Private inputs`);
console.log(`pub_key_x = ${toNoirHexArray(pubKeyX)}`);
console.log(`pub_key_y = ${toNoirHexArray(pubKeyY)}`);
console.log(`signature = ${toNoirHexArray(signature)}`);

// Pad authenticator_data to 128 bytes
console.log(`authenticator_data = ${toNoirArray(authenticatorData, 128)}`);
console.log(`auth_data_len = ${authenticatorData.length}`);

// Pad client_data_json to 256 bytes
console.log(`client_data_json = ${toNoirArray(clientDataBytes, 256)}`);
console.log(`client_data_json_len = ${clientDataBytes.length}`);

console.log(`link_blind = "0"`);

console.log(`\n# Public inputs`);
console.log(`challenge = ${toNoirHexArray(challenge)}`);
// Placeholder - we need to compute this via the circuit first
console.log(`link = "0x0000000000000000000000000000000000000000000000000000000000000000"`);

console.log(`\n# Metadata`);
console.log(`# clientDataJSON: ${clientDataJSON}`);
console.log(`# challengeB64: ${challengeB64}`);
console.log(`# challengeOffset: ${challengeOffset}`);
console.log(`# authDataLen: ${authenticatorData.length}`);
console.log(`# clientDataLen: ${clientDataBytes.length}`);
