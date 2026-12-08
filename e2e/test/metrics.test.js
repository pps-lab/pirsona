// Latency metrics: the server records request and session rows, clients post batches to
// /widget/:id/metrics (JSON and text/plain, deduplicated by sequence number, CORS for the session's
// origin), and the token-gated export and summary read them back.
// Runs the server against a throwaway SQLite database in a temp directory.
// Run: npm run test:metrics
const assert = require('assert');
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn } = require('child_process');
const nodeHttp = require('http');

const root = path.join(__dirname, '..');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-metrics-'));
// Not 4100-4199: fetch refuses port 4190 ("bad port").
const PORT = 4200 + Math.floor(Math.random() * 100);
const base = `http://localhost:${PORT}`;
const ORIGIN = 'https://shop.example';
const TOKEN = 'lat-test-' + crypto.randomBytes(4).toString('hex');

process.chdir(dir); // db.js opens ./local.db
const db = require('../db.js');
const metrics = require('../metrics.js');

async function waitForServer() {
  for (let i = 0; i < 100; i++) {
    try {
      await fetch(`${base}/v1/merkle-root`);
      return;
    } catch (_) {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error('server did not start');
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

// A POST whose body arrives in two halves `gapMs` apart, like an upload over a slow phone network.
function slowPost(url, body, gapMs) {
  return new Promise((resolve, reject) => {
    const req = nodeHttp.request(url, { method: 'POST', headers: { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body) } }, (res) => {
      res.resume();
      res.on('end', () => resolve(res.statusCode));
    });
    req.on('error', reject);
    const half = Math.floor(body.length / 2);
    req.write(body.slice(0, half));
    setTimeout(() => req.end(body.slice(half)), gapMs);
  });
}

// Completes a session the way the app does, minus App Attest.
async function verify(id) {
  const { publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const { x, y } = publicKey.export({ format: 'jwk' });
  const res = await fetch(`${base}/widget/${id}/register/dev`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ x, y }),
  });
  assert.strictEqual(res.status, 200, await res.clone().text());
}

async function exportRows(query = '') {
  const res = await fetch(`${base}/metrics/${TOKEN}/export.ndjson${query}`);
  assert.strictEqual(res.status, 200);
  return (await res.text()).trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
}

