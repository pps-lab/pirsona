// Static server for the built app. Its whole reason to exist is the two
// cross-origin isolation headers: without them the browser withholds
// SharedArrayBuffer and barretenberg drops to a single WASM thread.
import { createReadStream, statSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, normalize } from 'node:path';

const root = join(import.meta.dirname, 'dist');
const port = Number(process.env.PORT ?? 8080);

const contentTypes = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm',
  '.dat': 'application/octet-stream',
  '.gz': 'application/gzip',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
};

createServer((request, response) => {
  const url = new URL(request.url, `http://${request.headers.host}`);
  const requested = normalize(decodeURIComponent(url.pathname)).replace(/^(\.\.[/\\])+/, '');
  let path = join(root, requested);

  let stats;
  try {
    stats = statSync(path);
    if (stats.isDirectory()) {
      path = join(path, 'index.html');
      stats = statSync(path);
    }
  } catch {
    path = join(root, 'index.html');
    try {
      stats = statSync(path);
    } catch {
      response.writeHead(404).end('not found');
      return;
    }
  }

  // ?st=1 withholds the isolation headers on purpose. Without them the browser
  // denies SharedArrayBuffer, so bb.js loads its single-threaded WASM with a
  // non-shared heap that grows by copying instead of reserving its 4 GiB
  // maximum up front. Slower, but by far the smallest memory footprint --
  // the escape hatch when a phone cannot fit the threaded prover.
  const singleThreaded = url.searchParams.get('st') === '1';

  const headers = {
    ...(singleThreaded ? {} : {
      'Cross-Origin-Opener-Policy': 'same-origin',
      'Cross-Origin-Embedder-Policy': 'require-corp',
    }),
    'Cross-Origin-Resource-Policy': 'same-origin',
    'Content-Type': contentTypes[extname(path)] ?? 'application/octet-stream',
    'Content-Length': stats.size,
    // The CRS and circuit artifacts are immutable; the entry HTML is not.
    'Cache-Control': path.endsWith('.html') ? 'no-cache' : 'public, max-age=31536000, immutable',
    'Accept-Ranges': 'bytes',
  };

  const range = request.headers.range?.match(/^bytes=(\d+)-(\d*)$/);
  if (range) {
    const start = Number(range[1]);
    const end = range[2] ? Math.min(Number(range[2]), stats.size - 1) : stats.size - 1;
    headers['Content-Length'] = end - start + 1;
    headers['Content-Range'] = `bytes ${start}-${end}/${stats.size}`;
    response.writeHead(206, headers);
    createReadStream(path, { start, end }).pipe(response);
    return;
  }

  response.writeHead(200, headers);
  if (request.method === 'HEAD') return response.end();
  createReadStream(path).pipe(response);
}).listen(port, '0.0.0.0', () => console.log(`serving ${root} on :${port}`));
