// Module worker running the Vega prover off the main thread.
// Messages → { id, ok, result | error }:
//   { id, type: 'init', depth, threads }       derive the keys of the split proof at a tree depth
//   { id, type: 'prove', inputs }              the combined proof (circuit 2)
//   { id, type: 'proveSignature', inputs, blind }    signature half; the path may still be empty
//   { id, type: 'proveAccumulator', inputs, blind }  accumulator half, once the path is known
//
// With `threads` > 1 and a cross-origin isolated page, the multithreaded build (/vega-mt, rayon
// over Web Workers) proves with that many threads, as the paper's phone measurements do; otherwise
// the single-threaded build (/vega).
let vega = null;
let ready = null;
let readyDepth = null;

// How the .wasm came in (for the latency metrics): bytes on the wire and whether it was cached.
function wasmTransfer() {
  try {
    const e = performance.getEntriesByType('resource').find(r => r.name.endsWith('.wasm'));
    return e ? { durationMs: Math.round(e.duration), transfer: e.transferSize || null, body: e.encodedBodySize || null, cached: e.transferSize === 0 && e.encodedBodySize > 0 } : null;
  } catch (e) {
    return null;
  }
}

function ensureReady(depth = 20, threads = 1) {
  if (ready && readyDepth === depth) return ready;
  readyDepth = depth;
  const previous = ready;
  ready = (async () => {
    const t0 = performance.now();
    let threadsUsed = 1;
    if (!vega) {
      const mt = threads > 1 && self.crossOriginIsolated;
      const base = mt ? '/vega-mt' : '/vega';
      vega = await import(`${base}/pop_vega.js`);
      // ?cold=<nonce> on the worker URL (the end-to-end benchmark): download the wasm again instead
      // of taking it from the HTTP cache, like a first visit.
      await vega.default(new URLSearchParams(self.location.search).has('cold')
        ? { module_or_path: new Request(new URL(`${base}/pop_vega_bg.wasm`, self.location.origin), { cache: 'reload' }) }
        : undefined);
      if (mt) {
        await vega.initThreadPool(threads);
        threadsUsed = threads;
      }
    } else {
      await previous;
    }
    const t1 = performance.now();
    vega.initSignatureProver();
    vega.initAccumulatorProver(depth);
    // Starts as wall-clock ms (the page's performance.now() has another origin), for the timeline.
    const at = (t) => performance.timeOrigin + t;
    return { wasmLoadMs: Math.round(t1 - t0), setupMs: Math.round(performance.now() - t1), wasm: wasmTransfer(), wasmStart: at(t0), setupStart: at(t1), threads: threadsUsed, depth };
  })();
  return ready;
}

function timed(fn) {
  const t0 = performance.now();
  const out = fn();
  return { proof: out.proof, publicValues: out.publicValues, proveMs: Math.round(performance.now() - t0), start: performance.timeOrigin + t0 };
}

self.onmessage = async ({ data }) => {
  const { id, type } = data;
  try {
    let result;
    if (type === 'init') {
      result = await ensureReady(data.depth, data.threads);
      return self.postMessage({ id, ok: true, result });
    }
    await (ready || ensureReady());
    if (type === 'prove') result = timed(() => vega.prove(data.inputs));
    else if (type === 'proveSignature') result = timed(() => vega.proveSignature(data.inputs, data.blind));
    else if (type === 'proveAccumulator') result = timed(() => vega.proveAccumulator(data.inputs, data.blind));
    else throw new Error(`unknown message ${type}`);
    self.postMessage({ id, ok: true, result }, [result.proof.buffer]);
  } catch (e) {
    self.postMessage({ id, ok: false, error: e && e.message ? e.message : String(e) });
  }
};
