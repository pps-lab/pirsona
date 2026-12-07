// Latency instrumentation for the verification flows, stored in the app database (Postgres in
// production, metrics_events in db.js) so we can report end-to-end numbers later.
//
// Three producers write the same row shape:
//   server      — requestTimer() times every widget / registry request; server.js records session and
//                 proof-verification events through record().
//   web clients — the widget iframe, the host-page SDK and the phone page (widget/src/metrics.ts)
//                 batch their events and POST them to /widget/:id/metrics (ingestHandler()).
//   iOS         — the app and the App Clip (ios/Shared/Metrics.swift) post to the same endpoint.
//
// A row: { sessionId, source, run, seq, flow, event, tMs, durationMs, bytesUp, bytesDown, ok, meta }.
//   source  'server' | 'web-widget' | 'web-sdk' | 'web-mobile' | 'ios-app' | 'ios-clip'
//   run     a per-page / per-launch random id, so a client's seq numbers are unique per session
//   seq     the client's event counter; (session, source, run, seq) dedupes a batch that is sent twice
//   tMs     the client's offset from the start of its flow (ms); null for server rows
//   meta    small JSON: route/status for requests, timings a stage reports, the client context
//
// Writes are buffered and inserted in batches off the request path. Reading: exportRows() for the
// NDJSON/CSV export, summarize() for the dashboard and sessionTimeline() for one session's steps
// (all behind METRICS_TOKEN in server.js; the timelines are built in metrics-timeline.js).

const db = require('./db');
const timeline = require('./metrics-timeline');

const FLUSH_INTERVAL_MS = 1000;
const FLUSH_MAX_ROWS = 500;
const BUFFER_MAX_ROWS = 20000; // beyond this, new rows are dropped rather than growing without bound

const SOURCES = new Set(['server', 'web-widget', 'web-sdk', 'web-mobile', 'ios-app', 'ios-clip']);
const MAX_EVENTS_PER_BATCH = 300;
const MAX_META_CHARS = 4000;
const MAX_CONTEXT_CHARS = 8000;

let buffer = [];
let flushTimer = null;
let flushing = null;
let dropped = 0;
let disabled = false;

function record(row) {
  if (disabled) return;
  if (!row || !row.source || !row.event) return;
  if (buffer.length >= BUFFER_MAX_ROWS) {
    dropped++;
    return;
  }
  buffer.push({ receivedAt: new Date(), ...row });
  if (buffer.length >= FLUSH_MAX_ROWS) flush().catch(() => {});
  else if (!flushTimer) {
    flushTimer = setTimeout(() => flush().catch(() => {}), FLUSH_INTERVAL_MS);
    if (flushTimer.unref) flushTimer.unref();
  }
}

// Insert everything buffered so far. Concurrent calls share one in-flight insert.
async function flush() {
  if (flushTimer) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  if (flushing) await flushing;
  if (!buffer.length) return 0;
  const rows = buffer;
  buffer = [];
  flushing = (async () => {
    try {
      const n = await db.insertMetrics(rows);
      if (dropped) {
        console.warn(`[metrics] dropped ${dropped} rows while the buffer was full`);
        dropped = 0;
      }
      return n;
    } catch (e) {
      console.error('[metrics] insert failed, rows lost:', e.message);
      return 0;
    } finally {
      flushing = null;
    }
  })();
  return flushing;
}

function setEnabled(on) {
  disabled = !on;
}

// --- Server request timing ---

// Path → route template, so rows group by endpoint and carry no ids. Session and credential ids are
// hex / base64url strings; the query string is dropped.
function routeTemplate(path) {
  return path
    .replace(/^\/widget\/[0-9a-f]{32}(?=\/|$)/, '/widget/:id')
    .replace(/^\/mobile\/[^/]+$/, '/mobile/:id')
    .replace(/^\/android-key\/[0-9a-f]{32}(?=\/|$)/, '/android-key/:id')
    .replace(/^\/v1\/pubkey\/[^/]+$/, '/v1/pubkey/:credentialId')
    .replace(/^\/v1\/credentials\/[^/]+/, '/v1/credentials/:credentialId');
}

