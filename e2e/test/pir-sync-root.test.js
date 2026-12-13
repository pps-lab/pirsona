// Root reconciliation without loading the prover or starting an HTTP server.
const assert = require('node:assert/strict');
process.env.PIR_INTERNAL_URL = 'http://pir.test';
process.env.PIR_ADMIN_TOKEN = 'test-token-test-token';
const root = '0x' + '12'.repeat(32);
let remote = { ready: true, root, epoch: 1 };
let builds = 0;
let snapshots = 0;
global.fetch = async (url, init) => {
  assert.equal(init.headers.Authorization, 'Bearer test-token-test-token');
  if (url.endsWith('/internal/snapshot')) {
    let body = '';
    for await (const chunk of init.body) body += chunk;
    const [header] = body.trim().split('\n').map(JSON.parse);
    assert.equal(header.root, root);
    assert.equal(header.count, 0);
    snapshots++;
    remote = { ready: true, root, epoch: remote.epoch + 1 };
  } else {
    assert.equal(url, 'http://pir.test/internal/status');
  }
  return { ok: true, text: async () => JSON.stringify(remote) };
};
const sync = require('../pir-sync');
const idle = async () => {
  for (let i = 0; i < 100; i++) {
    if (sync.status().synced) return;
    await new Promise(resolve => setImmediate(resolve));
  }
  throw new Error('boot reconciliation did not finish');
};
(async () => {
  sync.start({ cachedRoot: () => root, buildTree: async () => {
    builds++;
    return { root, keys: [] };
  } });
  await idle();
  assert.equal(builds, 0, 'matching root should use the cached tree');
  assert.equal(sync.status().lastRoot, root);
  remote.root = '0x' + '34'.repeat(32);
  assert.equal(await sync.reconcile(), true);
  assert.equal(snapshots, 1, 'mismatch must trigger a snapshot');
  assert.equal(builds, 1);
  remote.ready = false;
  assert.equal(await sync.reconcile(), true);
  assert.equal(snapshots, 2, 'unready service must receive a snapshot');
  assert.equal(sync.status().lastEpoch, 3);
  assert.equal(await sync.reconcile(), true);
  assert.equal(snapshots, 2, 'matching roots must not resend snapshots');
  assert.equal('serviceRoot' in sync.status(), false);
  assert.equal('synthetic' in sync.status(), false);
  console.log('single-root synchronization passed');
})().catch(error => { console.error(error); process.exitCode = 1; });
