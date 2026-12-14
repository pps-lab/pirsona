import { Fr } from '@aztec/bb.js';

const BN254_FIELD_MODULUS =
  21888242871839275222246405745257275088548364400416034343698204186575808495617n;
const P256_ORDER = BigInt('0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551');
const HALF_P256_ORDER = P256_ORDER / 2n;

export const MAX_AUTH_DATA_LENGTH = 128;
export const MAX_CLIENT_DATA_LENGTH = 256;

const sha256 = async bytes => new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));

/**
 * Generate a P-256 key pair with WebCrypto and sign a synthetic WebAuthn
 * assertion with it. Mirrors the node benchmark so the two are comparable;
 * no authenticator, no user gesture, so it can run unattended.
 */
export async function synthesizeAssertion() {
  const keyPair = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' },
    true,
    ['sign', 'verify'],
  );
  const uncompressed = new Uint8Array(await crypto.subtle.exportKey('raw', keyPair.publicKey));

  const challenge = crypto.getRandomValues(new Uint8Array(32));
  const clientData = new TextEncoder().encode(
    JSON.stringify({
      type: 'webauthn.get',
      challenge: base64url(challenge),
      origin: location.origin,
      crossOrigin: false,
    }),
  );

  const rpIdHash = await sha256(new TextEncoder().encode(location.hostname));
  const authenticatorData = new Uint8Array(37);
  authenticatorData.set(rpIdHash, 0);
  authenticatorData[32] = 0x05; // user present + user verified
  new DataView(authenticatorData.buffer).setUint32(33, 1, false); // signature counter

  const clientDataHash = await sha256(clientData);
  const signedData = concat(authenticatorData, clientDataHash);
  const signature = new Uint8Array(
    await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, keyPair.privateKey, signedData),
  );

  return {
    pubKeyX: uncompressed.slice(1, 33),
    pubKeyY: uncompressed.slice(33, 65),
    signature, // WebCrypto returns IEEE-P1363 r||s already
    authenticatorData,
    clientDataJSON: clientData,
    challenge,
  };
}

/** Create a passkey on this device. Requires a user gesture and a secure context. */
export async function registerPasskey(username = 'pirsona-demo') {
  const credential = await navigator.credentials.create({
    publicKey: {
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      rp: { name: 'Pirsona browser prover', id: location.hostname },
      user: { id: crypto.getRandomValues(new Uint8Array(16)), name: username, displayName: username },
      pubKeyCredParams: [{ type: 'public-key', alg: -7 }], // ES256 only; the circuit is P-256
      authenticatorSelection: { userVerification: 'required', residentKey: 'discouraged' },
      timeout: 60_000,
    },
  });

  const spki = new Uint8Array(credential.response.getPublicKey());
  const uncompressed = spki.slice(spki.length - 65);
  if (uncompressed[0] !== 0x04) throw new Error('Authenticator did not return an uncompressed P-256 key');

  return {
    credentialId: new Uint8Array(credential.rawId),
    pubKeyX: uncompressed.slice(1, 33),
    pubKeyY: uncompressed.slice(33, 65),
  };
}

/** Authenticate with a previously registered passkey over a fresh 32-byte challenge. */
export async function assertWithPasskey({ credentialId, pubKeyX, pubKeyY }) {
  const challenge = crypto.getRandomValues(new Uint8Array(32));
  const assertion = await navigator.credentials.get({
    publicKey: {
      challenge,
      rpId: location.hostname,
      allowCredentials: [{ type: 'public-key', id: credentialId }],
      userVerification: 'required',
      timeout: 60_000,
    },
  });

  return {
    pubKeyX,
    pubKeyY,
    signature: derToRawSignature(new Uint8Array(assertion.response.signature)),
    authenticatorData: new Uint8Array(assertion.response.authenticatorData),
    clientDataJSON: new Uint8Array(assertion.response.clientDataJSON),
    challenge,
  };
}

/** Fresh blinding for the link that joins the two proofs. */
export function randomFieldElement() {
  return new Fr(BigInt('0x' + hex(crypto.getRandomValues(new Uint8Array(31)))));
}

/**
 * Turn a WebAuthn assertion into the witness both circuits consume, including
 * the key's leaf (its Poseidon2 commitment), the blinded link H_link(leaf, blind)
 * that both proofs publish, and a synthetic Merkle path.
 *
 * The blind can be supplied so that several tree heights share one link: the
 * signature circuit does not take the Merkle path at all, so with a fixed
 * link its proof is identical across every height.
 */