function sessionIdFromPath(path, query) {
  const m = /^\/(?:widget|android-key)\/([0-9a-f]{32})(?=\/|$)/.exec(path);
  if (m) return m[1];
  if (path === '/mobile' && query && typeof query.sessionId === 'string') return query.sessionId.slice(0, 64);
  const mm = /^\/mobile\/([0-9a-f]{32})$/.exec(path);
  return mm ? mm[1] : null;
}

const TIMED_PREFIXES = ['/widget', '/android-key/', '/v1/', '/mobile', '/vega/', '/pir/', '/circuits/', '/js/', '/pir-worker.js', '/vega-worker.js'];

function isTimedPath(path) {
  if (path.startsWith('/widget/') && path.endsWith('/metrics')) return false; // our own ingest
  return TIMED_PREFIXES.some(p => path === p || path.startsWith(p));
}

// Express middleware: one 'http' row per response on the verification and registry endpoints and the
// static assets the widget loads (prover and PIR wasm, bundles). Mount before the body parsers and
// the routes: the time runs from the request's headers arriving (the upload's start) to the response
// finishing, and meta.uploadMs is how long of that the body took to arrive (slow phone networks).
function requestTimer() {
  return (req, res, next) => {
    const path = req.path;
    if (!isTimedPath(path)) return next();
    const start = process.hrtime.bigint();
    let bodyEnd = null;
    // Listening for 'end' does not start reading the body; it fires once a parser has read it all.
    req.once('end', () => { bodyEnd = process.hrtime.bigint(); });
    res.on('finish', () => {
      const durationMs = Number(process.hrtime.bigint() - start) / 1e6;
      const reqLen = Number(req.get('content-length'));
      const uploadMs = bodyEnd != null && reqLen > 0 ? Math.round(Number(bodyEnd - start) / 1e3) / 1e3 : null;
      const resLen = Number(res.getHeader('content-length'));
      const ua = req.get('user-agent') || '';
      record({
        sessionId: sessionIdFromPath(path, req.query),
        source: 'server',
        flow: 'http',
        event: 'http',
        durationMs: Math.round(durationMs * 1000) / 1000,
        bytesUp: Number.isFinite(reqLen) ? reqLen : null,
        bytesDown: Number.isFinite(resLen) ? resLen : null,
        ok: res.statusCode < 400,
        meta: {
          method: req.method,
          route: routeTemplate(path),
          status: res.statusCode,
          uploadMs,
          region: req.get('fly-region') || null,
          ua: ua.slice(0, 200) || null,
        },
      });
    });
    next();
  };
}

// --- Client ingest ---

const num = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : null);
const str = (v, max) => (typeof v === 'string' && v.length ? v.slice(0, max) : null);

function clampMeta(meta, maxChars) {
  if (meta == null || typeof meta !== 'object') return null;
  let s;
  try {
    s = JSON.stringify(meta);
  } catch (e) {
    return null;
  }
  if (s.length <= maxChars) return meta;
  return { truncated: true, chars: s.length, head: s.slice(0, maxChars - 100) };
}

