// Vega prover in a module worker, so a prove does not freeze the page (and its log)
// while it runs. Same split as the proof-of-person widget.
//
// Two builds: vega-pkg (single-threaded, any page) and vega-pkg-mt (atomics + shared
// memory, rayon on a wasm-bindgen-rayon worker pool; needs cross-origin isolation).
let vega = null;
let ready = null;

const handlers = {
  async load({ threads }) {
    const start = performance.now();
    ready ??= (async () => {
      const multithreaded = threads > 1 && self.crossOriginIsolated;
      vega = multithreaded ? await import('../vega-pkg-mt/pop_vega.js') : await import('../vega-pkg/pop_vega.js');
      await vega.default();
      if (multithreaded) await vega.initThreadPool(threads);
      return multithreaded ? threads : 1;
    })();
    const threadsUsed = await ready;
    return { ms: performance.now() - start, threads: threadsUsed };
  },

  /**
   * Transparent setup: derives prover keys from the circuits. The combined proof's key
   * depends on the depth; of the split pair only the accumulator's does.
   */
  async setup({ depth, form }) {
    await ready;
    const start = performance.now();
    if (form === 'combined') {
      vega.initProver(depth);
      return { ms: performance.now() - start };
    }
    vega.initSignatureProver();
    const signatureMs = performance.now() - start;
    vega.initAccumulatorProver(depth);
    return { ms: performance.now() - start, signatureMs, accumulatorMs: performance.now() - start - signatureMs };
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
    let root = vega.commitment(assertion.pubKeyX, assertion.pubKeyY);
    for (let i = 0; i < depth; i++) {
      root = pathIndices[i] === 0 ? vega.merkleNode(root, pathElements[i]) : vega.merkleNode(pathElements[i], root);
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

  // Witness generation (synthesis) is part of Vega's prove; there is no separate step.
  async prove({ inputs }) {
    return timed(() => vega.prove(inputs));
  },

  /** Signature half of the split proof; `blind` links it to the accumulator half. */
  async proveSignature({ inputs, blind }) {
    return timed(() => vega.proveSignature(inputs, blind));
  },

  async proveAccumulator({ inputs, blind }) {
    return timed(() => vega.proveAccumulator(inputs, blind));
  },
};

self.onmessage = async ({ data: { id, type, ...args } }) => {
  try {
    self.postMessage({ id, ok: true, result: await handlers[type](args) });
  } catch (error) {
    self.postMessage({ id, ok: false, error: String(error?.message ?? error) });
  }
};

async function timed(prove) {
  await ready;
  const start = performance.now();
  const { proof, publicValues } = prove();
  return { ms: performance.now() - start, proof, publicValues };
}

function base64url(bytes) {
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
