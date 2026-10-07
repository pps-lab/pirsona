// Vega prover in a module worker, so a ~1 s single-threaded prove does not freeze the
// page (and its log) while it runs. Same split as the proof-of-person widget.
import init, { commitment, initProver, initVerifier, merkleNode, prove, verify } from '../vega-pkg/pop_vega.js';

let ready = null;

const handlers = {
  async load() {
    const start = performance.now();
    await (ready ??= init());
    return { ms: performance.now() - start };
  },

  /** Transparent setup: derives the prover key for this Merkle depth from the circuit. */
  async setup({ depth }) {
    await ready;
    const start = performance.now();
    initProver(depth);
    return { ms: performance.now() - start };
  },

  /**
   * The Vega witness for an assertion: key commitment and a synthetic Merkle path of
   * the requested depth, mirroring inputs.js for the Noir circuits. Poseidon here is
   * over the P-256 base field, so it has to run through the circuit's own wasm.
   */
  async inputs({ assertion, depth }) {
    await ready;
    const start = performance.now();
    const pathElements = Array.from({ length: depth }, (_, i) => '0x' + (i + 1).toString(16).padStart(64, '0'));
    const pathIndices = Array.from({ length: depth }, (_, i) => i % 2);
    let root = commitment(assertion.pubKeyX, assertion.pubKeyY);
    for (let i = 0; i < depth; i++) {
      root = pathIndices[i] === 0 ? merkleNode(root, pathElements[i]) : merkleNode(pathElements[i], root);
    }
    const inputs = {
      authenticatorData: base64url(assertion.authenticatorData),
      clientDataJson: base64url(assertion.clientDataJSON),
      signature: base64url(assertion.signature),
      pubKeyX: base64url(assertion.pubKeyX),
      pubKeyY: base64url(assertion.pubKeyY),
      challenge: base64url(assertion.challenge),
      pathElements,
      pathIndices,
    };
    return { ms: performance.now() - start, inputs, root };
  },

  /** Witness generation (synthesis) is part of Vega's prove; there is no separate step. */
  async prove({ inputs }) {
    await ready;
    const start = performance.now();
    const { proof, publicValues } = prove(inputs);
    return { ms: performance.now() - start, proof, publicValues };
  },

  async setupVerifier({ depth }) {
    await ready;
    const start = performance.now();
    initVerifier(depth);
    return { ms: performance.now() - start };
  },

  async verify({ proof, depth }) {
    await ready;
    const start = performance.now();
    const publicValues = verify(proof, depth);
    return { ms: performance.now() - start, publicValues };
  },
};

self.onmessage = async ({ data: { id, type, ...args } }) => {
  try {
    self.postMessage({ id, ok: true, result: await handlers[type](args) });
  } catch (error) {
    self.postMessage({ id, ok: false, error: String(error?.message ?? error) });
  }
};

function base64url(bytes) {
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
