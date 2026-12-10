// Vega verifier in a worker thread. Deriving a verifier key takes seconds (tens of seconds on
// a shared CPU) and each verify is CPU-bound, so neither may run on the server's event loop.
// Verifiers are keyed by circuit version (see the note in server.js): 2 is the combined proof,
// 3 the split proof (signature half + accumulator half), both at the tree depth in workerData.
// Protocol: parent → { id, proof: Uint8Array, circuit, accumulator?: Uint8Array }; worker →
// { ready, circuits: [{ circuit, ms }] } once, then { id, ok, publicValues | error }. Messages sent
// before the keys are ready queue up.
//
// The verifier is the native build of vega/node (N-API, `npm run build:vega-native`), the same
// Rust code the wasm module runs, at native speed. VEGA_VERIFIER=wasm loads the wasm build
// (vega/pkg/node) instead, for comparison. The native verifier runs on at most 32 threads
// (VEGA_VERIFIER_THREADS; see vega/node/src/lib.rs).
const { parentPort, workerData } = require('worker_threads');

const backend = process.env.VEGA_VERIFIER === 'wasm' ? 'wasm' : 'native';
let mod;
try {
  mod = backend === 'wasm' ? require('./vega/pkg/node/pop_vega.js') : require('./vega/pkg/native/pop_vega.node');
} catch (e) {
  throw new Error(backend === 'native'
    ? `the native Vega verifier is not built (vega/pkg/native/pop_vega.node): run \`npm run build:vega-native\` in e2e/ (${e.message})`
    : e.message);
}
const depth = (workerData && workerData.depth) || 20;

const verifiers = {
  2: { init: () => mod.initVerifier(depth), verify: (proof) => mod.verify(proof, depth) },
  3: { init: () => mod.initSplitVerifier(depth), verify: (proof, accumulator) => mod.verifySplit(proof, accumulator, depth) },
};

const circuits = [];
for (const [circuit, v] of Object.entries(verifiers)) {
  const start = Date.now();
  v.init();
  circuits.push({ circuit: Number(circuit), ms: Date.now() - start });
}
parentPort.postMessage({ ready: true, backend, threads: backend === 'native' ? mod.verifierThreads() : 1, circuits, depth });

parentPort.on('message', ({ id, proof, circuit, accumulator }) => {
  const v = verifiers[circuit];
  if (!v) return parentPort.postMessage({ id, ok: false, error: `no verifier for circuit v${circuit}` });
  try {
    parentPort.postMessage({ id, ok: true, publicValues: v.verify(proof, accumulator) });
  } catch (e) {
    parentPort.postMessage({ id, ok: false, error: e && e.message ? e.message : String(e) });
  }
});
