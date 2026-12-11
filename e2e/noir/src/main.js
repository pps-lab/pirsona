// The two Noir (UltraHonk) proofs of the paper's appendix, generated in this browser: the signature
// proof and the accumulator proof, over a WebCrypto key or a real passkey. Prover only: the
// presence checks of the benchmark page use the Vega proofs, which the server verifies.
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

/**
 * A series of heights (runHeights) instead keeps a single barretenberg instance for the whole
 * series. Destroying an instance does not give its WebAssembly.Memory back: iOS Safari frees it
 * only on garbage collection, which does not happen between instances, nor across a reload of
 * the page. One instance per proof ran the iPhone out of memory at the sixth, the accumulator
 * proof of the second height. With one instance there is one heap, reused by every proof.
 */
let sharedApi = null;

/** Barretenberg for the inputs: the series' instance, or a fresh one torn down after. */
function withApi(label, threads, body) {
  if (!sharedApi) return withBackend(label, () => Barretenberg.new({ threads }), body);
  phase = label;
  return body(sharedApi);
}

/** An UltraHonk prover for a circuit: on the series' instance, or on a fresh one torn down after. */
async function withProver(label, bytecode, threads, body) {
  if (!sharedApi) return withBackend(label, () => new UltraHonkBackend(bytecode, { threads }), body);
  phase = label;
  const backend = new UltraHonkBackend(bytecode, { threads });
  // What UltraHonkBackend.instantiate() does, on the existing instance instead of a new one.
  await sharedApi.acirInitSRS(backend.acirUncompressedBytecode, false, true);
  backend.api = sharedApi;
  return body(backend);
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
    const summary = {
      prover: 'noir',
      mode,
      ...(await proveNoir({ mode, threads, iterations, verifyLocally, height })),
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
      write('  2. Close other tabs; mobile browsers cap total memory per tab, not per page.');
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
  const generated = await withApi('inputs', threads, async api => {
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
  const signature = await withProver(
    'signature proof', signatureCircuit.bytecode, threads,
    async backend => {
      const { ms, value } = await time('Signature proof (cold)', () => backend.generateProof(signatureWitness));
      timings.signatureProofColdMs = ms;
      timings.signatureProofMs = await measure(iterations, () => backend.generateProof(signatureWitness));
      return { proof: value, verificationKey: verifyLocally ? await backend.getVerificationKey() : null };
    },
  );

  // Phase 4: the accumulator proof, on its own, after the big one is gone.
  const accumulator = await withProver(
    'accumulator proof', accumulatorCircuit.bytecode, threads,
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

// --- A series of heights, without a click (scripts/proofs.js --prover noir, scripts/suite.js) ---
//
// Query: autostart=1 heights=20,22,24,26,28 iterations=10 threads=N device=NAME
//        report=1 (post the result to /bench/results), suite=ORIGIN&suiteJob=N (then back to the suite)
// One record per height, with the WebCrypto key, in the shape scripts/plots/gen_plot_data.py reads
// (prover "noir"). As on the Vega page, a reload in the middle (iOS Safari, short of memory) takes
// up the heights already measured from localStorage; `pageLoads` says how often that happened.
const SAVE_KEY = 'pirsona-noir-progress:' + location.pathname + location.search;
const resumable = params.get('report') === '1';
function loadProgress() {
  if (!resumable) return { done: [], pageLoads: 0 };
  try {
    const saved = JSON.parse(localStorage.getItem(SAVE_KEY) || 'null');
    if (saved && Array.isArray(saved.done)) return saved;
  } catch { /* start afresh */ }
  return { done: [], pageLoads: 0 };
}
function saveProgress(done, pageLoads) {
  if (resumable) try { localStorage.setItem(SAVE_KEY, JSON.stringify({ done, pageLoads })); } catch { /* storage off */ }
}

async function runHeights() {
  const heights = (params.get('heights') || HEIGHTS.join(',')).split(',').map(Number).filter(h => HEIGHTS.includes(h));
  const iterations = Number(params.get('iterations')) || 10;
  const threads = defaultThreads();
  const device = params.get('device');
  const progress = loadProgress();
  const pageLoads = progress.pageLoads + 1;
  const done = progress.done;
  saveProgress(done, pageLoads);
  let error = null;
  try {
    if (threads > 1 && !crossOriginIsolated) throw new Error('not cross-origin isolated, so barretenberg cannot use threads');
    phase = 'barretenberg';
    sharedApi = await Barretenberg.new({ threads });
    for (const height of heights) {
      if (done.some(r => r.merklePathLength === height)) continue;   // measured before a reload
      heightInput.value = String(height);
      let stayedVisible = document.visibilityState === 'visible';
      const track = () => { if (document.visibilityState !== 'visible') stayedVisible = false; };
      document.addEventListener('visibilitychange', track);
      try {
        const measured = await proveNoir({ mode: 'synthetic', threads, iterations, verifyLocally: shouldVerify(), height });
        done.push({
          prover: 'noir', ...(device ? { device } : {}), mode: 'synthetic', ...measured,
          crossOriginIsolated, stayedVisible, hardwareConcurrency: navigator.hardwareConcurrency,
          userAgent: navigator.userAgent, date: new Date().toISOString(),
        });
      } finally {
        document.removeEventListener('visibilitychange', track);
      }
      saveProgress(done, pageLoads);
      results.textContent = JSON.stringify(done, null, 2);
    }
    write(`Series done: ${heights.length} height(s), ${iterations} proofs each.`);
  } catch (e) {
    error = `${phase}: ${e?.message ?? e}`;
    write(`ERROR: ${error}`);
  } finally {
    if (sharedApi) await sharedApi.destroy().catch(() => {});
    sharedApi = null;
  }
  console.log('[bench-noir] ' + JSON.stringify({ results: done, error }));
  if (params.get('report') === '1') await reportSeries({ results: done, error, pageLoads });
}

async function reportSeries(body) {
  const res = await fetch('/bench/results', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).catch(() => null);
  if (!res?.ok) { write('Could not send the results to the server.'); return; }
  try { localStorage.removeItem(SAVE_KEY); } catch { /* nothing kept */ }
  const suite = params.get('suite');
  if (suite) {
    write('Results sent; back to the suite…');
    await new Promise(resolve => setTimeout(resolve, 1500));
    location.href = `${suite}/?after=${encodeURIComponent(params.get('suiteJob') || '')}`;
  } else {
    write('Results sent to the server.');
  }
}

async function keepAwake() {
  try { await navigator.wakeLock?.request('screen'); } catch { /* not supported */ }
}

copyButton.addEventListener('click', copyResults);
results.addEventListener('click', selectResults);
document.querySelector('#run-synthetic').addEventListener('click', () => run('synthetic'));
document.querySelector('#run-passkey').addEventListener('click', () => run('passkey'));
window.__runPirsona = run;
reportEnvironment();
if (params.get('report') === '1') keepAwake();
if (params.get('autostart') === '1') runHeights();
