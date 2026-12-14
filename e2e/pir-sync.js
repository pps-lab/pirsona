// Pushes credential changes to the PIR service (pir/, a standalone Rust process) over its internal
// HTTP API, so clients can fetch their own key and Merkle path from it without telling anyone which
// credential they hold. Node stays the source of truth: every insert lands in the database
// first (with its stable leaf index) and is then queued here.
//
// Enabled only when PIR_INTERNAL_URL and PIR_ADMIN_TOKEN are both set; otherwise every export is a
// no-op and status() reports { enabled: false }.
//
// Delivery: one FIFO queue with exactly one request in flight. The head is retried with exponential
// backoff (1 s → 30 s) until the service accepts it, so order is preserved — two upserts of one
// credential do not commute. After every 5 consecutive failures, and
// on a timer (PIR_RECONCILE_MS, default 60 s) while the queue is idle, reconcile() compares the
// service's root with ours and streams a full snapshot when they disagree or the service is empty.
//
// Internal API of the Rust service (bearer token):
//   GET    /internal/status                 → { ready, height, root, leafCount, epoch }
//   POST   /internal/credentials            { leafIndex, credentialId, x, y } → { root, epoch }
//                                           507 = cuckoo table full: logged and dropped
//   PUT    /internal/snapshot               NDJSON: header line { height, count, root }, then one
//                                           { leafIndex, credentialId, x, y } per credential in leaf
//                                           order; 409 = its root differs from the header's root
const { Readable } = require('stream');

const BASE = (process.env.PIR_INTERNAL_URL || '').replace(/\/+$/, '');
const TOKEN = process.env.PIR_ADMIN_TOKEN || '';
const enabled = !!(BASE && TOKEN);

const HEIGHT = require('./merkle').TREE_DEPTH;
const RECONCILE_MS = Number(process.env.PIR_RECONCILE_MS) || 60000;
const RETRY_MIN_MS = Number(process.env.PIR_RETRY_MIN_MS) || 1000;
const RETRY_MAX_MS = 30000;
const FAILURES_BEFORE_RECONCILE = 5;
const REQUEST_TIMEOUT_MS = 30000;
const SNAPSHOT_TIMEOUT_MS = 10 * 60 * 1000;

const log = (...args) => console.log('[pirsona] PIR sync:', ...args);
const warn = (...args) => console.warn('[pirsona] PIR sync:', ...args);

// Provided by server.js via start(): cachedRoot() returns the root of the tree it last built (or
// null) without touching the database; buildTree() returns { root, keys } for the current database
// (fingerprint-cached, so it only hashes when a credential changed), keys index-aligned with null holes.
let hooks = null;

const queue = []; // { leafIndex, credentialId, x, y, seq }
let nextSeq = 0; // items with seq < N were committed to the database before the N-th enqueue
let busy = false; // a request (queue head or reconcile) is in flight
let retryTimer = null;
let reconcileTimer = null;
let reconcileRequested = false;
let consecutiveFailures = 0;

// With the PIR service's fill (PIR_FILL, for measurements against a full credential set) its tree
// holds generated credentials besides ours. It then reports `credentialRoot` (our credentials alone,
// what we compare) next to `root` (the filled tree, which proofs are made against: `serviceRoot`,
// which the app accepts). Without a fill there is one root and `fill` stays 0.
const state = { lastOk: false, lastError: null, lastRoot: null, lastEpoch: null, serviceRoot: null, fill: 0 };
const ourRoot = (res) => (res && typeof res.credentialRoot === 'string' ? res.credentialRoot : res && res.root);

function status() {
  return {
    enabled,
    synced: enabled && state.lastOk && queue.length === 0,
    queueLength: queue.length,
    lastError: state.lastError,
    lastRoot: state.lastRoot,
    lastEpoch: state.lastEpoch,
    // Only with the service's fill: without it there is one root.
    ...(state.fill ? { serviceRoot: state.serviceRoot, fill: state.fill } : {}),
  };
}

class HttpError extends Error {
  constructor(status, body) {
    super(`HTTP ${status}${body ? `: ${String(body).slice(0, 200)}` : ''}`);
    this.status = status;
    this.body = body;
  }
}

