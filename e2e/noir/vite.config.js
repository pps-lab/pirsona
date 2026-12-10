import { defineConfig } from 'vite';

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

// Built into dist/, which the end-to-end server serves at /bench/noir/ with the cross-origin
// isolation headers barretenberg's multithreaded prover needs (SharedArrayBuffer).
export default defineConfig({
  base: './',
  plugins: [capWasmMemory],
  build: { target: 'esnext' },
  worker: { format: 'es' },
});