// POST /widget/:id/metrics { source, run, context?, events: [{ seq, flow, event, t, duration, bytesUp,
// bytesDown, ok, meta }] }. `lookupSession(id)` must return the session (live or not) or null; a
// batch for an unknown session is refused, so only clients that hold a session id can write rows.
// The body may arrive as text/plain (navigator.sendBeacon / a cross-origin fetch without preflight).
function ingestHandler(lookupSession) {
  return (req, res) => {
    const session = lookupSession(req.params.id);
    if (!session) return res.status(404).json({ error: 'Session not found' });
    let body = req.body;
    if (typeof body === 'string' || Buffer.isBuffer(body)) {
      try {
        body = JSON.parse(body.toString());
      } catch (e) {
        return res.status(400).json({ error: 'Invalid JSON' });
      }
    }
    if (!body || typeof body !== 'object') return res.status(400).json({ error: 'Invalid body' });
    const source = str(body.source, 32);
    if (!SOURCES.has(source) || source === 'server') return res.status(400).json({ error: 'Unknown source' });
    const run = str(body.run, 32) || 'none';
    if (!Array.isArray(body.events) || body.events.length > MAX_EVENTS_PER_BATCH) {
      return res.status(400).json({ error: `events must be an array of at most ${MAX_EVENTS_PER_BATCH}` });
    }
    const rows = [];
    if (body.context && typeof body.context === 'object') {
      rows.push({ sessionId: session.id, source, run, seq: -1, flow: null, event: 'context', meta: clampMeta(body.context, MAX_CONTEXT_CHARS) });
    }
    for (const e of body.events) {
      if (!e || typeof e !== 'object') continue;
      const event = str(e.event, 64);
      if (!event) continue;
      rows.push({
        sessionId: session.id,
        source,
        run,
        seq: Number.isInteger(e.seq) && e.seq >= 0 ? e.seq : null,
        flow: str(e.flow, 32),
        event,
        tMs: num(e.t),
        durationMs: num(e.duration),
        bytesUp: num(e.bytesUp),
        bytesDown: num(e.bytesDown),
        ok: typeof e.ok === 'boolean' ? e.ok : null,
        meta: clampMeta(e.meta, MAX_META_CHARS),
      });
    }
    for (const r of rows) record(r);
    res.json({ ok: true, accepted: rows.length });
  };
}

// --- Export ---

// Async iterator over rows in [since, until), oldest first, in pages.
async function* exportRows({ since = null, until = null, afterId = 0, limit = Infinity, pageSize = 5000 } = {}) {
  await flush();
  let after = afterId;
  let sent = 0;
  while (sent < limit) {
    const rows = await db.exportMetrics({ afterId: after, since, until, limit: Math.min(pageSize, limit - sent) });
    if (!rows.length) return;
    for (const r of rows) yield r;
    sent += rows.length;
    after = rows[rows.length - 1].id;
    if (rows.length < pageSize) return;
  }
}