async function request(method, path, { json, stream, timeoutMs = REQUEST_TIMEOUT_MS } = {}) {
  const headers = { Authorization: `Bearer ${TOKEN}` };
  const init = { method, headers, signal: AbortSignal.timeout(timeoutMs) };
  if (json !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(json);
  } else if (stream) {
    headers['Content-Type'] = 'application/x-ndjson';
    init.body = Readable.toWeb(Readable.from(stream));
    init.duplex = 'half';
  }
  const res = await fetch(BASE + path, init);
  const text = await res.text();
  if (!res.ok) throw new HttpError(res.status, text);
  return text ? JSON.parse(text) : {};
}

function markOk(res) {
  state.lastOk = true;
  state.lastError = null;
  if (res && typeof ourRoot(res) === 'string') state.lastRoot = ourRoot(res);
  if (res && typeof res.root === 'string') {
    state.fill = res.fill || 0;
    state.serviceRoot = state.fill ? res.root : null;
  }
  if (res && res.epoch !== undefined) state.lastEpoch = res.epoch;
  consecutiveFailures = 0;
}

function markFailed(err) {
  state.lastOk = false;
  state.lastError = err.message;
  consecutiveFailures++;
}

const b64url = (bytes) => Buffer.from(bytes).toString('base64url');

// --- Queue ---

function enqueue(item) {
  if (!enabled) return;
  queue.push({ ...item, seq: nextSeq++ });
  pump();
}

// x, y: required base64url P-256 coordinates (or bytes).
function enqueueUpsert({ leafIndex, credentialId, x, y }) {
  enqueue({
    leafIndex,
    credentialId,
    x: typeof x === 'string' ? x : b64url(x),
    y: typeof y === 'string' ? y : b64url(y),
  });
}

function sendItem({ leafIndex, credentialId, x, y }) {
  return request('POST', '/internal/credentials', { json: { leafIndex, credentialId, x, y } });
}

// A request that will not succeed on retry: drop the item rather than block everything behind it.
function isPermanent(err) {
  return err instanceof HttpError && err.status >= 400 && err.status < 500 && err.status !== 408 && err.status !== 429;
}

function describe(item) {
  return `upsert leaf ${item.leafIndex} (${item.credentialId})`;
}

function pump() {
  if (!enabled || busy || retryTimer) return;
  if (reconcileRequested) {
    reconcileRequested = false;
    busy = true;
    runReconcile('requested')
      .catch((err) => warn(`reconcile failed: ${err.message}`))
      .finally(() => { busy = false; pump(); });
    return;
  }
  if (queue.length === 0) return;
  busy = true;
  const item = queue[0];
  sendItem(item).then(
    (res) => {
      queue.shift();
      markOk(res);
      busy = false;
      pump();
    },
    (err) => {
      busy = false;
      if (err instanceof HttpError && err.status === 507) {
        warn(`${describe(item)} dropped: PIR service table is full (507). Lookups for it will fall back until the next snapshot.`);
        queue.shift();
        markFailed(err);
        pump();
        return;
      }
      if (isPermanent(err)) {
        warn(`${describe(item)} dropped: ${err.message}`);
        queue.shift();
        markFailed(err);
        pump();
        return;
      }
      markFailed(err);
      const attempt = consecutiveFailures;
      if (attempt % FAILURES_BEFORE_RECONCILE === 0) {
        warn(`${describe(item)} failed ${attempt} times (${err.message}); reconciling`);
        reconcileRequested = true;
        pump();
        return;
      }
      const delay = Math.min(RETRY_MIN_MS * 2 ** (attempt - 1), RETRY_MAX_MS);
      warn(`${describe(item)} failed (${err.message}); retry in ${delay}ms`);
      retryTimer = setTimeout(() => { retryTimer = null; pump(); }, delay);
    },
  );
}

// --- Reconcile ---

// Everything queued before `seq` was in the database when the tree we just compared or sent was
// built, so the service has it (or will, via the snapshot) and the queued copy is redundant.
function dropQueuedBefore(seq) {
  while (queue.length && queue[0].seq < seq) queue.shift();
}

