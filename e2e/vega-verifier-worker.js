// Vega verifier in a worker thread. Deriving a verifier key takes seconds (tens of seconds on
// a shared CPU) and each verify is CPU-bound, so neither may run on the server's event loop.
// Verifiers are keyed by circuit version (see the note in server.js); this artifact has one.
// Protocol: parent → { id, proof: Uint8Array, circuit }; worker → { ready, circuits: [{ circuit, ms }] }
// once, then { id, ok, publicValues | error }. Messages sent before the keys are ready queue up.
const { parentPort } = require('worker_threads');

const modules = { 2: require('./vega/pkg/node/pop_vega.js') };

const circuits = [];
for (const [circuit, mod] of Object.entries(modules)) {
  const start = Date.now();
  mod.initVerifier();
  circuits.push({ circuit: Number(circuit), ms: Date.now() - start });
}
parentPort.postMessage({ ready: true, circuits });

parentPort.on('message', ({ id, proof, circuit }) => {
  const mod = modules[circuit];
  if (!mod) return parentPort.postMessage({ id, ok: false, error: `no verifier for circuit v${circuit}` });
  try {
    parentPort.postMessage({ id, ok: true, publicValues: mod.verify(proof) });
  } catch (e) {
    parentPort.postMessage({ id, ok: false, error: e && e.message ? e.message : String(e) });
  }
});
