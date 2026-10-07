import { Noir } from '@noir-lang/noir_js';
import { Barretenberg, BarretenbergVerifier, UltraHonkBackend } from '@aztec/bb.js';
import { seedCrsFromSameOrigin } from './crs.js';
import {
  assertWithPasskey,
  buildCircuitInputs,
  inputsFor,
  registerPasskey,
  synthesizeAssertion,
} from './inputs.js';

// Compiled accumulator circuits available as static assets. The signature
// circuit is byte-identical at every height, so there is only one of those.
const HEIGHTS = [20, 22, 24, 26, 28];
// Points the signature circuit needs: 2^17 subgroup + 1.
const CRS_POINTS = 2 ** 17 + 1;

const log = document.querySelector('#log');
const results = document.querySelector('#results');
const threadsInput = document.querySelector('#threads');
const iterationsInput = document.querySelector('#iterations');
const verifyInput = document.querySelector('#verify');
const heightInput = document.querySelector('#height');
const proverInput = document.querySelector('#prover');
const copyButton = document.querySelector('#copy-results');

// Everything written to the log, kept so a run can be copied off a phone as a
// single self-contained payload. On a failed run this is the useful half.
const logLines = [];
let lastPayload = null;

const params = new URLSearchParams(location.search);
let passkey = null;
let phase = 'startup';

function write(message) {
  logLines.push(message);
  const line = document.createElement('div');
  line.textContent = message;
  log.append(line);
  log.scrollTop = log.scrollHeight;
  console.log(`[pirsona] ${message}`);
}

function defaultThreads() {
  const requested = Number(params.get('threads'));
  if (Number.isInteger(requested) && requested >= 1) return Math.min(requested, 32);
  // Phones report few cores and have a hard per-tab memory ceiling; every
  // worker adds a stack and scheduling pressure inside the same WASM heap.
  const cores = navigator.hardwareConcurrency ?? 1;
  return Math.min(cores, isMobile() ? 4 : 8);
}

function selectedHeight() {
  return Number(heightInput.value);
}

function shouldVerify() {
  const requested = params.get('verify');
  if (requested !== null) return requested !== '0';
  // Verifying is a demo convenience, not part of the protocol: the relying
  // party holds the verification keys and verifies. It costs another
  // barretenberg instance plus its own SRS, which is what tips phones over.
  return !isMobile();
}