export async function buildCircuitInputs(api, assertion, merklePathLength, linkBlind = randomFieldElement()) {
  const { pubKeyX, pubKeyY, authenticatorData, clientDataJSON, challenge } = assertion;
  const signature = normalizeLowS(assertion.signature);

  if (authenticatorData.length > MAX_AUTH_DATA_LENGTH) {
    throw new Error(`authenticatorData is ${authenticatorData.length} bytes; circuit allows ${MAX_AUTH_DATA_LENGTH}`);
  }
  if (clientDataJSON.length > MAX_CLIENT_DATA_LENGTH) {
    throw new Error(`clientDataJSON is ${clientDataJSON.length} bytes; circuit allows ${MAX_CLIENT_DATA_LENGTH}`);
  }

  if (authenticatorData.length < 37 || (authenticatorData[32] & 0x05) !== 0x05) {
    throw new Error('authenticatorData does not have the user-present and user-verified flags set');
  }

  const clientDataString = new TextDecoder().decode(clientDataJSON);
  if (!clientDataString.startsWith(`{"type":"webauthn.get","challenge":"${base64url(challenge)}"`)) {
    throw new Error('clientDataJSON does not start with {"type":"webauthn.get","challenge":"<challenge>"');
  }

  const leaf = await keyCommitment(api, pubKeyX, pubKeyY);
  const link = await linkOf(api, leaf, linkBlind);

  const merklePath = Array.from({ length: merklePathLength }, (_, i) => new Fr(BigInt(i + 1)));
  const merklePathIndices = Array.from({ length: merklePathLength }, (_, i) => i % 2);
  let merkleRoot = leaf;
  for (let i = 0; i < merklePathLength; i++) {
    merkleRoot = merklePathIndices[i] === 0
      ? await hashTwo(api, merkleRoot, merklePath[i])
      : await hashTwo(api, merklePath[i], merkleRoot);
  }

  return {
    pub_key_x: Array.from(pubKeyX),
    pub_key_y: Array.from(pubKeyY),
    signature: Array.from(signature),
    authenticator_data: pad(authenticatorData, MAX_AUTH_DATA_LENGTH),
    auth_data_len: authenticatorData.length,
    client_data_json: pad(clientDataJSON, MAX_CLIENT_DATA_LENGTH),
    client_data_json_len: clientDataJSON.length,
    leaf: leaf.toString(),
    link_blind: linkBlind.toString(),
    merkle_path: merklePath.map(String),
    merkle_path_indices: merklePathIndices,
    challenge: Array.from(challenge),
    link: link.toString(),
    merkle_root: merkleRoot.toString(),
  };
}

/** Select the subset of the generated inputs a given circuit's ABI declares. */
export function inputsFor(circuit, generatedInputs) {
  const parameterNames = new Set(circuit.abi.parameters.map(parameter => parameter.name));
  return Object.fromEntries(
    Object.entries(generatedInputs).filter(([name]) => parameterNames.has(name)),
  );
}

const TAG_LINK = 1n; // domain tag of the link; commitments and tree nodes use 0

/** The circuits' Poseidon2 sponge, with a domain tag in the capacity. */
async function sponge(api, tag, inputs) {
  let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(tag)];
  for (const input of inputs) {
    state[0] = fieldAdd(state[0], input);
    state = await api.poseidon2Permutation(state);
  }
  return state[0];
}

/** The key's leaf in the tree. */
function keyCommitment(api, x, y) {
  return sponge(api, 0n, [...fieldLimbs(x), ...fieldLimbs(y)]);
}

/** The blinded link H_link(leaf, blind). */
function linkOf(api, leaf, blind) {
  return sponge(api, TAG_LINK, [leaf, blind]);
}

function hashTwo(api, left, right) {
  return sponge(api, 0n, [left, right]);
}

function fieldAdd(left, right) {
  return new Fr((BigInt(left.toString()) + BigInt(right.toString())) % BN254_FIELD_MODULUS);
}

function fieldLimbs(bytes) {
  let high = 0n;
  let low = 0n;
  for (let i = 0; i < 16; i++) high = high * 256n + BigInt(bytes[i]);
  for (let i = 16; i < 32; i++) low = low * 256n + BigInt(bytes[i]);
  return [high, low];
}

/** WebAuthn authenticators return DER; the circuit wants raw r||s. */
export function derToRawSignature(der) {
  let offset = 0;
  if (der[offset++] !== 0x30) throw new Error('Invalid DER signature');
  offset++; // total length
  if (der[offset++] !== 0x02) throw new Error('Invalid DER: expected integer tag for r');
  let r = der.slice(offset + 1, offset + 1 + der[offset]);
  offset += 1 + der[offset];
  if (der[offset++] !== 0x02) throw new Error('Invalid DER: expected integer tag for s');
  let s = der.slice(offset + 1, offset + 1 + der[offset]);
  if (r.length === 33 && r[0] === 0x00) r = r.slice(1);
  if (s.length === 33 && s[0] === 0x00) s = s.slice(1);

  const raw = new Uint8Array(64);
  raw.set(r, 32 - r.length);
  raw.set(s, 64 - s.length);
  return raw;
}

/** Barretenberg's P-256 verifier only accepts low-S signatures. */
export function normalizeLowS(rawSignature) {
  let s = BigInt('0x' + hex(rawSignature.subarray(32)));
  if (s <= HALF_P256_ORDER) return rawSignature;
  s = P256_ORDER - s;
  const normalized = new Uint8Array(64);
  normalized.set(rawSignature.subarray(0, 32), 0);
  normalized.set(bytes32(s), 32);
  return normalized;
}

function pad(value, length) {
  if (value.length > length) throw new Error(`Input length ${value.length} exceeds maximum ${length}`);
  return [...value, ...new Array(length - value.length).fill(0)];
}

function concat(...arrays) {
  const total = arrays.reduce((sum, array) => sum + array.length, 0);
  const result = new Uint8Array(total);
  let offset = 0;
  for (const array of arrays) {
    result.set(array, offset);
    offset += array.length;
  }
  return result;
}

function base64url(bytes) {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function hex(bytes) {
  return [...bytes].map(b => b.toString(16).padStart(2, '0')).join('');
}

function bytes32(value) {
  const result = new Uint8Array(32);
  for (let i = 31; i >= 0; i--) {
    result[i] = Number(value & 0xffn);
    value >>= 8n;
  }
  return result;
}
