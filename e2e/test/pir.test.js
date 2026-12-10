// End to end through the real PIR service: Node pushes a snapshot to pir-server, the wasm client
// (pir/pkg/node) runs both PIR rounds for a seeded credential, the path reproduces /v1/merkle-root,
// and a Vega proof built from it verifies on the server. Also checks that a credential added behind
// while the service runs reaches it. Prints timings at height 20.
//
// Opt in (needs the release binary, the wasm clients and the vega prover):
//   (cd pir && cargo build --release -p pir-server) && npm run build:pir && npm run build:vega
//   PIR_E2E=1 npm run test:pir
const assert = require('assert');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn, execSync } = require('child_process');

if (process.env.PIR_E2E !== '1') {
  console.log(`skipped (${path.basename(__filename)}): set PIR_E2E=1 to run against the real PIR service`);
  process.exit(0);
}

const root = path.join(__dirname, '..');
const pirBinary = path.join(root, 'pir', 'target', 'release', 'pir-server');
for (const f of [pirBinary, path.join(root, 'pir/pkg/node/pop_pir.js'), path.join(root, 'vega/pkg/node/pop_vega.js')]) {
  if (!fs.existsSync(f)) {
    console.error(`missing ${f}; see the header of this file`);
    process.exit(1);
  }
}
const { PirClient, errorMessage } = require('../pir/pkg/node/pop_pir.js');
const vega = require('../vega/pkg/node/pop_vega.js');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-pir-'));
const PORT = 3900 + Math.floor(Math.random() * 100);
const PIR_PORT = 4900 + Math.floor(Math.random() * 100);
const base = `http://localhost:${PORT}`;
const pirBase = `http://127.0.0.1:${PIR_PORT}`;
const TOKEN = 'e2e-admin-token-' + crypto.randomBytes(8).toString('hex');
const HEIGHT = 20;

process.chdir(dir); // credentials.js keeps ./credentials.json
const db = require('../credentials.js');
const { isoCBOR, isoBase64URL, cose } = require('@simplewebauthn/server/helpers');

// Stores a fresh P-256 key: in the credential file before the server starts, or through `store`.
async function registerKey(store = null) {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const jwk = publicKey.export({ format: 'jwk' });
  const x = Buffer.from(jwk.x, 'base64url');
  const y = Buffer.from(jwk.y, 'base64url');
  const cosePubKey = Buffer.from(isoCBOR.encode(new Map([
    [cose.COSEKEYS.kty, cose.COSEKTY.EC2],
    [cose.COSEKEYS.alg, cose.COSEALG.ES256],
    [cose.COSEKEYS.crv, cose.COSECRV.P256],
    [cose.COSEKEYS.x, x],
    [cose.COSEKEYS.y, y],
  ])));
  const point = Buffer.concat([Buffer.from([0x04]), x, y]);
  const id = isoBase64URL.fromBuffer(crypto.createHash('sha256').update(point).digest());
  if (store) await store(id, x, y);
  else db.saveCredential(id, isoBase64URL.toBuffer(id), cosePubKey, 0);
  return { id, privateKey, x, y };
}

