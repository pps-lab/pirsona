// pir-sync.js against a fake PIR service: the boot reconcile sends a snapshot when the service is
// empty, registrations and deletions arrive in order with the right leaf index, a failed request is
// retried without reordering, a root mismatch triggers a snapshot, and every request carries the
// admin token. Runs the server against a throwaway SQLite database; no Rust needed.
// Run: npm run test:pir-sync
const assert = require('assert');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn } = require('child_process');
const express = require('express');

const root = path.join(__dirname, '..');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-pir-sync-'));
// Not 4100-4199: fetch refuses port 4190 ("bad port").
const PORT = 4200 + Math.floor(Math.random() * 100);
const PIR_PORT = PORT + 100;
const base = `http://localhost:${PORT}`;
const TOKEN = `pir_${crypto.randomBytes(12).toString('hex')}`;
const ORIGIN = 'https://shop.example';

process.chdir(dir); // db.js opens ./local.db
const db = require('../db.js');
const { isoCBOR, isoBase64URL, cose } = require('@simplewebauthn/server/helpers');

// --- Fake PIR service ---
// Records every request. Its "root" is whatever Node's live tree says (it fetches /v1/merkle-root
// when asked for status), unless the test forces a different one to provoke a snapshot.
const pir = {
  ready: false,
  forcedRoot: null,
  snapshotRoot: null,
  epoch: 0,
  failNextPosts: 0,
  requests: [], // { method, path, auth, body }
  waiters: [],
};
function record(req, body) {
  const entry = { method: req.method, path: req.path, auth: req.get('authorization'), body };
  pir.requests.push(entry);
  for (const w of pir.waiters.splice(0)) w();
  return entry;
}
// Resolves once a recorded request matches.
function waitFor(pred, what, timeoutMs = 10000) {
  return new Promise((resolve, reject) => {
    const deadline = Date.now() + timeoutMs;
    const check = () => {
      const hit = pir.requests.find(pred);
      if (hit) return resolve(hit);
      if (Date.now() > deadline) return reject(new Error(`timed out waiting for ${what}`));
      pir.waiters.push(check);
    };
    check();
  });
}
const fake = express();
fake.use(express.json());
fake.use(express.text({ type: 'application/x-ndjson', limit: '50mb' }));
fake.get('/internal/status', async (req, res) => {
  record(req, null);
  let root = pir.forcedRoot;
  if (!root && pir.ready) root = (await (await fetch(`${base}/v1/merkle-root`)).json()).root;
  res.json({ ready: pir.ready, height: 20, root, leafCount: 0, epoch: pir.epoch });
});
fake.put('/internal/snapshot', (req, res) => {
  const lines = String(req.body).trim().split('\n').map((l) => JSON.parse(l));
  record(req, { header: lines[0], entries: lines.slice(1), contentType: req.get('content-type') });
  pir.ready = true;
  pir.forcedRoot = null;
  pir.snapshotRoot = lines[0].root;
  res.json({ root: lines[0].root, epoch: ++pir.epoch });
});
fake.post('/internal/credentials', (req, res) => {
  record(req, req.body);
  if (pir.failNextPosts > 0) {
    pir.failNextPosts--;
    return res.status(500).json({ error: 'boom' });
  }
  res.json({ root: '0x' + 'ee'.repeat(32), epoch: ++pir.epoch });
});
fake.delete('/internal/credentials/:leafIndex', (req, res) => {
  record(req, null);
  res.json({ root: '0x' + 'ee'.repeat(32), epoch: ++pir.epoch });
});
const fakeServer = fake.listen(PIR_PORT);

// --- Helpers against the Node server ---

function p256Credential() {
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
  return { id, x: jwk.x, y: jwk.y, cosePubKey, privateKey };
}

async function createSession(siteKey) {
  const res = await fetch(`${base}/widget/session`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'x-api-key': siteKey, Origin: ORIGIN },
    body: JSON.stringify({}),
  });
  assert.strictEqual(res.status, 200);
  return (await res.json()).sessionId;
}