(async () => {
  await new Promise((r) => setTimeout(r, 300)); // db.init()
  await db.createUser('u1', 'u1@example.com');
  const siteKey = 'site_' + crypto.randomBytes(20).toString('hex');
  await db.createApiKey('k1', 'u1', crypto.createHash('sha256').update(siteKey).digest('hex'), 'site_..', null, null, 'test', '');

  const server = spawn(process.execPath, [path.join(root, 'server.js')], {
    cwd: dir,
    env: { ...process.env, PORT: String(PORT), ALLOW_UNATTESTED_REGISTRATION: '1', METRICS_TOKEN: TOKEN, DATABASE_URL: '' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let output = '';
  server.stdout.on('data', (d) => { output += d; });
  server.stderr.on('data', (d) => { output += d; });

  try {
    await waitForServer();

    // --- unit: summarize + routeTemplate ---
    assert.strictEqual(metrics.routeTemplate('/widget/' + 'a'.repeat(32) + '/verify/start'), '/widget/:id/verify/start');
    assert.strictEqual(metrics.routeTemplate('/v1/pubkey/abc_def'), '/v1/pubkey/:credentialId');
    assert.deepStrictEqual(metrics.stats([5, 1, 3]).p50, 3);

    // --- server rows: session created, request timed, authenticated ---
    const id = await createSession(siteKey);
    await verify(id);
    await fetch(`${base}/widget/${id}/done`, { method: 'POST' });
    await new Promise((r) => setTimeout(r, 1200)); // buffered insert

    let rows = await exportRows();
    const forSession = rows.filter((r) => r.session_id === id && r.source === 'server');
    const events = forSession.map((r) => r.event);
    assert(events.includes('session_created'), `session_created missing in ${events}`);
    assert(events.includes('session_authenticated'), `session_authenticated missing in ${events}`);
    assert(events.includes('session_completed'), `session_completed missing in ${events}`);
    const http = forSession.filter((r) => r.event === 'http');
    assert(http.some((r) => r.meta.route === '/widget/:id/register/dev' && r.meta.status === 200 && r.duration_ms > 0), JSON.stringify(http));
    assert(!http.some((r) => r.meta.route.includes(id)), 'route must not carry the session id');
    assert(!rows.some((r) => r.event === 'http' && r.meta.route.endsWith('/metrics')), 'own ingest is not timed');
    // A slow upload counts from its first byte: the timer runs before the body parser.
    const slowId = await createSession(siteKey);
    const { publicKey: slowKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
    const { x: sx, y: sy } = slowKey.export({ format: 'jwk' });
    assert.strictEqual(await slowPost(`${base}/widget/${slowId}/register/dev`, JSON.stringify({ x: sx, y: sy }), 400), 200);
    await new Promise((r) => setTimeout(r, 1200));
    const slow = (await exportRows()).find((r) => r.session_id === slowId && r.event === 'http' && r.meta.route === '/widget/:id/register/dev');
    assert(slow, 'slow upload timed');
    assert(slow.duration_ms >= 390, `duration ${slow.duration_ms} includes the upload`);
    assert(slow.meta.uploadMs >= 390 && slow.meta.uploadMs <= slow.duration_ms, `uploadMs ${slow.meta.uploadMs}`);
    // A request without a body has no upload time.
    assert(http.length && http.every((r) => r.meta.uploadMs == null || r.meta.uploadMs >= 0));

    const auth = forSession.find((r) => r.event === 'session_authenticated');
    assert.strictEqual(auth.ok, true);
    assert.strictEqual(auth.meta.via, 'register/dev');
    assert(auth.duration_ms >= 0);

    // --- client ingest: JSON from the widget (same origin) ---
    const batch = {
      source: 'web-widget', run: 'run1', context: { ua: 'test', cores: 8 },
      events: [
        { seq: 0, flow: 'verify', event: 'signin_click', t: 10 },
        { seq: 1, flow: 'verify', event: 'passkey_prompt', t: 12, duration: 1500.5, ok: true },
        { seq: 2, flow: 'verify', event: 'prove', t: 1600, duration: 2200, meta: { proofBytes: 80000 } },
        { seq: 3, flow: 'verify', event: 'flow_end', t: 4000, duration: 3990, ok: true },
        { event: 'no_seq', t: 1 },
        { seq: 5, event: 'x'.repeat(100), t: 1 }, // name truncated to 64
        null, 'garbage',
      ],
    };
    let res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(batch) });
    assert.strictEqual(res.status, 200, await res.clone().text());
    assert.deepStrictEqual(await res.json(), { ok: true, accepted: 7 }); // context + 6 events

    // the same batch again as text/plain (a beacon) adds nothing: deduplicated by (session, source, run, seq)
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: JSON.stringify(batch) });
    assert.strictEqual(res.status, 200);
    await new Promise((r) => setTimeout(r, 1200));
    rows = await exportRows();
    const client = rows.filter((r) => r.session_id === id && r.source === 'web-widget');
    // 7 from the first batch; the repeat adds only the row without a seq (nothing to dedupe it by)
    assert.strictEqual(client.length, 8, JSON.stringify(client.map((r) => [r.event, r.seq])));
    assert.strictEqual(client.filter((r) => r.event === 'context').length, 1);
    assert.strictEqual(client.filter((r) => r.event === 'no_seq').length, 2);
    assert.strictEqual(client.find((r) => r.event === 'context').meta.cores, 8);
    const prove = client.find((r) => r.event === 'prove');
    assert.strictEqual(prove.duration_ms, 2200);
    assert.strictEqual(prove.meta.proofBytes, 80000);
    assert.strictEqual(prove.flow, 'verify');
    assert.strictEqual(client.find((r) => r.event.startsWith('xxx')).event.length, 64);

    // a second run of the same seq numbers (page reloaded) is new data
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ ...batch, run: 'run2', events: batch.events.slice(0, 1) }) });
    assert.strictEqual((await res.json()).accepted, 2);

    // --- CORS for the session's origin (the host-page SDK) ---
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'OPTIONS', headers: { Origin: ORIGIN, 'Access-Control-Request-Method': 'POST' } });
    assert.strictEqual(res.status, 204);
    assert.strictEqual(res.headers.get('access-control-allow-origin'), ORIGIN);
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { Origin: 'https://evil.example', 'Content-Type': 'text/plain' }, body: JSON.stringify({ source: 'web-sdk', run: 'r', events: [] }) });
    assert.strictEqual(res.headers.get('access-control-allow-origin'), null);

    // --- validation ---
    res = await fetch(`${base}/widget/${'0'.repeat(32)}/metrics`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(batch) });
    assert.strictEqual(res.status, 404);
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ source: 'server', run: 'r', events: [] }) });
    assert.strictEqual(res.status, 400);
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ source: 'ios-clip', run: 'r', events: new Array(301).fill({ seq: 1, event: 'e', t: 1 }) }) });
    assert.strictEqual(res.status, 400);
    res = await fetch(`${base}/widget/${id}/metrics`, { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body: 'not json' });
    assert.strictEqual(res.status, 400);

    // --- export / summary gating ---
    assert.strictEqual((await fetch(`${base}/metrics/wrong-token/export.ndjson`)).status, 404);
    assert.strictEqual((await fetch(`${base}/metrics/wrong-token/`)).status, 404);
    res = await fetch(`${base}/metrics/${TOKEN}/export.csv?limit=3`);
    assert.strictEqual(res.status, 200);
    const csv = (await res.text()).trim().split('\n');
    assert.strictEqual(csv.length, 4);
    assert(csv[0].startsWith('id,received_at,session_id,source'));
    const page1 = await exportRows('?limit=2');
    assert.strictEqual(page1.length, 2);
    const page2 = await exportRows(`?limit=2&after=${page1[1].id}`);
    assert(page2[0].id > page1[1].id);
    assert.strictEqual((await exportRows('?since=2099-01-01T00:00:00Z')).length, 0);

    res = await fetch(`${base}/metrics/${TOKEN}/summary.json?days=1`);
    assert.strictEqual(res.status, 200);
    const summary = await res.json();
    assert.strictEqual(summary.windowDays, 1);
    assert(summary.flows.ok >= 1);
    const proveStat = summary.events.find((e) => e.source === 'web-widget' && e.event === 'prove');
    assert.strictEqual(proveStat.duration.p50, 2200);
    assert(summary.routes.some((r) => r.route === 'POST /widget/:id/register/dev'));
    const recent = summary.recent.find((f) => f.source === 'web-widget');
    assert.strictEqual(recent.ok, true);
    assert.strictEqual(recent.stages.prove, 2200);
    assert.strictEqual(recent.device, null);
    assert.strictEqual(summary.days.length >= 0, true);
    assert.strictEqual(recent.sessionId, id, 'recent flows carry the full session id (the session view needs it)');

    // --- the Demo tab's data: verified runs of a window ---
    res = await fetch(`${base}/metrics/${TOKEN}/demo.json?since=${encodeURIComponent(new Date(Date.now() - 3600e3).toISOString())}`);
    assert.strictEqual(res.status, 200);
    const demo = await res.json();
    assert(Array.isArray(demo.runs) && Array.isArray(demo.unfinished) && Array.isArray(demo.untimed));
    assert.strictEqual(demo.verified, demo.runs.length + demo.untimed.length);
    assert.strictEqual(demo.outlierRule.factor, 2);
    assert.strictEqual((await (await fetch(`${base}/metrics/${TOKEN}/demo.json?since=2099-01-01T00:00:00Z`)).json()).verified, 0);
    assert.strictEqual((await fetch(`${base}/metrics/${TOKEN}/demo.json?since=2026-01-02T00:00:00Z&until=2026-01-01T00:00:00Z`)).status, 400);
    assert.strictEqual((await fetch(`${base}/metrics/wrong-token/demo.json`)).status, 404);

    // --- step order: the per-flow aggregate (pre-v2 batch: spans placed, flow_end from t − duration) ---
    const order = summary.timelines.find((g) => g.source === 'web-widget' && g.flow === 'verify');
    assert(order, JSON.stringify(summary.timelines));
    assert.strictEqual(order.legacyFlows, order.flows);
    const startOf = (k) => order.steps.find((s) => s.key === k).start.p50;
    assert.strictEqual(startOf('signin_click'), 0);
    assert.strictEqual(startOf('passkey_prompt'), 2);
    assert.strictEqual(startOf('prove'), 1590);
    assert(order.steps.findIndex((s) => s.key === 'passkey_prompt') < order.steps.findIndex((s) => s.key === 'prove'));

    // --- one session: server rows and the widget's on one axis ---
    res = await fetch(`${base}/metrics/${TOKEN}/session.json?id=${id.slice(0, 10)}`);
    assert.strictEqual(res.status, 200, await res.clone().text());
    const tl = await res.json();
    assert.strictEqual(tl.sessionId, id);
    assert.strictEqual(tl.matched, id);
    assert(tl.lanes.some((l) => l.source === 'server'));
    assert(tl.lanes.some((l) => l.source === 'web-widget'));
    assert(tl.items.some((i) => i.key === 'http POST /widget/:id/register/dev'));
    assert(tl.items.some((i) => i.key === 'prove'));
    for (let i = 1; i < tl.items.length; i++) assert(tl.items[i - 1].start <= tl.items[i].start, 'items in start order');
    assert.strictEqual(tl.items.find((i) => i.event === 'session_created').start, 0);
    assert.strictEqual((await fetch(`${base}/metrics/${TOKEN}/session.json?id=nothex!`)).status, 400);
    assert.strictEqual((await fetch(`${base}/metrics/${TOKEN}/session.json?id=${'f'.repeat(32)}`)).status, 404);
    assert.strictEqual((await fetch(`${base}/metrics/wrong-token/session.json?id=${id}`)).status, 404);

    console.log(`ok (${path.basename(__filename)})`);
  } catch (e) {
    console.error(e);
    console.error('--- server output ---\n' + output);
    process.exitCode = 1;
  } finally {
    server.kill();
  }
})();
