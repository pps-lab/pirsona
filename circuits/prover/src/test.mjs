// End-to-end test: generate a WebAuthn signature and prove it with the WASM prover
import crypto from 'crypto';
import { Noir } from '@noir-lang/noir_js';
import { UltraHonkBackend, Barretenberg, Fr } from '@aztec/bb.js';
import { readFile } from 'fs/promises';

// P-256 curve order for low-S normalization
const P256_ORDER = BigInt('0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551');
const HALF_ORDER = P256_ORDER / 2n;

// Load compiled circuit
const circuitPath = new URL('../../target/pop_circuit.json', import.meta.url);
const circuit = JSON.parse(await readFile(circuitPath, 'utf-8'));

// Generate a P-256 key pair
const keyPair = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
const rawPubKey = keyPair.publicKey.export({ type: 'spki', format: 'der' });
const uncompressed = rawPubKey.subarray(rawPubKey.length - 65);
const pubKeyX = uncompressed.subarray(1, 33);
const pubKeyY = uncompressed.subarray(33, 65);

// Generate challenge and WebAuthn data
const challenge = crypto.randomBytes(32);
const challengeB64 = Buffer.from(challenge).toString('base64url');

const clientDataJSON = JSON.stringify({
  type: 'webauthn.get',
  challenge: challengeB64,
  origin: 'https://site.test',
  crossOrigin: false,
});
const clientDataBytes = Buffer.from(clientDataJSON, 'utf-8');
if (clientDataJSON.indexOf(challengeB64) !== 36) throw new Error('challenge must start at byte 36');

const rpIdHash = crypto.createHash('sha256').update('site.test').digest();
const authenticatorData = Buffer.concat([rpIdHash, Buffer.from([0x05]), Buffer.alloc(4)]);
authenticatorData.writeUInt32BE(1, 33);

// Sign per WebAuthn spec
const clientDataHash = crypto.createHash('sha256').update(clientDataBytes).digest();
const signedData = Buffer.concat([authenticatorData, clientDataHash]);
let signature = crypto.sign('SHA256', signedData, {
  key: keyPair.privateKey,
  dsaEncoding: 'ieee-p1363',
});

// Low-S normalize
let s = BigInt('0x' + Buffer.from(signature.subarray(32, 64)).toString('hex'));
if (s > HALF_ORDER) {
  s = P256_ORDER - s;
  const sHex = s.toString(16).padStart(64, '0');
  signature = Buffer.concat([signature.subarray(0, 32), Buffer.from(sHex, 'hex')]);
}

// --- Compute Poseidon2 commitment (matching circuit's sponge) ---
console.log('Computing Poseidon2 commitment...');
const api = await Barretenberg.new();

function bytes32ToFieldLimbs(bytes) {
  let hi = 0n, lo = 0n;
  for (let i = 0; i < 16; i++) hi = hi * 256n + BigInt(bytes[i]);
  for (let i = 16; i < 32; i++) lo = lo * 256n + BigInt(bytes[i]);
  return [hi, lo];
}

const [xHi, xLo] = bytes32ToFieldLimbs(pubKeyX);
const [yHi, yLo] = bytes32ToFieldLimbs(pubKeyY);
const inputFields = [new Fr(xHi), new Fr(xLo), new Fr(yHi), new Fr(yLo)];

let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(0n)];
for (const input of inputFields) {
  const sum = BigInt(state[0].toString()) + BigInt(input.toString());
  state[0] = new Fr(sum);
  state = await api.poseidon2Permutation(state);
}
const leaf = state[0];
console.log('Leaf:', leaf.toString());

// --- Blinded link H_link(leaf, blind): the same sponge with tag 1 in the capacity ---
const linkBlind = new Fr(BigInt('0x' + crypto.randomBytes(31).toString('hex')));
state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(1n)];
for (const input of [leaf, linkBlind]) {
  const sum = (BigInt(state[0].toString()) + BigInt(input.toString())) % Fr.MODULUS;
  state[0] = new Fr(sum);
  state = await api.poseidon2Permutation(state);
}
const linkHex = state[0].toString();
console.log('Link:', linkHex);
await api.destroy();

// --- Pad arrays ---
function padArray(arr, len) {
  const result = new Array(len).fill(0);
  for (let i = 0; i < arr.length; i++) result[i] = arr[i];
  return result;
}

// --- Prepare inputs ---
const inputs = {
  pub_key_x: Array.from(pubKeyX),
  pub_key_y: Array.from(pubKeyY),
  signature: Array.from(signature),
  authenticator_data: padArray(authenticatorData, 128),
  auth_data_len: authenticatorData.length,
  client_data_json: padArray(clientDataBytes, 256),
  client_data_json_len: clientDataBytes.length,
  link_blind: linkBlind.toString(),
  challenge: Array.from(challenge),
  link: linkHex,
};

// --- Execute, prove, verify ---
console.log('Executing circuit...');
const noir = new Noir(circuit);
const { witness } = await noir.execute(inputs);
console.log('Witness computed.');

console.log('Generating proof...');
const backend = new UltraHonkBackend(circuit.bytecode);
const proof = await backend.generateProof(witness);
console.log(`Proof generated (${proof.proof.length} bytes, ${proof.publicInputs.length} public inputs)`);

console.log('Verifying proof...');
const valid = await backend.verifyProof(proof);
console.log('Proof valid:', valid);

await backend.destroy();
process.exit(valid ? 0 : 1);