// Registers a fresh P-256 key through /register/dev (unattested) and returns it.
async function register(siteKey) {
  const cred = p256Credential();
  const id = await createSession(siteKey);
  const res = await fetch(`${base}/widget/${id}/register/dev`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ x: cred.x, y: cred.y }),
  });
  assert.strictEqual(res.status, 200, await res.clone().text());
  assert.strictEqual((await res.json()).credentialId, cred.id);
  return cred;
}

// Deletes a credential with its own key, like the iOS app does.
async function deleteCredential(cred) {
  const post = async (urlPath, body) => fetch(base + urlPath, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  });
  const { challenge } = await (await post(`/v1/credentials/${cred.id}/delete/start`, {})).json();
  const clientData = Buffer.from(JSON.stringify({ challenge }));
  const authenticatorData = Buffer.alloc(37);
  authenticatorData[32] = 0x05;
  const signed = Buffer.concat([authenticatorData, crypto.createHash('sha256').update(clientData).digest()]);
  const res = await post(`/v1/credentials/${cred.id}/delete`, {
    challenge,
    authenticatorData: authenticatorData.toString('base64url'),
    clientData: clientData.toString('base64url'),
    signature: crypto.sign('sha256', signed, cred.privateKey).toString('base64url'),
  });
  assert.deepStrictEqual(await res.json(), { deleted: true });
}