function* snapshotLines({ root, keys }) {
  let count = 0;
  for (const k of keys) if (k) count++;
  yield JSON.stringify({ height: HEIGHT, count, root }) + '\n';
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    if (!k) continue;
    yield JSON.stringify({ leafIndex: i, credentialId: k.id, x: b64url(k.x), y: b64url(k.y) }) + '\n';
  }
}

// Caller holds `busy`. Resolves to true when the service ended up in sync with us.
async function runReconcile(reason) {
  if (!hooks) {
    warn('reconcile before start(); skipped');
    return false;
  }
  let remote;
  try {
    remote = await request('GET', '/internal/status');
  } catch (err) {
    markFailed(err);
    warn(`status check failed (${err.message})`);
    scheduleRetryIfQueued();
    return false;
  }

  // Compare against the root we last built without touching the database. Only when that differs
  // from the service (or we have none yet, or changes are still queued) refresh the tree — cheap
  // when nothing changed, since buildTree is fingerprint-cached — and compare again before deciding
  // a snapshot is needed.
  let seqAtBuild = nextSeq;
  let tree = null;
  let needSnapshot = !remote.ready;
  if (!needSnapshot) {
    let root = hooks.cachedRoot();
    if (root == null || root !== ourRoot(remote) || queue.length > 0) {
      seqAtBuild = nextSeq;
      tree = await hooks.buildTree();
      root = tree.root;
    }
    needSnapshot = root !== ourRoot(remote);
    if (!needSnapshot) {
      markOk(remote);
      if (tree) dropQueuedBefore(seqAtBuild);
      return true;
    }
  }

  if (!tree) {
    seqAtBuild = nextSeq;
    tree = await hooks.buildTree();
  }
  const count = tree.keys.reduce((n, k) => n + (k ? 1 : 0), 0);
  log(`${reason}: ${remote.ready ? `service root ${ourRoot(remote)} ≠ ours ${tree.root}` : 'service not ready'}; sending snapshot of ${count} credentials`);
  try {
    const res = await request('PUT', '/internal/snapshot', { stream: snapshotLines(tree), timeoutMs: SNAPSHOT_TIMEOUT_MS });
    markOk(res);
    dropQueuedBefore(seqAtBuild);
    log(`snapshot accepted (root ${ourRoot(res) || tree.root}, epoch ${res.epoch ?? '?'})`);
    return true;
  } catch (err) {
    markFailed(err);
    if (err instanceof HttpError && err.status === 409) {
      let theirs = null;
      try { theirs = JSON.parse(err.body).root; } catch { /* body wasn't JSON */ }
      console.error(`[pirsona] PIR sync: SNAPSHOT REJECTED (409): the service built root ${theirs || '?'} from our snapshot but we computed ${tree.root}. The service and merkle.js disagree on hashing or leaf placement; PIR lookups will not verify until this is fixed.`);
    } else {
      warn(`snapshot failed (${err.message})`);
    }
    scheduleRetryIfQueued();
    return false;
  }
}

function scheduleRetryIfQueued() {
  if (queue.length === 0 || retryTimer) return;
  const delay = Math.min(RETRY_MIN_MS * 2 ** Math.max(consecutiveFailures - 1, 0), RETRY_MAX_MS);
  retryTimer = setTimeout(() => { retryTimer = null; pump(); }, delay);
}

// Reconcile now, or right after the in-flight request if there is one.
async function reconcile() {
  if (!enabled) return false;
  if (busy) {
    reconcileRequested = true;
    return false;
  }
  busy = true;
  try {
    return await runReconcile('reconcile');
  } finally {
    busy = false;
    pump();
  }
}

// Called once by server.js after listen: runs the boot reconcile and starts the idle timer.
function start(h) {
  hooks = h;
  if (!enabled) return;
  log(`enabled (${BASE}); reconciling every ${RECONCILE_MS}ms while idle`);
  reconcile().catch((err) => warn(`boot reconcile failed: ${err.message}`));
  reconcileTimer = setInterval(() => {
    if (busy || retryTimer || queue.length > 0) return;
    reconcile().catch((err) => warn(`reconcile failed: ${err.message}`));
  }, RECONCILE_MS);
  reconcileTimer.unref();
}

module.exports = { enabled, enqueueUpsert, reconcile, status, start, HEIGHT };
