import { defineConfig } from 'vite';

// Cross-origin isolation is what unlocks SharedArrayBuffer, which is what lets
// barretenberg run its WASM prover on more than one thread. Without these two
// headers bb.js silently falls back to a single-threaded WASM build.
const crossOriginIsolationHeaders = {
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Embedder-Policy': 'require-corp',
};

// Mirrors server.mjs: ?st=1 deliberately withholds the isolation headers so the
// single-threaded, non-shared-memory path can be tested locally too.
const isolationToggle = {
  name: 'cross-origin-isolation-toggle',
  configureServer: server => addMiddleware(server),
  configurePreviewServer: server => addMiddleware(server),
};

function addMiddleware(server) {
  server.middlewares.use((request, response, next) => {
    if (!request.url?.includes('st=1')) {
      for (const [header, value] of Object.entries(crossOriginIsolationHeaders)) {
        response.setHeader(header, value);
      }
    }
    next();
  });
}

// bb.js hardcodes a 4 GiB maximum for its WebAssembly.Memory. A *shared* heap
// cannot be relocated when it grows, so engines reserve that maximum up front,
// and iOS Safari refuses allocations long before a desktop would notice. The
// signature circuit peaks at 431 MiB of WASM heap at 2^17 gates, so 1 GiB
// leaves ample headroom. Override with BB_MAX_PAGES (in 64 KiB pages).
const BB_MAX_PAGES = Number(process.env.BB_MAX_PAGES ?? 2 ** 14);

const capWasmMemory = {
  name: 'cap-barretenberg-wasm-memory',
  apply: 'build',
  transform(code, id) {
    if (!id.includes('@aztec/bb.js')) return null;
    const pattern = /maximum = 2 \*\* 16/g;
    const occurrences = code.match(pattern)?.length ?? 0;
    if (occurrences === 0) return null;
    // Two sites: the module itself and the worker source it embeds as a string.
    // If bb.js is upgraded and this stops matching, fail loudly rather than
    // silently shipping the 4 GiB reservation again.
    if (occurrences !== 2) {
      this.error(`expected 2 WebAssembly.Memory maximums in bb.js, found ${occurrences}`);
    }
    console.log(`  capping barretenberg WASM heap at ${(BB_MAX_PAGES * 64) / 1024} MiB`);
    return { code: code.replace(pattern, `maximum = ${BB_MAX_PAGES}`), map: null };
  },
};

export default defineConfig({
  plugins: [isolationToggle, capWasmMemory],
  // The Noir wasm packages ship wasm-bindgen `web` builds that resolve their
  // .wasm via `new URL(..., import.meta.url)`; pre-bundling breaks that.
  optimizeDeps: {
    exclude: ['@noir-lang/acvm_js', '@noir-lang/noirc_abi'],
    esbuildOptions: { target: 'esnext' },
  },
  build: { target: 'esnext' },
  worker: { format: 'es' },
});