function isMobile() {
  return /iPhone|iPad|iPod|Android/.test(navigator.userAgent) ||
    (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
}

function reportEnvironment() {
  threadsInput.value = defaultThreads();
  write(`crossOriginIsolated: ${crossOriginIsolated}`);
  write(`SharedArrayBuffer: ${typeof SharedArrayBuffer !== 'undefined'}`);
  write(`hardwareConcurrency: ${navigator.hardwareConcurrency}; mobile: ${isMobile()}`);
  if (navigator.deviceMemory) write(`deviceMemory: ~${navigator.deviceMemory} GB`);
  if (!crossOriginIsolated) {
    write('Not cross-origin isolated: single-threaded WASM, non-shared memory (~4x slower, but the smallest footprint).');
  }
  if (document.visibilityState !== 'visible') {
    write('WARNING: this tab is in the background; browsers throttle it ~5x.');
  }
  verifyInput.checked = shouldVerify();

  for (const height of HEIGHTS) {
    const option = document.createElement('option');
    option.value = String(height);
    option.textContent = String(height);
    heightInput.append(option);
  }
  const requested = Number(params.get('height'));
  heightInput.value = String(HEIGHTS.includes(requested) ? requested : HEIGHTS[0]);
  if (params.get('prover') === 'vega') proverInput.value = 'vega';
}

async function time(label, operation) {
  const start = performance.now();
  const value = await operation();
  const ms = performance.now() - start;
  write(`${label}: ${ms.toFixed(0)} ms`);
  return { ms, value };
}

/**
 * Every barretenberg instance carries its own compiled 13 MB WASM module, its
 * own WebAssembly.Memory and its own worker pool, so this runs strictly one at
 * a time and tears each one down before opening the next. Desktop only pays
 * some re-instantiation for that; phones cannot afford to stack them.
 */
async function withBackend(label, create, body) {
  phase = label;
  const instance = await create();
  try {
    return await body(instance);
  } finally {
    await instance.destroy();
  }
}

async function run(mode) {
  results.textContent = '';
  const threads = Number(threadsInput.value);
  const iterations = Number(iterationsInput.value);
  const verifyLocally = verifyInput.checked;
  const height = selectedHeight();
  phase = 'startup';

  // A backgrounded tab gets a deprioritized renderer, which costs ~5x on the
  // signature proof. Record it so a slow result is never a mystery.
  let stayedVisible = document.visibilityState === 'visible';
  const trackVisibility = () => {
    if (document.visibilityState !== 'visible') stayedVisible = false;
  };
  document.addEventListener('visibilitychange', trackVisibility);

  try {
    const prover = proverInput.value;
    const summary = {
      prover,
      mode,
      ...(prover === 'vega'
        ? await proveVega({ mode, threads, iterations, height })
        : await proveNoir({ mode, threads, iterations, verifyLocally, height })),
      crossOriginIsolated,
      stayedVisible,
      hardwareConcurrency: navigator.hardwareConcurrency,
      userAgent: navigator.userAgent,
    };

    results.textContent = JSON.stringify(summary, null, 2);
    window.__pirsona = summary;
    if (!stayedVisible) write('NOTE: the tab was backgrounded during the run; these timings are throttled.');
  } catch (error) {
    const message = String(error?.message ?? error);
    write(`ERROR during "${phase}": ${message}`);
    if (/memory|allocat|OOM/i.test(message) && phase === 'verification') {
      write('Both proofs were generated; only local verification ran out of memory.');
      write('Untick "verify here" — the relying party verifies, so nothing is lost.');
    } else if (/memory|allocat|OOM/i.test(message)) {
      write('That looks like an out-of-memory failure. Things to try, cheapest first:');
      write('  1. ?threads=2 or ?threads=1 — each worker adds stack and scheduling pressure.');
      write('  2. ?st=1 — drops cross-origin isolation, so the WASM heap is non-shared and');
      write('     does not have to reserve its maximum up front. Slower, smallest footprint.');
      write('  3. Close other tabs; mobile browsers cap total memory per tab, not per page.');
    }
    console.error(error);
    window.__pirsona = { error: message, phase, threads, crossOriginIsolated };
  } finally {
    document.removeEventListener('visibilitychange', trackVisibility);
    lastPayload = { ...(window.__pirsona ?? {}), log: [...logLines] };
    window.__pirsonaPayload = lastPayload;
    copyButton.disabled = false;
  }
}

/** Both UltraHonk proofs (signature, then accumulator) with barretenberg. */
async function proveNoir({ mode, threads, iterations, verifyLocally, height }) {
  const timings = {};
  write(`Merkle path length ${height}, ${threads} thread(s), ${iterations} measured iteration(s).`);
  phase = 'assertion';
  const assertion = mode === 'passkey' ? await usePasskey() : await useSyntheticKey();

  phase = 'circuits';
  const [signatureCircuit, accumulatorCircuit] = await Promise.all([
    fetch('circuits/signature_circuit.json').then(response => response.json()),
    fetch(`circuits/accumulator_circuit_h_${height}.json`).then(response => response.json()),
  ]);
  const declared = accumulatorCircuit.abi.parameters
    .find(parameter => parameter.name === 'merkle_path')?.type?.length;
  if (declared !== height) {
    throw new Error(`accumulator circuit declares merkle_path ${declared}, expected ${height}`);
  }

  phase = 'crs';
  ({ ms: timings.crsMs } = await time('CRS ready', () =>
    seedCrsFromSameOrigin({ points: CRS_POINTS, onProgress: write })));

  // Phase 1: the Poseidon2 commitment and Merkle root need a barretenberg
  // instance, but only briefly. Release it before any proving starts.
  const generated = await withBackend('inputs', () => Barretenberg.new({ threads }), async api => {
    const { value } = await time('Inputs + Poseidon2 commitment', () =>
      buildCircuitInputs(api, assertion, height));
    return value;
  });
  const signatureInputs = inputsFor(signatureCircuit, generated);
  const accumulatorInputs = inputsFor(accumulatorCircuit, generated);

  // Phase 2: witness generation is pure ACVM WASM; no barretenberg involved.
  phase = 'witness';
  const signatureNoir = new Noir(signatureCircuit);
  const accumulatorNoir = new Noir(accumulatorCircuit);
  const { value: signatureWitness } = await time('Signature witness (cold)', async () =>
    (await signatureNoir.execute(signatureInputs)).witness);
  const { value: accumulatorWitness } = await time('Accumulator witness (cold)', async () =>
    (await accumulatorNoir.execute(accumulatorInputs)).witness);
  timings.signatureWitnessMs = await measure(iterations, () => signatureNoir.execute(signatureInputs));
  timings.accumulatorWitnessMs = await measure(iterations, () => accumulatorNoir.execute(accumulatorInputs));

  // Phase 3: the signature proof. This is the memory high-water mark of the
  // whole run: ~431 MiB of WASM heap at a 2^17 circuit size.
  const signature = await withBackend(
    'signature proof',
    () => new UltraHonkBackend(signatureCircuit.bytecode, { threads }),
    async backend => {
      const { ms, value } = await time('Signature proof (cold)', () => backend.generateProof(signatureWitness));
      timings.signatureProofColdMs = ms;
      timings.signatureProofMs = await measure(iterations, () => backend.generateProof(signatureWitness));
      return { proof: value, verificationKey: verifyLocally ? await backend.getVerificationKey() : null };
    },
  );

  // Phase 4: the accumulator proof, on its own, after the big one is gone.
  const accumulator = await withBackend(
    'accumulator proof',
    () => new UltraHonkBackend(accumulatorCircuit.bytecode, { threads }),
    async backend => {
      const { value } = await time('Accumulator proof (cold)', () => backend.generateProof(accumulatorWitness));
      timings.accumulatorProofMs = await measure(iterations, () => backend.generateProof(accumulatorWitness));
      return { proof: value, verificationKey: verifyLocally ? await backend.getVerificationKey() : null };
    },
  );

  // Phase 5: verification, with the keys derived above. Rebuilding them from
  // bytecode per call would cost far more than the verification itself.
  if (!verifyLocally) {
    write('Verification skipped: the relying party verifies, not the prover.');
  } else await withBackend('verification', async () => new BarretenbergVerifier({ threads }), async verifier => {
    const verified = await Promise.all([
      verifier.verifyUltraHonkProof(signature.proof, signature.verificationKey),
      verifier.verifyUltraHonkProof(accumulator.proof, accumulator.verificationKey),
    ]);
    if (!verified.every(Boolean)) throw new Error('Proof did not verify');
    timings.verificationMs = await measure(iterations, () => Promise.all([
      verifier.verifyUltraHonkProof(signature.proof, signature.verificationKey),
      verifier.verifyUltraHonkProof(accumulator.proof, accumulator.verificationKey),
    ]));
  });

  write(verifyLocally
    ? 'Done. Both proofs verified in-browser.'
    : 'Done. Both proofs generated in-browser (not verified here).');
  return {
    threads,
    iterations,
    merklePathLength: height,
    ...timings,
    signatureProofBytes: signature.proof.proof.length,
    accumulatorProofBytes: accumulator.proof.proof.length,
    proofBytes: signature.proof.proof.length + accumulator.proof.proof.length,
    publicInputs: signature.proof.publicInputs.length + accumulator.proof.publicInputs.length,
    verified: verifyLocally ? true : 'skipped',
  };
}

/**
 * Vega (../vega, the pps-lab/vega-passkeys submodule) for the same assertion. By default
 * the split pair, mirroring the Noir signature + accumulator proofs and linked by a
 * blinded commitment; `?vega=combined` proves the single statement verena.se uses.
 * With threads > 1 on a cross-origin-isolated page it loads the multithreaded build.
 * Witness generation happens inside prove, so it is part of the proof time.
 * Verification is not timed here: the relying party verifies natively
 * (vega/core/examples/bench_split.rs), which is where the tables take it from.
 */
async function proveVega({ mode, threads: requestedThreads, iterations, height }) {
  const form = params.get('vega') === 'combined' ? 'combined' : 'split';
  const timings = {};
  write(`Vega (${form}), Merkle path length ${height}, ${iterations} measured iteration(s).`);
  phase = 'assertion';
  const assertion = mode === 'passkey' ? await usePasskey() : await useSyntheticKey();

  const worker = new VegaWorker();
  try {
    phase = 'vega wasm';
    const loaded = await worker.call('load', { threads: requestedThreads });
    timings.wasmLoadMs = loaded.ms;
    const threads = loaded.threads;
    write(`Vega wasm loaded (${threads > 1 ? `multithreaded, ${threads} threads` : 'single-threaded'}): ${timings.wasmLoadMs.toFixed(0)} ms`);
    phase = 'vega setup';
    const setup = await worker.call('setup', { depth: height, form });
    timings.setupMs = setup.ms;
    if (form === 'split') Object.assign(timings, { signatureSetupMs: setup.signatureMs, accumulatorSetupMs: setup.accumulatorMs });
    write(`Prover keys (transparent setup, h=${height}): ${setup.ms.toFixed(0)} ms`);

    phase = 'inputs';
    const { inputs, root, ms: inputsMs } = await worker.call('inputs', { assertion, depth: height });
    write(`Inputs + Poseidon commitment and root: ${inputsMs.toFixed(0)} ms`);

    let proofs;
    if (form === 'combined') {
      phase = 'vega proof';
      const cold = await worker.call('prove', { inputs });
      timings.proofColdMs = cold.ms;
      if (cold.publicValues[2] !== root) throw new Error('Vega proof exposes an unexpected Merkle root');
      timings.proofMs = await sample(iterations, async () => (await worker.call('prove', { inputs })).ms);
      write(`Vega proof: cold ${cold.ms.toFixed(0)} ms, median ${timings.proofMs.median.toFixed(0)} ms`);
      proofs = { proofBytes: cold.proof.length, publicInputs: cold.publicValues.length };
    } else {
      const blind = randomBlind();
      phase = 'signature proof';
      const sig = await worker.call('proveSignature', { inputs, blind });
      timings.signatureProofColdMs = sig.ms;
      timings.signatureProofMs = await sample(iterations, async () =>
        (await worker.call('proveSignature', { inputs, blind })).ms);
      write(`Signature proof: cold ${sig.ms.toFixed(0)} ms, median ${timings.signatureProofMs.median.toFixed(0)} ms`);
      phase = 'accumulator proof';
      const acc = await worker.call('proveAccumulator', { inputs, blind });
      timings.accumulatorProofColdMs = acc.ms;
      timings.accumulatorProofMs = await sample(iterations, async () =>
        (await worker.call('proveAccumulator', { inputs, blind })).ms);
      write(`Accumulator proof: cold ${acc.ms.toFixed(0)} ms, median ${timings.accumulatorProofMs.median.toFixed(0)} ms`);
      // Public values [hi, lo, link] and [link, root]: the halves must share the link.
      if (sig.publicValues[2] !== acc.publicValues[0]) throw new Error('Split proofs do not share their link');
      if (acc.publicValues[1] !== root) throw new Error('Accumulator proof exposes an unexpected Merkle root');
      proofs = {
        signatureProofBytes: sig.proof.length,
        accumulatorProofBytes: acc.proof.length,
        proofBytes: sig.proof.length + acc.proof.length,
        publicInputs: sig.publicValues.length + acc.publicValues.length,
      };
    }

    write('Done. Verification is measured natively (vega/core/examples/bench_split.rs).');
    return { vegaForm: form, threads, iterations, merklePathLength: height, ...timings, ...proofs, verified: 'native' };
  } finally {
    worker.terminate();
  }
}

/** A random field element below 2^248, as 0x-hex, for the split proofs' link. */
function randomBlind() {
  const bytes = crypto.getRandomValues(new Uint8Array(31));
  return '0x' + [...bytes].map(b => b.toString(16).padStart(2, '0')).join('');
}

class VegaWorker {
  constructor() {
    this.worker = new Worker(new URL('./vega-worker.js', import.meta.url), { type: 'module' });
    this.pending = new Map();
    this.nextId = 0;
    this.worker.onmessage = ({ data }) => {
      const request = this.pending.get(data.id);
      this.pending.delete(data.id);
      if (data.ok) request?.resolve(data.result);
      else request?.reject(new Error(data.error));
    };
    this.worker.onerror = event => {
      for (const request of this.pending.values()) request.reject(new Error(event.message || 'Vega worker failed'));
      this.pending.clear();
    };
  }

  call(type, args = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.worker.postMessage({ id, type, ...args });
    });
  }

  terminate() {
    this.worker.terminate();
  }
}