const CSV_COLUMNS = ['id', 'received_at', 'session_id', 'source', 'run', 'seq', 'flow', 'event', 't_ms', 'duration_ms', 'bytes_up', 'bytes_down', 'ok', 'meta'];
function csvLine(row) {
  return CSV_COLUMNS.map((c) => {
    let v = row[c];
    if (v == null) return '';
    if (typeof v === 'object') v = JSON.stringify(v);
    v = String(v);
    return /[",\n\r]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
  }).join(',');
}

// --- Summary for the dashboard ---

function percentile(sorted, p) {
  if (!sorted.length) return null;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
  return sorted[idx];
}

function stats(values) {
  const v = values.filter((x) => typeof x === 'number' && Number.isFinite(x)).sort((a, b) => a - b);
  if (!v.length) return { n: 0 };
  const sum = v.reduce((a, b) => a + b, 0);
  return {
    n: v.length,
    min: v[0],
    p50: percentile(v, 50),
    p90: percentile(v, 90),
    p99: percentile(v, 99),
    max: v[v.length - 1],
    mean: sum / v.length,
  };
}

const round = (x, d = 1) => (x == null ? null : Math.round(x * 10 ** d) / 10 ** d);
function roundStats(s) {
  const out = { n: s.n };
  for (const k of ['min', 'p50', 'p90', 'p99', 'max', 'mean']) if (s[k] != null) out[k] = round(s[k]);
  return out;
}

// Aggregates for the dashboard: per source and event the duration distribution, per route the server
// request distribution, verified flows per day, and the most recent flows with their stage timings.
function summarize(rows, { now = Date.now() } = {}) {
  const byEvent = new Map(); // `${source}\u0000${event}` → { source, event, durations, up, down, ok, fail }
  const byRoute = new Map(); // `${method} ${route}` → { durations, ok, fail, down, up }
  const perDay = new Map(); // day → { source → verified count }
  const flows = new Map(); // `${sessionId}\u0000${source}` → { sessionId, source, start, events: {}, ok, context }
  let first = null;
  let last = null;

  for (const r of rows) {
    const t = Date.parse(r.received_at);
    if (first == null || t < first) first = t;
    if (last == null || t > last) last = t;

    if (r.source === 'server' && r.event === 'http') {
      const key = `${r.meta?.method || '?'} ${r.meta?.route || '?'}`;
      let e = byRoute.get(key);
      if (!e) byRoute.set(key, (e = { route: key, durations: [], up: [], down: [], ok: 0, fail: 0 }));
      e.durations.push(r.duration_ms);
      if (r.bytes_up != null) e.up.push(r.bytes_up);
      if (r.bytes_down != null) e.down.push(r.bytes_down);
      if (r.ok === false) e.fail++;
      else e.ok++;
      continue;
    }

    const key = `${r.source}\u0000${r.event}`;
    let e = byEvent.get(key);
    if (!e) byEvent.set(key, (e = { source: r.source, event: r.event, durations: [], up: [], down: [], ok: 0, fail: 0 }));
    if (r.duration_ms != null) e.durations.push(r.duration_ms);
    if (r.bytes_up != null) e.up.push(r.bytes_up);
    if (r.bytes_down != null) e.down.push(r.bytes_down);
    if (r.ok === false) e.fail++;
    else if (r.ok === true) e.ok++;

    if (r.session_id) {
      // One flow per session: the client's stages and the server's (proof_verified,
      // session_authenticated) side by side. The source is the client that reported, if any.
      let f = flows.get(r.session_id);
      if (!f) flows.set(r.session_id, (f = { sessionId: r.session_id, source: r.source, firstSeen: t, lastSeen: t, flow: null, stages: {}, ok: null, context: null }));
      f.lastSeen = Math.max(f.lastSeen, t);
      f.firstSeen = Math.min(f.firstSeen, t);
      if (f.source === 'server' && r.source !== 'server') f.source = r.source;
      if (r.source !== 'server' && r.flow && (!f.flow || f.flow === 'session')) f.flow = r.flow;
      if (r.event === 'context') f.context = r.meta;
      else if (r.duration_ms != null && f.stages[r.event] == null) f.stages[r.event] = round(r.duration_ms);
      if (r.event === 'session_authenticated' && f.ok == null) f.ok = true;
      if (r.event === 'flow_end') {
        // The SDK's 'mount' flow wraps the widget's: it names the flow only when nothing else did.
        if (r.source !== 'web-sdk' || f.ok == null) {
          f.ok = r.ok;
          f.flow = r.flow || f.flow;
        }
        if (r.ok) {
          const day = new Date(t).toISOString().slice(0, 10);
          let d = perDay.get(day);
          if (!d) perDay.set(day, (d = {}));
          d[r.source] = (d[r.source] || 0) + 1;
        }
      }
    }
  }

  const events = [...byEvent.values()]
    .map((e) => ({ source: e.source, event: e.event, ok: e.ok, fail: e.fail, duration: roundStats(stats(e.durations)), bytesUp: roundStats(stats(e.up)), bytesDown: roundStats(stats(e.down)) }))
    .sort((a, b) => a.source.localeCompare(b.source) || a.event.localeCompare(b.event));
  const routes = [...byRoute.values()]
    .map((e) => ({ route: e.route, ok: e.ok, fail: e.fail, duration: roundStats(stats(e.durations)), bytesUp: roundStats(stats(e.up)), bytesDown: roundStats(stats(e.down)) }))
    .sort((a, b) => b.ok + b.fail - (a.ok + a.fail));
  const days = [...perDay.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([day, counts]) => ({ day, ...counts }));
  const recent = [...flows.values()]
    .filter((f) => Object.keys(f.stages).length)
    .sort((a, b) => b.lastSeen - a.lastSeen)
    .slice(0, 60)
    .map((f) => ({
      sessionId: f.sessionId,
      source: f.source,
      flow: f.flow,
      at: new Date(f.firstSeen).toISOString(),
      ok: f.ok,
      stages: f.stages,
      device: f.context ? (f.context.model || f.context.platform || null) : null,
      network: f.context?.connection?.effectiveType || f.context?.network || null,
    }));
  const flowsEnded = [...flows.values()].filter((f) => f.ok != null);
  const journeys = timeline.journeyTimelines(rows);
  return {
    generatedAt: new Date(now).toISOString(),
    rows: rows.length,
    window: { from: first == null ? null : new Date(first).toISOString(), to: last == null ? null : new Date(last).toISOString() },
    flows: { total: flowsEnded.length, ok: flowsEnded.filter((f) => f.ok).length, failed: flowsEnded.filter((f) => !f.ok).length },
    events,
    routes,
    days,
    recent,
    // Step order and overlap per client and flow (metrics-timeline.js).
    timelines: timeline.flowTimelines(rows),
    journeys,
    // Verified sessions that could not be timed end to end (no start tap, or never shown).
    journeysUnshown: journeys.unshown,
  };
}

// --- Demo results: one line per verified run in a time window ---

const mean = (xs) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : null);
function median(xs) {
  if (!xs.length) return null;
  const v = [...xs].sort((a, b) => a - b);
  return v.length % 2 ? v[(v.length - 1) / 2] : (v[v.length / 2 - 1] + v[v.length / 2]) / 2;
}
// A run is an outlier when it took more than this many times the median of its kind of flow.
const OUTLIER_FACTOR = 2;
const OUTLIER_MIN_RUNS = 3;
// The taps and launches that show a visitor started a flow.
const ATTEMPT_EVENTS = new Set(['first_click', 'invocation', 'verify_tap', 'register_tap', 'prove_tap', 'create_tap']);

