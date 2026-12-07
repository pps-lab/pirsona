// Module worker running the PIR client (pir/pkg/web, served at /pir) off the main thread. One
// client per presence check: `init` generates the Spiral keys (slow, start it on the visitor's first
// touch of the widget), `paramsRequest` the body that uploads them ahead of round 1, then the two
// rounds. Messages: { id, type, ...args } → { id, ok, result | error }.
import init, { PirClient, errorMessage } from '/pir/pop_pir.js';

let ready = null;
let client = null;

// How the .wasm came in (for the latency metrics): bytes on the wire and whether it was cached.
function wasmTransfer() {
  try {
    const e = performance.getEntriesByType('resource').find(r => r.name.endsWith('.wasm'));
    return e ? { durationMs: Math.round(e.duration), transfer: e.transferSize || null, body: e.encodedBodySize || null, cached: e.transferSize === 0 && e.encodedBodySize > 0 } : null;
  } catch (e) {
    return null;
  }
}

function ensureReady(height) {
  if (!ready) {
    ready = (async () => {
      const t0 = performance.now();
      // ?cold=<nonce> on the worker URL (the end-to-end benchmark): download the wasm again instead
      // of taking it from the HTTP cache, like a first visit.
      await init(new URLSearchParams(self.location.search).has('cold')
        ? { module_or_path: new Request(new URL('/pir/pop_pir_bg.wasm', self.location.origin), { cache: 'reload' }) }
        : undefined);
      const t1 = performance.now();
      client = new PirClient(height);
      // Starts as wall-clock ms (the page's performance.now() has another origin), for the timeline.
      const at = (t) => performance.timeOrigin + t;
      return { wasmLoadMs: Math.round(t1 - t0), keygenMs: Math.round(performance.now() - t1), wasm: wasmTransfer(), wasmStart: at(t0), keygenStart: at(t1) };
    })();
    ready.catch(() => { ready = null; });
  }
  return ready;
}

self.onmessage = async ({ data }) => {
  const { id, type } = data;
  try {
    if (type === 'init') {
      self.postMessage({ id, ok: true, result: await ensureReady(data.height) });
      return;
    }
    if (type === 'errorMessage') {
      self.postMessage({ id, ok: true, result: errorMessage(new Uint8Array(data.bytes)) ?? null });
      return;
    }
    await ensureReady(data.height);
    if (type === 'paramsRequest') {
      const body = client.paramsRequest();
      self.postMessage({ id, ok: true, result: body }, [body.buffer]);
    } else if (type === 'lookupRequest') {
      const body = client.lookupRequest(new Uint8Array(data.credentialId), Boolean(data.includePubParams));
      self.postMessage({ id, ok: true, result: body }, [body.buffer]);
    } else if (type === 'finishLookup') {
      const t0 = performance.now();
      const r = client.finishLookup(new Uint8Array(data.response), new Uint8Array(data.signedMessage), new Uint8Array(data.signature));
      self.postMessage({ id, ok: true, result: { leafIndex: r.leafIndex, x: r.x, y: r.y, candidates: r.candidates, decodeMs: Math.round(performance.now() - t0), decodeStart: performance.timeOrigin + t0 } });
    } else if (type === 'pathRequest') {
      const body = client.pathRequest(data.leafIndex, Boolean(data.includePubParams));
      self.postMessage({ id, ok: true, result: body }, [body.buffer]);
    } else if (type === 'finishPath') {
      const t0 = performance.now();
      const r = client.finishPath(new Uint8Array(data.response));
      self.postMessage({ id, ok: true, result: { pathElements: r.pathElements, pathIndices: r.pathIndices, root: r.root, epoch: r.epoch, decodeMs: Math.round(performance.now() - t0), decodeStart: performance.timeOrigin + t0 } });
    } else {
      throw new Error(`unknown message ${type}`);
    }
  } catch (e) {
    self.postMessage({ id, ok: false, error: e && e.message ? e.message : String(e) });
  }
};