async function copyResults() {
  const text = JSON.stringify(lastPayload, null, 2);
  const label = copyButton.textContent;
  try {
    // Needs a secure context; the deployed site is HTTPS. The textarea path
    // covers older WebKit and any plain-http local testing.
    if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(text);
    else fallbackCopy(text);
    copyButton.textContent = 'Copied';
  } catch {
    try {
      fallbackCopy(text);
      copyButton.textContent = 'Copied';
    } catch {
      copyButton.textContent = 'Copy failed - select the JSON manually';
    }
  }
  setTimeout(() => { copyButton.textContent = label; }, 2000);
}

function fallbackCopy(text) {
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.setAttribute('readonly', '');
  textarea.style.position = 'fixed';
  textarea.style.opacity = '0';
  document.body.append(textarea);
  textarea.select();
  textarea.setSelectionRange(0, text.length); // iOS ignores select() alone
  const copied = document.execCommand('copy');
  textarea.remove();
  if (!copied) throw new Error('execCommand copy rejected');
}

/** Tap the results block to select all of it, for manual copy on touch. */
function selectResults() {
  const range = document.createRange();
  range.selectNodeContents(results);
  const selection = getSelection();
  selection.removeAllRanges();
  selection.addRange(range);
}

async function useSyntheticKey() {
  write('Generating a P-256 key with WebCrypto and signing a synthetic WebAuthn assertion...');
  return synthesizeAssertion();
}

async function usePasskey() {
  if (!passkey) {
    write('Creating a passkey (this needs Touch ID / Face ID / Windows Hello)...');
    passkey = await registerPasskey();
    write('Passkey created.');
  }
  write('Requesting an assertion from the passkey...');
  return assertWithPasskey(passkey);
}

async function measure(iterations, operation) {
  return sample(iterations, async () => {
    const start = performance.now();
    await operation();
    return performance.now() - start;
  });
}

/** Like measure(), but the operation reports its own duration (e.g. timed in a worker). */
async function sample(iterations, operation) {
  const samples = [];
  for (let i = 0; i < iterations; i++) samples.push(await operation());
  const sorted = [...samples].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return {
    mean: samples.reduce((sum, value) => sum + value, 0) / samples.length,
    median: sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2,
    min: sorted[0],
    max: sorted.at(-1),
    samples,
  };
}

copyButton.addEventListener('click', copyResults);
results.addEventListener('click', selectResults);
document.querySelector('#run-synthetic').addEventListener('click', () => run('synthetic'));
document.querySelector('#run-passkey').addEventListener('click', () => run('passkey'));
window.__runPirsona = run;
reportEnvironment();
