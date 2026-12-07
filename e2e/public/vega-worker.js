// Module worker running the Vega prover (vega/pkg/web, served at /vega) off the main thread.
// Messages: { id, type: 'init' } and { id, type: 'prove', inputs } → { id, ok, result | error }.
import init, { initProver, prove } from '/vega/pop_vega.js';

let ready = null;

// How the .wasm came in (for the latency metrics): bytes on the wire and whether it was cached.
function wasmTransfer() {
  try {
    const e = performance.getEntriesByType('resource').find(r => r.name.endsWith('.wasm'));
    return e ? { durationMs: Math.round(e.duration), transfer: e.transferSize || null, body: e.encodedBodySize || null, cached: e.transferSize === 0 && e.encodedBodySize > 0 } : null;
  } catch (e) {
    return null;
  }
}

function ensureReady() {
  if (!ready) {
    ready = (async () => {
      const t0 = performance.now();
      // ?cold=<nonce> on the worker URL (the end-to-end benchmark): download the wasm again instead
      // of taking it from the HTTP cache, like a first visit.
      await init(new URLSearchParams(self.location.search).has('cold')
        ? { module_or_path: new Request(new URL('/vega/pop_vega_bg.wasm', self.location.origin), { cache: 'reload' }) }
        : undefined);
      const t1 = performance.now();
      initProver();
      // Starts as wall-clock ms (the page's performance.now() has another origin), for the timeline.
      const at = (t) => performance.timeOrigin + t;
      return { wasmLoadMs: Math.round(t1 - t0), setupMs: Math.round(performance.now() - t1), wasm: wasmTransfer(), wasmStart: at(t0), setupStart: at(t1) };
    })();
  }
  return ready;
}

self.onmessage = async ({ data }) => {
  const { id, type } = data;
  try {
    if (type === 'init') {
      self.postMessage({ id, ok: true, result: await ensureReady() });
    } else if (type === 'prove') {
      await ensureReady();
      const t0 = performance.now();
      const out = prove(data.inputs);
      const result = { proof: out.proof, publicValues: out.publicValues, proveMs: Math.round(performance.now() - t0) };
      self.postMessage({ id, ok: true, result }, [result.proof.buffer]);
    }
  } catch (e) {
    self.postMessage({ id, ok: false, error: e && e.message ? e.message : String(e) });
  }
};
