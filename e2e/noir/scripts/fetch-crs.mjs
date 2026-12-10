// Puts the BN254 CRS the signature circuit needs into public/crs/ so the app can
// serve it from its own origin. Prefers the copy the node benchmark already
// downloaded; only reaches out to the network if there isn't one.
import { copyFile, mkdir, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const outputDir = join(here, '../public/crs');
const benchmarkCrs = join(here, '../../../benchmarks/.bb-crs');

// The signature circuit is a 2^17 UltraHonk instance; barretenberg wants one
// extra point on top of the subgroup size.
const POINTS = 2 ** 17 + 1;
const G1_BYTES = POINTS * 64;
const IGNITION = 'https://aztec-ignition.s3.amazonaws.com/MAIN%20IGNITION/flat';

await mkdir(outputDir, { recursive: true });

const existing = await stat(join(outputDir, 'g1.dat')).catch(() => null);
if (existing?.size >= G1_BYTES) {
  console.log(`public/crs/g1.dat already holds ${existing.size} bytes; nothing to do`);
  process.exit(0);
}

const cached = await stat(join(benchmarkCrs, 'bn254_g1.dat')).catch(() => null);
if (cached?.size >= G1_BYTES) {
  await copyFile(join(benchmarkCrs, 'bn254_g1.dat'), join(outputDir, 'g1.dat'));
  await copyFile(join(benchmarkCrs, 'bn254_g2.dat'), join(outputDir, 'g2.dat'));
  console.log(`copied ${cached.size} bytes of CRS from benchmarks/.bb-crs`);
  process.exit(0);
}

console.log(`downloading ${(G1_BYTES / 1e6).toFixed(1)} MB of CRS from the Ignition ceremony...`);
const [g1, g2] = await Promise.all([
  fetch(`${IGNITION}/g1.dat`, { headers: { Range: `bytes=0-${G1_BYTES - 1}` } })
    .then(response => response.arrayBuffer()),
  fetch(`${IGNITION}/g2.dat`).then(response => response.arrayBuffer()),
]);
if (g1.byteLength < G1_BYTES) throw new Error(`short CRS download: ${g1.byteLength} bytes`);
await writeFile(join(outputDir, 'g1.dat'), new Uint8Array(g1));
await writeFile(join(outputDir, 'g2.dat'), new Uint8Array(g2));
console.log(`wrote ${g1.byteLength} bytes of CRS to public/crs/`);