// Every verified run whose start tap falls in [since, until): the time from the visitor's first
// touch of the widget (the touch that starts the PIR upload, else the start tap) until the server
// accepted the proof, with the devices involved; plus the averages, the outliers, the verified
// sessions that could not be timed and the attempts that never verified. Benchmark runs are left out.
// The session was authenticated by registering a credential, not by a proof.
const registered = (x) => /^register\//.test(x.via || '');
function demoRuns(rows, { since = null, until = null, now = Date.now() } = {}) {
  const lo = since ? Date.parse(since) : -Infinity;
  const hi = until ? Date.parse(until) : Infinity;
  const inWindow = (at) => { const t = Date.parse(at); return t >= lo && t < hi; };
  const journeys = timeline.journeyTimelines(rows);

  const runs = [];
  for (const g of journeys) {
    if (!g.client || g.client === 'web-widget bench') continue;
    for (const x of g.sessions) {
      const m = x.milestones;
      if (m.authenticated == null || !x.at || !inWindow(x.at)) continue;
      const lead = Math.max(0, -(x.touch || 0));
      const from = (v) => (v == null ? null : round(v + lead));
      runs.push({
        // When the visitor first touched the widget.
        at: new Date(Date.parse(x.at) - lead).toISOString(),
        // A first visit registers the device instead of proving (no PIR, no proof): its own kind
        // of flow, whichever way the visitor got there ("appclip-register").
        sessionId: x.sessionId, flow: registered(x) && x.flow !== 'register' ? `${x.flow}-register` : x.flow, client: x.client,
        registration: registered(x),
        device: x.devices.client || x.devices.widget, startedOn: x.devices.client ? x.devices.widget : null,
        ms: from(m.authenticated),
        // ms from the first touch.
        points: { startTap: round(lead), opened: from(m.opened), tap: from(m.tap), verified: from(m.authenticated), shown: from(m.shown) },
        exactStart: x.exactStart, retried: x.retried, slowest: x.slowest, outlier: false,
      });
    }
  }
  runs.sort((a, b) => a.at.localeCompare(b.at));

  const byFlow = new Map();
  for (const r of runs) byFlow.set(r.flow, [...(byFlow.get(r.flow) || []), r]);
  for (const list of byFlow.values()) {
    if (list.length < OUTLIER_MIN_RUNS) continue;
    const med = median(list.map((r) => r.ms));
    for (const r of list) r.outlier = r.ms > OUTLIER_FACTOR * med;
  }
  const statsOf = (list) => {
    const all = list.map((r) => r.ms);
    const usual = list.filter((r) => !r.outlier).map((r) => r.ms);
    return {
      n: list.length, mean: round(mean(all)), median: round(median(all)), min: round(Math.min(...all)), max: round(Math.max(...all)),
      outliers: list.length - usual.length, meanWithoutOutliers: round(mean(usual)),
    };
  };
  const grouped = (keyOf, labelOf) => {
    const m = new Map();
    for (const r of runs) {
      const k = keyOf(r);
      if (!m.has(k)) m.set(k, { ...labelOf(r), list: [] });
      m.get(k).list.push(r);
    }
    return [...m.values()].map(({ list, ...label }) => ({ ...label, ...statsOf(list) })).sort((a, b) => b.n - a.n);
  };

  const untimed = (journeys.unshown || []).filter((u) => inWindow(u.at))
    .map((u) => ({ at: u.at, sessionId: u.sessionId, client: u.client, reason: u.reason }));

  // Started, never verified: a start tap or an app launch on a session without a proof.
  const unfinished = [];
  for (const [rootId, fam] of timeline.sessionFamilies(rows)) {
    if (fam.some((r) => r.event === 'session_authenticated')) continue;
    const started = fam.filter((r) => r.source !== 'server' && ATTEMPT_EVENTS.has(r.event));
    const failed = fam.find((r) => r.event === 'flow_end' && r.ok === false);
    if (!started.length && !failed) continue;
    const ctx = fam.find((r) => r.event === 'context' && r.meta?.bench);
    if (ctx) continue;
    const created = fam.find((r) => r.source === 'server' && r.event === 'session_created' && r.session_id === rootId);
    const at = created?.received_at || fam.reduce((a, r) => (r.received_at < a ? r.received_at : a), fam[0].received_at);
    if (!inWindow(at)) continue;
    const err = failed?.meta?.error ? String(failed.meta.error) : null;
    unfinished.push({
      at, sessionId: rootId,
      clients: [...new Set(fam.filter((r) => r.source !== 'server').map((r) => r.source))],
      // An NSError prints its message in quotes; anything else is short enough as it is.
      error: err ? (/"([^"]{4,120})"/.exec(err)?.[1] || err.slice(0, 120)) : null,
      // The session lives five minutes: until then the visitor may still finish.
      open: !failed && now - Date.parse(at) < 5 * 60 * 1000,
    });
  }
  unfinished.sort((a, b) => a.at.localeCompare(b.at));

  return {
    generatedAt: new Date(now).toISOString(),
    since: since || null, until: until || null,
    verified: runs.length + untimed.length,
    outlierRule: { factor: OUTLIER_FACTOR, minRuns: OUTLIER_MIN_RUNS },
    stats: runs.length ? statsOf(runs) : { n: 0 },
    byFlow: grouped((r) => r.flow, (r) => ({ flow: r.flow })),
    byDevice: grouped((r) => `${r.device?.name || r.client}\u0000${r.flow}`, (r) => ({ device: r.device?.name || null, os: r.device?.os || null, client: r.client, flow: r.flow })),
    runs, untimed, unfinished,
  };
}

// Every row of one session and its handoff sessions (parent and children), on one time axis.
async function sessionTimeline(id) {
  await flush();
  const found = await db.sessionMetrics(id);
  if (found.error) return found;
  return { ...timeline.sessionTimeline(found.rows, { rootId: found.rootId }), matched: found.matched };
}

module.exports = {
  record, flush, setEnabled, requestTimer, ingestHandler, exportRows, csvLine, CSV_COLUMNS, summarize, routeTemplate, stats,
  sessionTimeline, demoRuns,
};