async function waitForServer() {
  for (let i = 0; i < 100; i++) {
    try {
      await fetch(`${base}/v1/merkle-root`);
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error('server did not start');
}

const upserts = () => pir.requests.filter((r) => r.method === 'POST');
const snapshots = () => pir.requests.filter((r) => r.method === 'PUT');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let server;
(async () => {
  const siteKey = `site_${crypto.randomBytes(16).toString('hex')}`;
  const hash = (s) => crypto.createHash('sha256').update(s).digest('hex');
  await db.createUser('u1', 'test@example.com');
  await db.createApiKey('k1', 'u1', hash(siteKey), siteKey.slice(0, 8), hash('sk_test'), 'sk_test', 'test', '');
  // One credential from before the server starts, so the boot snapshot has something in it.
  const seeded = p256Credential();
  assert.deepStrictEqual(await db.saveCredential(seeded.id, isoBase64URL.toBuffer(seeded.id), seeded.cosePubKey, 0), { leafIndex: 0 });

  server = spawn(process.execPath, [path.join(root, 'server.js')], {
    cwd: dir,
    env: {
      ...process.env,
      PORT: String(PORT),
      DATABASE_URL: '',
      ALLOW_UNATTESTED_REGISTRATION: '1',
      PIR_URL: 'https://pir.example',
      PIR_INTERNAL_URL: `http://localhost:${PIR_PORT}`,
      PIR_ADMIN_TOKEN: TOKEN,
      PIR_RECONCILE_MS: '500',
    },
    stdio: ['ignore', 'ignore', 'inherit'],
  });
  await waitForServer();
  const nodeRoot = async () => (await (await fetch(`${base}/v1/merkle-root`)).json()).root;

  // 1. Boot: the service is empty (ready: false), so the reconcile streams a snapshot.
  const boot = await waitFor((r) => r.method === 'PUT', 'boot snapshot');
  assert.strictEqual(boot.body.contentType, 'application/x-ndjson');
  assert.deepStrictEqual(boot.body.header, { height: 20, count: 1, root: await nodeRoot() });
  assert.deepStrictEqual(boot.body.entries, [{ leafIndex: 0, credentialId: seeded.id, x: seeded.x, y: seeded.y }]);
  assert.strictEqual(pir.requests[0].method, 'GET'); // status first

  // Every request so far carried the admin token.
  for (const r of pir.requests) assert.strictEqual(r.auth, `Bearer ${TOKEN}`);

  // /v1/pir advertises the public service and the sync state.
  let info = await (await fetch(`${base}/v1/pir`)).json();
  assert.strictEqual(info.url, 'https://pir.example');
  assert.strictEqual(info.height, 20);
  assert.strictEqual(info.sync.enabled, true);
  assert.strictEqual(info.sync.lastEpoch, 1);
  assert.strictEqual(info.sync.lastError, null);
  // The widget config carries the same pointer.
  const sid = await createSession(siteKey);
  assert.deepStrictEqual((await (await fetch(`${base}/widget/${sid}/config`)).json()).pir, { url: 'https://pir.example', height: 20 });

  // 2. A registration is pushed with its leaf index and coordinates.
  const alice = await register(siteKey);
  const up = await waitFor((r) => r.method === 'POST' && r.body.credentialId === alice.id, 'upsert for alice');
  assert.deepStrictEqual(up.body, { leafIndex: 1, credentialId: alice.id, x: alice.x, y: alice.y });
  assert.strictEqual(up.auth, `Bearer ${TOKEN}`);

  // 3. A deletion is pushed by leaf index.
  await deleteCredential(alice);
  const del = await waitFor((r) => r.method === 'DELETE', 'delete for alice');
  assert.strictEqual(del.path, '/internal/credentials/1');
  assert.strictEqual(del.auth, `Bearer ${TOKEN}`);

  // 4. A 500 is retried; the item behind it waits its turn. (Leaf 1 is not reused: bob gets 2.)
  pir.failNextPosts = 1;
  const bob = await register(siteKey);
  const carol = await register(siteKey);
  await waitFor((r) => r.method === 'POST' && r.body.credentialId === carol.id, 'upsert for carol');
  const order = upserts().map((r) => [r.body.credentialId, r.body.leafIndex]);
  assert.deepStrictEqual(order, [[alice.id, 1], [bob.id, 2], [bob.id, 2], [carol.id, 3]]);
  info = await (await fetch(`${base}/v1/pir`)).json();
  assert.strictEqual(info.sync.queueLength, 0);
  assert.strictEqual(info.sync.synced, true);

  // No snapshot was sent in the meantime: the timer sees matching roots (the fake reports Node's).
  await sleep(1200);
  assert.strictEqual(snapshots().length, 1);
  assert.ok(pir.requests.filter((r) => r.method === 'GET').length >= 2, 'timer reconcile ran');

  // 5. When the service reports a different root, the timer reconcile sends a fresh snapshot, in
  //    leaf order, with the hole left by alice skipped.
  pir.forcedRoot = '0x' + 'ab'.repeat(32);
  const snap = await waitFor((r) => r.method === 'PUT' && r.body.header.root !== boot.body.header.root, 'mismatch snapshot');
  assert.deepStrictEqual(snap.body.header, { height: 20, count: 3, root: await nodeRoot() });
  assert.deepStrictEqual(snap.body.entries.map((e) => [e.leafIndex, e.credentialId]), [[0, seeded.id], [2, bob.id], [3, carol.id]]);
  for (const r of pir.requests) assert.strictEqual(r.auth, `Bearer ${TOKEN}`);

  // 6. The directory marks the hole and the tree stays index-aligned.
  const dirResp = await (await fetch(`${base}/v1/pubkeys`)).json();
  assert.strictEqual(dirResp.keys.length, 4);
  assert.strictEqual(dirResp.keys[1], null);
  assert.deepStrictEqual(dirResp.keys.map((k) => k && k[0]), [seeded.id, null, bob.id, carol.id]);
  assert.strictEqual(dirResp.levels[0][1], null);
  assert.strictEqual(dirResp.levels[0].length, 4);

  console.log(`ok (${path.basename(__filename)})`);
})()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(() => {
    server?.kill();
    fakeServer.close();
    process.chdir(root);
    fs.rmSync(dir, { recursive: true, force: true });
  });