// The assertion the iOS app's AppAttestAuthenticator.signAssertion produces.
function sign(privateKey, challenge) {
  // The circuit requires the WebAuthn serialization: type first, then the challenge.
  const clientData = Buffer.from(JSON.stringify({ type: 'webauthn.get', challenge, origin: 'http://localhost', crossOrigin: false }));
  const authenticatorData = Buffer.alloc(37);
  authenticatorData[32] = 0x05;
  const signedMessage = Buffer.concat([authenticatorData, crypto.createHash('sha256').update(clientData).digest()]);
  return { authenticatorData, clientData, signedMessage, signature: crypto.sign('sha256', signedMessage, privateKey) };
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(what, fn, timeoutMs = 90000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeoutMs) {
    try {
      const v = await fn();
      if (v) return v;
    } catch {}
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${what}`);
}

async function pirPost(urlPath, body, expectStatus = 200) {
  const res = await fetch(pirBase + urlPath, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body });
  const bytes = new Uint8Array(await res.arrayBuffer());
  if (res.status !== expectStatus) throw new Error(`${urlPath} → ${res.status} ${errorMessage(bytes) || ''}`);
  return bytes;
}

function rssMb(pid) {
  try { return Math.round(Number(execSync(`ps -o rss= -p ${pid}`).toString().trim()) / 1024); } catch { return null; }
}

// Both rounds for one credential; returns the prover-shaped key data plus timings. `early` uploads
// the public parameters on their own first, as the widget does on the visitor's first touch.
async function retrieve(cred, { signedMessage, signature }, { early = false } = {}) {
  let t = performance.now();
  const client = new PirClient(HEIGHT);
  const keygenMs = Math.round(performance.now() - t);
  let uploadBytes = 0;
  if (early) {
    const params = client.paramsRequest();
    await pirPost('/v1/pir/params', params, 204);
    uploadBytes += params.length;
  }
  t = performance.now();
  const req1 = client.lookupRequest(Buffer.from(cred.id, 'base64url'), !early);
  const resp1 = await pirPost('/v1/pir/lookup', req1);
  const found = client.finishLookup(resp1, signedMessage, signature);
  const lookupMs = Math.round(performance.now() - t);
  t = performance.now();
  const req2 = client.pathRequest(found.leafIndex, false);
  const resp2 = await pirPost('/v1/pir/path', req2);
  const pathData = client.finishPath(resp2);
  const pathMs = Math.round(performance.now() - t);
  return { found, pathData, keygenMs, lookupMs, pathMs, uploadBytes: uploadBytes + req1.length + req2.length };
}

let pir, server;
(async () => {
  const creds = [];
  for (let i = 0; i < 5; i++) creds.push(await registerKey());

  pir = spawn(pirBinary, [], {
    cwd: dir,
    env: { ...process.env, PIR_HEIGHT: String(HEIGHT), PIR_BIND: `127.0.0.1:${PIR_PORT}`, PIR_ADMIN_TOKEN: TOKEN, RUST_LOG: process.env.RUST_LOG || 'info' },
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  await waitFor('pir-server', async () => (await fetch(`${pirBase}/healthz`)).ok);
  server = spawn(process.execPath, [path.join(root, 'server.js')], {
    cwd: dir,
    env: {
      ...process.env, PORT: String(PORT), PIR_URL: pirBase, PIR_INTERNAL_URL: pirBase, PIR_ADMIN_TOKEN: TOKEN,
      PIR_RECONCILE_MS: '1000', ALLOW_UNATTESTED_REGISTRATION: '1',
    },
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  await waitFor('server', async () => (await fetch(`${base}/v1/merkle-root`)).ok);

  // Node pushes the snapshot on boot; the service's root must equal Node's.
  const { root: nodeRoot, leafCount } = await (await fetch(`${base}/v1/merkle-root`)).json();
  assert.strictEqual(leafCount, 5);
  const info = await waitFor('snapshot', async () => {
    const i = await (await fetch(`${pirBase}/v1/pir/info`)).json();
    return i.ready && i.root === nodeRoot ? i : null;
  });
  assert.strictEqual(info.height, HEIGHT);
  assert.strictEqual(info.leafCount, 5);
  console.log(`snapshot installed: root=${nodeRoot.slice(0, 18)}… leaves=${leafCount} pir-server rss=${rssMb(pir.pid)} MB`);
  const pirCfg = await (await fetch(`${base}/v1/pir`)).json();
  assert.strictEqual(pirCfg.url, pirBase);
  assert.strictEqual(pirCfg.height, HEIGHT);

  // Full presence check for creds[2]: session → challenge → assertion → PIR → Vega proof → verify.
  const me = creds[2];
  const { sessionId } = await (await fetch(`${base}/widget/session`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' })).json();
  assert.ok(sessionId, 'session');
  const { challenge } = await (await fetch(`${base}/widget/${sessionId}/verify/start`, { method: 'POST' })).json();
  const assertion = sign(me.privateKey, challenge);
  const r = await retrieve(me, assertion);
  console.log(`PIR: keygen ${r.keygenMs}ms, lookup ${r.lookupMs}ms (${r.found.candidates} candidate(s)), path ${r.pathMs}ms, uploaded ${(r.uploadBytes / 1e6).toFixed(2)} MB`);
  assert.deepStrictEqual(Buffer.from(r.found.x), me.x);
  assert.deepStrictEqual(Buffer.from(r.found.y), me.y);
  assert.strictEqual(r.pathData.root, nodeRoot, 'PIR path root must equal the Node root');
  const direct = await (await fetch(`${base}/v1/pubkey/${me.id}`)).json();
  assert.strictEqual(r.found.leafIndex, direct.merkle.index);
  assert.deepStrictEqual(r.pathData.pathElements, direct.merkle.pathElements);
  assert.deepStrictEqual(r.pathData.pathIndices, direct.merkle.pathIndices);

  // The split proof the widget sends, as it sends it: raw bytes, the signature half's length
  // (4 bytes, big-endian) first.
  const depth = r.pathData.pathElements.length;
  let t = performance.now();
  vega.initSignatureProver();
  vega.initAccumulatorProver(depth);
  console.log(`vega prover setup ${Math.round(performance.now() - t)}ms`);
  t = performance.now();
  const inputs = {
    authenticatorData: assertion.authenticatorData.toString('base64url'),
    clientDataJson: assertion.clientData.toString('base64url'),
    signature: assertion.signature.toString('base64url'),
    pubKeyX: Buffer.from(r.found.x).toString('base64url'),
    pubKeyY: Buffer.from(r.found.y).toString('base64url'),
    challenge,
    pathElements: r.pathData.pathElements,
    pathIndices: r.pathData.pathIndices,
  };
  const blind = '0x' + crypto.randomBytes(31).toString('hex');
  const sigHalf = Buffer.from(vega.proveSignature(inputs, blind).proof);
  const accHalf = Buffer.from(vega.proveAccumulator(inputs, blind).proof);
  const proveMs = Math.round(performance.now() - t);
  const len = Buffer.alloc(4);
  len.writeUInt32BE(sigHalf.length);
  const body = Buffer.concat([len, sigHalf, accHalf]);
  const submit = (bytes) => fetch(`${base}/widget/${sessionId}/verify/proof`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream', 'x-pirsona-circuit': '3' },
    body: bytes,
  });
  // A body cut inside the signature half, or with the halves swapped, is refused.
  for (const bad of [body.subarray(0, 4 + 100), Buffer.concat([len, accHalf, sigHalf])]) {
    const res = await submit(bad);
    assert.strictEqual(res.status, 400);
    assert.strictEqual((await res.json()).error, 'ZK proof verification failed');
  }
  const verifyRes = await submit(body);
  const verified = await verifyRes.json();
  assert.strictEqual(verifyRes.status, 200, JSON.stringify(verified));
  assert.strictEqual(verified.verified, true);
  assert.ok(verified.proof && verified.proof.verified);
  console.log(`split proof verified (prove ${proveMs}ms, submission ${body.length} bytes)`);

  // A wrong signature must not select the key (fingerprint collisions are resolved by ECDSA).
  const other = sign(creds[0].privateKey, challenge);
  await assert.rejects(retrieve(me, other), /no retrieved key verifies/);

  // A credential registered while the service runs is pushed to it.
  const late = await registerKey(async (id, x, y) => {
    const s = await (await fetch(`${base}/widget/session`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' })).json();
    const res = await fetch(`${base}/widget/${s.sessionId}/register/dev`, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ x: x.toString('base64url'), y: y.toString('base64url') }),
    });
    assert.strictEqual((await res.json()).credentialId, id);
  });
  const { root: newRoot } = await waitFor('new root', async () => {
    const m = await (await fetch(`${base}/v1/merkle-root`)).json();
    return m.leafCount === 6 ? m : null;
  });
  assert.notStrictEqual(newRoot, nodeRoot);
  await waitFor('reconcile', async () => (await (await fetch(`${pirBase}/v1/pir/info`)).json()).root === newRoot);
  const lateRun = await retrieve(late, sign(late.privateKey, 'x'.repeat(43)), { early: true });
  assert.strictEqual(lateRun.pathData.root, newRoot);
  assert.ok(lateRun.uploadBytes > 1e6, 'the early upload carried the parameters');

  // Round 1 without parameters the service never saw is refused with 410.
  const orphan = new PirClient(HEIGHT);
  await assert.rejects(pirPost('/v1/pir/lookup', orphan.lookupRequest(Buffer.from(late.id, 'base64url'), false)), /410/);
  console.log(`the service has the late credential (leaf ${lateRun.found.leafIndex}); pir-server rss=${rssMb(pir.pid)} MB`);

  console.log(`ok (${path.basename(__filename)})`);
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
}).finally(() => {
  server?.kill();
  pir?.kill();
  fs.rmSync(dir, { recursive: true, force: true });
});
