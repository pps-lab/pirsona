import { Noir } from '@noir-lang/noir_js';
import { UltraHonkBackend, Barretenberg, Fr } from '@aztec/bb.js';
import { derToRawSignature, normalizeLowS, padArray } from './utils.js';

// Circuit constants (must match webauthn.nr)
const MAX_AUTH_DATA_LEN = 128;
const MAX_CLIENT_DATA_LEN = 256;

const BN254_FIELD_MODULUS =
  21888242871839275222246405745257275088548364400416034343698204186575808495617n;

/** A fresh 31-byte field element, as a hex string. */
function randomFieldElement(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(31));
  return '0x' + Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
}

export interface WebAuthnData {
  // Raw P-256 public key coordinates (32 bytes each)
  pubKeyX: Uint8Array;
  pubKeyY: Uint8Array;
  // Signature: either DER-encoded (from browser) or raw 64-byte r||s
  signature: Uint8Array;
  signatureFormat: 'der' | 'raw';
  // Raw bytes from navigator.credentials.get() response
  authenticatorData: Uint8Array;
  clientDataJSON: Uint8Array;
  // The raw 32-byte challenge that was sent to the authenticator
  challenge: Uint8Array;
}

export interface ProofResult {
  proof: Uint8Array;
  publicInputs: string[];
}

export class PirsonaProver {
  private noir: Noir | null = null;
  private backend: UltraHonkBackend | null = null;
  private api: Barretenberg | null = null;
  private circuit: any;

  constructor(circuit: any) {
    this.circuit = circuit;
  }

  async init(): Promise<void> {
    this.noir = new Noir(this.circuit);
    this.backend = new UltraHonkBackend(this.circuit.bytecode);
    this.api = await Barretenberg.new();
  }

  /**
   * Compute the Poseidon2 key commitment for a P-256 public key: its leaf in the tree.
   * Matches the circuit's sponge construction in utils.nr.
   */
  async computeKeyCommitment(pubKeyX: Uint8Array, pubKeyY: Uint8Array): Promise<string> {
    if (!this.api) throw new Error('Prover not initialized. Call init() first.');

    const [xHi, xLo] = bytes32ToFieldLimbs(pubKeyX);
    const [yHi, yLo] = bytes32ToFieldLimbs(pubKeyY);
    const inputs = [new Fr(xHi), new Fr(xLo), new Fr(yHi), new Fr(yLo)];

    // Rate-1 sponge matching utils.nr:
    // state = [0,0,0,0]; for each input: state[0] += input; state = permutation(state, 4)
    let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(0n)];
    for (const input of inputs) {
      const sum = BigInt(state[0].toString()) + BigInt(input.toString());
      state[0] = new Fr(sum);
      state = await this.api.poseidon2Permutation(state);
    }

    return state[0].toString();
  }

  /**
   * Compute the blinded link H_link(leaf, blind) that the signature and accumulator
   * proofs both publish. Matches compute_link in utils.nr (domain tag 1 in the capacity).
   */
  async computeLink(leaf: string, blind: string): Promise<string> {
    if (!this.api) throw new Error('Prover not initialized. Call init() first.');

    let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(1n)];
    for (const input of [leaf, blind]) {
      state[0] = new Fr((BigInt(state[0].toString()) + BigInt(input)) % BN254_FIELD_MODULUS);
      state = await this.api.poseidon2Permutation(state);
    }
    return state[0].toString();
  }

  /**
   * Generate a ZK proof from WebAuthn authentication data.
   *
   * The proof demonstrates a valid signature, made with user presence and verification,
   * under the key inside the blinded link, without revealing the key or signature.
   * `linkBlind` is the blinding shared with the accumulator proof (fresh by default).
   */
  async prove(data: WebAuthnData, linkBlind: string = randomFieldElement()): Promise<ProofResult> {
    if (!this.noir || !this.backend) {
      throw new Error('Prover not initialized. Call init() first.');
    }

    // Compute the key's leaf and its blinded link
    const leaf = await this.computeKeyCommitment(data.pubKeyX, data.pubKeyY);
    const link = await this.computeLink(leaf, linkBlind);

    // Prepare signature: DER decode if needed, then low-S normalize
    let rawSig: Uint8Array;
    if (data.signatureFormat === 'der') {
      rawSig = derToRawSignature(data.signature);
    } else {
      rawSig = data.signature;
    }
    rawSig = normalizeLowS(rawSig);

    // The circuit reads the challenge at a fixed position: right after the fixed prefix.
    const clientDataStr = new TextDecoder().decode(data.clientDataJSON);
    const challengeB64 = uint8ArrayToBase64Url(data.challenge);
    if (!clientDataStr.startsWith(`{"type":"webauthn.get","challenge":"${challengeB64}"`)) {
      throw new Error('clientDataJSON does not start with {"type":"webauthn.get","challenge":"<challenge>"');
    }

    // Prepare circuit inputs
    const inputs = {
      pub_key_x: Array.from(data.pubKeyX),
      pub_key_y: Array.from(data.pubKeyY),
      signature: Array.from(rawSig),
      authenticator_data: padArray(data.authenticatorData, MAX_AUTH_DATA_LEN),
      auth_data_len: data.authenticatorData.length,
      client_data_json: padArray(data.clientDataJSON, MAX_CLIENT_DATA_LEN),
      client_data_json_len: data.clientDataJSON.length,
      link_blind: linkBlind,
      challenge: Array.from(data.challenge),
      link,
    };

    // Execute circuit to compute witness
    const { witness } = await this.noir.execute(inputs);

    // Generate proof
    const proof = await this.backend.generateProof(witness);

    return {
      proof: proof.proof,
      publicInputs: proof.publicInputs,
    };
  }

  /**
   * Verify a proof locally.
   */
  async verify(proofResult: ProofResult): Promise<boolean> {
    if (!this.backend) {
      throw new Error('Prover not initialized. Call init() first.');
    }
    return this.backend.verifyProof({
      proof: proofResult.proof,
      publicInputs: proofResult.publicInputs,
    });
  }

  async destroy(): Promise<void> {
    if (this.backend) await this.backend.destroy();
    if (this.api) await this.api.destroy();
    this.backend = null;
    this.noir = null;
    this.api = null;
  }
}

function bytes32ToFieldLimbs(bytes: Uint8Array): [bigint, bigint] {
  let hi = 0n;
  let lo = 0n;
  for (let i = 0; i < 16; i++) hi = hi * 256n + BigInt(bytes[i]);
  for (let i = 16; i < 32; i++) lo = lo * 256n + BigInt(bytes[i]);
  return [hi, lo];
}

function uint8ArrayToBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (const b of bytes) {
    binary += String.fromCharCode(b);
  }
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
