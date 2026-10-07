import { get, set } from 'idb-keyval';

/**
 * bb.js's browser CRS loader (CachedNetCrs) checks IndexedDB before it reaches
 * out to Aztec's S3 bucket. Seeding those exact keys from our own origin means
 * the prover never makes a third-party request — which also keeps it working
 * under `Cross-Origin-Embedder-Policy: require-corp`.
 */
export async function seedCrsFromSameOrigin({ points, onProgress = () => {} }) {
  const requiredBytes = points * 64;
  const [cachedG1, cachedG2] = await Promise.all([get('g1Data'), get('g2Data')]);

  if (cachedG1?.length >= requiredBytes && cachedG2?.length === 128) {
    onProgress(`CRS already cached in IndexedDB (${(cachedG1.length / 1e6).toFixed(1)} MB)`);
    return { downloaded: false, bytes: cachedG1.length };
  }

  onProgress(`Fetching ${(requiredBytes / 1e6).toFixed(1)} MB of CRS from this origin...`);
  const [g1, g2] = await Promise.all([
    fetch('/crs/g1.dat', { headers: { Range: `bytes=0-${requiredBytes - 1}` } })
      .then(response => response.arrayBuffer())
      .then(buffer => new Uint8Array(buffer)),
    fetch('/crs/g2.dat').then(response => response.arrayBuffer()).then(buffer => new Uint8Array(buffer)),
  ]);

  if (g1.length < requiredBytes) {
    throw new Error(`CRS too small: got ${g1.length} bytes, need ${requiredBytes}`);
  }
  await Promise.all([set('g1Data', g1), set('g2Data', g2)]);
  onProgress(`Cached ${(g1.length / 1e6).toFixed(1)} MB of CRS in IndexedDB`);
  return { downloaded: true, bytes: g1.length };
}
