// Step order and overlap (metrics-timeline.js): placing client rows from both timing versions,
// splitting runs into flows, the per-flow aggregate, aligning a session's clients to the server
// clock, and the session timeline's order and overlaps.
// Run: npm run test:metrics-timeline
const assert = require('assert');
const { runItems, flowInstances, flowTimelines, journeyTimelines, sessionTimeline, syncFromRequests } = require('../metrics-timeline');

const SID = 'a'.repeat(32);
const KID = 'b'.repeat(32);
const T0 = Date.parse('2026-11-08T12:00:00.000Z'); // root session created (server clock)
const iso = (ms) => new Date(ms).toISOString();

// A client row as the export returns it.
let nextId = 1;
function row(source, run, seq, event, t, duration = null, extra = {}) {
  return {
    id: nextId++, received_at: extra.received_at || iso(T0 + 60000), session_id: extra.session || SID, source, run, seq,
    flow: extra.flow ?? 'verify', event, t_ms: t, duration_ms: duration,
    bytes_up: null, bytes_down: null, ok: extra.ok ?? null, meta: extra.meta ?? null,
  };
}
// A server row: recorded when it ended (endMs on the server clock).
function srow(event, endMs, duration = null, meta = null, session = SID) {
  return {
    id: nextId++, received_at: iso(endMs), session_id: session, source: 'server', run: null, seq: null,
    flow: event === 'http' ? 'http' : 'session', event, t_ms: null, duration_ms: duration, bytes_up: null, bytes_down: null, ok: true, meta,
  };
}

// The widget's verify flow as the v2 client records it (t = start for everything with a duration).
// Clock: the widget's t = 0 sits at server time T0 + 300 (THETA). The visitor hovers at 900
// (early PIR upload), clicks at 2000.
const THETA = T0 + 300;
function widgetRunV2(run = 'w1', opts = {}) {
  const ctx = { tv: 2, epochMs: THETA + (opts.skew ?? 0), ua: 'test' };
  return [
    row('web-widget', run, -1, 'context', null, null, { flow: null, meta: ctx }),
    row('web-widget', run, 0, 'page_load', -180, 220, { flow: null }),
    row('web-widget', run, 1, 'http', 40, 60, { flow: null, ok: true, meta: { path: '/widget/:id/config', status: 200 } }),
    row('web-widget', run, 2, 'widget_ready', 0, 110, { flow: null }),
    row('web-widget', run, 3, 'pir_upload_start', 900, null, { flow: null, meta: { reason: 'pointerenter' } }),
    row('web-widget', run, 4, 'signin_click', 2000),
    row('web-widget', run, 5, 'http', 2001, 80, { ok: true, meta: { path: '/widget/:id/verify/start', status: 200 } }),
    row('web-widget', run, 6, 'passkey_prompt', 2085, 1500, { ok: true }),
    row('web-widget', run, 7, 'pir_retrieve', 3590, 700, { ok: true }),
    // reported after pir_retrieve, each with its own start
    row('web-widget', run, 8, 'pir_wasm_load', 905, 150),
    row('web-widget', run, 9, 'pir_keygen', 1055, 400),
    row('web-widget', run, 10, 'pir_upload', 1460, 2100, { meta: { round: 'params' } }),
    row('web-widget', run, 11, 'pir_params', 1455, 2200, { ok: true }),
    row('web-widget', run, 12, 'pir_lookup', 3655, 400, { ok: true }),
    row('web-widget', run, 13, 'pir_path', 4055, 230, { ok: true }),
    row('web-widget', run, 14, 'pir_decode', 4000, 50, { meta: { round: 'lookup' } }),
    row('web-widget', run, 15, 'pir_decode', 4250, 30, { meta: { round: 'path' } }),
    row('web-widget', run, 16, 'prover_wasm_load', 2010, 300, { meta: opts.noStart ? { noStart: true } : null }),
    row('web-widget', run, 17, 'prover_setup', 2310, 1200),
    row('web-widget', run, 18, 'prover_wait', 4290, 0),
    row('web-widget', run, 19, 'prove', 4290, 2200, { ok: true }),
    row('web-widget', run, 20, 'proof_submit', 6495, 300, { ok: true, meta: { path: '/widget/:id/verify/proof', status: 200 } }),
    row('web-widget', run, 21, 'resources', 6800, null, { meta: { resources: [] } }),
    row('web-widget', run, 22, 'flow_end', 2000, 4800, { ok: true }),
  ];
}
// What the server saw of that flow, on its own clock (server = widget t + THETA).
function serverRows() {
  return [
    srow('session_created', T0, null, { kind: 'widget', parentId: null, origin: 'https://shop.example' }),
    srow('http', THETA + 40 + 50, 12, { method: 'GET', route: '/widget/:id/config', status: 200 }),
    srow('http', THETA + 2001 + 70, 20, { method: 'POST', route: '/widget/:id/verify/start', status: 200 }),
    srow('proof_verified', THETA + 6495 + 260, 180, { proofType: 'zk-webauthn-v2' }),
    srow('session_authenticated', THETA + 6495 + 262, THETA + 6495 + 262 - T0, { via: 'verify/proof' }),
    srow('http', THETA + 6495 + 270, 240, { method: 'POST', route: '/widget/:id/verify/proof', status: 200 }),
  ];
}

// --- placing rows ---
{
  const { items, tv, epochMs } = runItems(widgetRunV2());
  assert.strictEqual(tv, 2);
  assert.strictEqual(epochMs, THETA);
  const by = (k) => items.find((i) => i.key === k);
  assert.strictEqual(by('pir_keygen').start, 1055, 'v2: t is the start');
  assert.strictEqual(by('pir_keygen').end, 1455);
  assert.strictEqual(by('flow_end').start, 2000);
  assert.strictEqual(by('pir_upload_start').point, true);
  assert(!items.some((i) => i.event === 'context' || i.event === 'resources'), 'context and resources are not steps');
  assert(by('pir_decode lookup') && by('pir_decode path'), 'PIR decode keyed per round');
  assert(by('http /widget/:id/verify/start'), 'requests keyed by route');

  const flagged = runItems(widgetRunV2('w1', { noStart: true })).items.find((i) => i.key === 'prover_wasm_load');
  assert.strictEqual(flagged.placed, false, 'v2 rows without a known start stay off the axis');
}

// Before timing version 2: spans carried their start, end-marks their end, other marks are unknown.
{
  const legacy = [
    row('web-widget', 'old', -1, 'context', null, null, { flow: null, meta: { ua: 'x' } }),
    row('web-widget', 'old', 0, 'signin_click', 2000),
    row('web-widget', 'old', 1, 'passkey_prompt', 2085, 1500),
    row('web-widget', 'old', 2, 'prover_setup', 4290, 1200), // recorded at the wait: true start unknown
    row('web-widget', 'old', 3, 'prover_wait', 4290, 300), // recorded when the wait ended
    row('web-widget', 'old', 4, 'pir_lookup', 4300, 400),
    row('web-widget', 'old', 5, 'flow_end', 6800, 4800, { ok: true }), // recorded at the end
  ];
  const { items, tv } = runItems(legacy);
  assert.strictEqual(tv, 1);
  const by = (k) => items.find((i) => i.key === k);
  assert.strictEqual(by('passkey_prompt').start, 2085);
  assert.strictEqual(by('prover_wait').start, 3990);
  assert.strictEqual(by('flow_end').start, 2000);
  assert.strictEqual(by('prover_setup').placed, false);
  assert.strictEqual(by('pir_lookup').placed, false);

  const agg = flowTimelines(legacy).find((g) => g.source === 'web-widget' && g.flow === 'verify');
  assert.strictEqual(agg.legacyFlows, 1);
  assert.deepStrictEqual(agg.unplaced.map((u) => u.key).sort(), ['pir_lookup', 'prover_setup']);
  assert(!agg.steps.some((s) => s.key === 'prover_setup'), 'unplaced steps are not drawn');
}

// --- flows within a run: a failed attempt, then a verified one ---
{
  const rows = [
    row('web-widget', 'r', -1, 'context', null, null, { flow: null, meta: { tv: 2 } }),
    row('web-widget', 'r', 0, 'widget_ready', 0, 100, { flow: null }),
    row('web-widget', 'r', 1, 'signin_click', 1000),
    row('web-widget', 'r', 2, 'passkey_prompt', 1001, 3000, { ok: false }),
    row('web-widget', 'r', 3, 'flow_end', 1000, 3002, { ok: false }),
    row('web-widget', 'r', 4, 'signin_click', 9000),
    row('web-widget', 'r', 5, 'passkey_prompt', 9001, 900, { ok: true }),
    row('web-widget', 'r', 6, 'flow_end', 9000, 1200, { ok: true }),
  ];
  const inst = flowInstances(runItems(rows).items);
  assert.strictEqual(inst.length, 2);
  assert.deepStrictEqual(inst[0].items.map((i) => i.event), ['widget_ready', 'signin_click', 'passkey_prompt', 'flow_end']);
  const g = flowTimelines(rows)[0];
  assert.strictEqual(g.flows, 1, 'only verified flows are aggregated');
  const prompt = g.steps.find((s) => s.key === 'passkey_prompt');
  assert.strictEqual(prompt.start.p50, 1, 'offsets are from the verified flow\'s own click');
  assert.strictEqual(prompt.duration.p50, 900);
}

// --- the per-flow aggregate: order and overlaps ---
{
  // Three verified flows; in the third the PIR parameter upload is slow and still running when the
  // proof starts, so "pir_upload params ∥ prove" holds in 1 of 3.
  const runs = [widgetRunV2('f1'), widgetRunV2('f2'), widgetRunV2('f3')];
  const slow = runs[2].find((r) => r.event === 'pir_upload');
  slow.duration_ms = 3000; // 1460 → 4460, past prove's start at 4290
  const g = flowTimelines(runs.flat()).find((x) => x.source === 'web-widget' && x.flow === 'verify');
  assert.strictEqual(g.flows, 3);
  assert.strictEqual(g.legacyFlows, 0);
  const keys = g.steps.map((s) => s.key);
  // Ordered by median start relative to the click.
  assert.deepStrictEqual(keys.slice(0, 8), [
    'page_load', 'widget_ready', 'http /widget/:id/config', 'pir_upload_start', 'pir_wasm_load', 'pir_keygen', 'pir_params', 'pir_upload params',
  ]);
  assert(keys.indexOf('signin_click') < keys.indexOf('passkey_prompt'));
  assert(keys.indexOf('passkey_prompt') < keys.indexOf('pir_retrieve'));
  assert(keys.indexOf('pir_retrieve') < keys.indexOf('pir_lookup'));
  assert(keys.indexOf('prove') < keys.indexOf('proof_submit'));
  const step = (k) => g.steps.find((s) => s.key === k);
  assert.strictEqual(step('signin_click').start.p50, 0);
  assert.strictEqual(step('page_load').start.p50, -2180, 'before the click is negative');
  assert.strictEqual(step('flow_end').duration.p50, 4800);

  const ov = (a, b) => step(a).overlaps.find((o) => o.key === b);
  // The early upload runs under the passkey prompt in every flow.
  assert.deepStrictEqual(pick(ov('pir_upload params', 'passkey_prompt')), { flows: 3, of: 3 });
  // Prover setup overlaps the prompt; the lookup runs inside the retrieval.
  assert.strictEqual(ov('prover_setup', 'passkey_prompt').flows, 3);
  assert.strictEqual(ov('pir_lookup', 'pir_retrieve').inside, 3);
  assert.strictEqual(ov('pir_retrieve', 'pir_lookup').contains, 3);
  // Only the slow flow has the upload still going when proving starts.
  assert.deepStrictEqual(pick(ov('prove', 'pir_upload params')), { flows: 1, of: 3 });
  // Back to back is not overlap: prove ends at 6490, proof_submit starts at 6495; prompt → retrieval touch.
  assert.strictEqual(ov('prove', 'proof_submit'), undefined);
  assert.strictEqual(ov('passkey_prompt', 'pir_retrieve'), undefined);
  // The flow envelope overlaps everything, so it is not listed.
  assert.strictEqual(ov('prove', 'flow_end'), undefined);
  // Moments (no duration) have no overlaps.
  assert.deepStrictEqual(step('signin_click').overlaps, []);
}
function pick(o) {
  return o && { flows: o.flows, of: o.of };
}

// --- clock alignment from requests ---
{
  const { items } = runItems(widgetRunV2());
  const server = serverRows().filter((r) => r.event === 'http').map((r) => {
    const end = Date.parse(r.received_at);
    return { event: 'http', route: r.meta.route, start: end - r.duration_ms, end, duration: r.duration_ms };
  });
  const s = syncFromRequests(items, server);
  assert.strictEqual(s.pairs, 3);
  assert(Math.abs(s.theta - THETA) <= s.uncertaintyMs, `θ ${s.theta - T0} vs ${THETA - T0} ± ${s.uncertaintyMs}`);
  // Tightest bound: /verify/proof server [THETA+6525, +6765] in client [6495, 6795] → θ − THETA ∈ [−30, 30];
  // /config server [+78, +90] in [40, 100] → [−10, 38]; /verify/start [+2051, +2071] in [2001, 2081] → [−10, 50].
  assert.strictEqual(s.uncertaintyMs, 20);
  assert.strictEqual(s.theta - THETA, 10);

  // A request the server didn't see, and a server row the client didn't time, don't break it.
  const extra = [...server, { event: 'http', route: '/widget/:id/verify/start', start: T0 + 50000, end: T0 + 50010, duration: 10 }];
  assert.strictEqual(syncFromRequests(items, extra).theta - THETA, 10);
  assert.strictEqual(syncFromRequests(items, []), null);
}

// --- one session: server, widget (aligned on requests), SDK (same device), phone (device clock) ---
{
  // The widget's device clock is 2 s fast; the SDK on the same machine shares that error.
  const SKEW = 2000;
  const widget = widgetRunV2('w1', { skew: SKEW });
  const SDK_THETA = T0 - 400; // SDK page started 400 ms before the session existed
  const sdk = [
    row('web-sdk', 's1', -1, 'context', null, null, { flow: null, meta: { tv: 2, epochMs: SDK_THETA + SKEW } }),
    row('web-sdk', 's1', 0, 'session_resolve', 0, 380, { flow: 'mount', ok: true }),
    row('web-sdk', 's1', 1, 'iframe_ready', 380, 600, { flow: 'mount', ok: true }),
    row('web-sdk', 's1', 2, 'flow_end', 0, 7600, { flow: 'mount', ok: true }),
  ];
  // A phone that joined through a handoff child session: no requests the server timed, so only its
  // device clock places it (page load at 1000–1300, under the widget's PIR key generation).
  const phone = [
    row('web-mobile', 'p1', -1, 'context', null, null, { session: KID, flow: null, meta: { tv: 2, epochMs: T0 + 1000 } }),
    row('web-mobile', 'p1', 0, 'page_load', 0, 300, { session: KID, flow: null }),
  ];
  const rows = [
    ...serverRows(), ...widget, ...sdk, ...phone,
    srow('session_created', T0 + 900, null, { kind: 'mobile', parentId: SID }, KID),
  ];
  const tl = sessionTimeline(rows, { rootId: SID });
  assert.strictEqual(tl.sessionId, SID);
  assert.strictEqual(tl.start, iso(T0));
  assert.deepStrictEqual(tl.sessions.map((s) => s.id).sort(), [SID, KID]);

  const lane = (src) => tl.lanes.find((l) => l.source === src);
  assert.strictEqual(lane('web-widget').sync.method, 'requests');
  assert.strictEqual(lane('web-widget').sync.uncertaintyMs, 20);
  assert.strictEqual(lane('web-sdk').sync.method, 'same-device');
  assert.strictEqual(lane('web-mobile').sync.method, 'device-clock');
  assert.strictEqual(lane('web-mobile').sync.uncertaintyMs, null);

  const it = (lanePrefix, key) => tl.items.find((i) => i.lane.startsWith(lanePrefix) && i.key === key);
  // Widget steps land on the server clock to within the alignment (truth: widget t + 300).
  assert(Math.abs(it('web-widget', 'signin_click').start - 2300) <= 20);
  assert(Math.abs(it('web-widget', 'prove').start - 4590) <= 20);
  // The SDK, via the widget's measured skew, despite its own clock being 2 s off (truth: t − 400).
  assert(Math.abs(it('web-sdk', 'session_resolve').start - -400) <= 20, `sdk at ${it('web-sdk', 'session_resolve').start}`);
  // Server steps from received_at − duration.
  assert.strictEqual(it('server', 'proof_verified').start, 300 + 6495 + 260 - 180);
  assert.strictEqual(it('server', 'session_created').point, true);

  // Global order by start, numbered.
  for (let i = 1; i < tl.items.length; i++) assert(tl.items[i - 1].start <= tl.items[i].start);
  assert.deepStrictEqual(tl.items.map((i) => i.order), tl.items.map((_, i) => i + 1));

  // Overlaps: same clock exact; across clocks flagged approx when within the alignment's uncertainty.
  const prove = it('web-widget', 'prove');
  const setup = it('web-widget', 'prover_setup');
  const prompt = it('web-widget', 'passkey_prompt');
  assert(setup.overlaps.some((o) => o.order === prompt.order && !o.approx && o.ms === 1200));
  assert(!prove.overlaps.some((o) => o.order === it('web-widget', 'proof_submit').order), 'back to back is not overlap');
  const submit = it('web-widget', 'proof_submit');
  const verified = it('server', 'proof_verified');
  const cross = submit.overlaps.find((o) => o.order === verified.order);
  assert(cross && cross.ms === 180 && !cross.approx, 'server verification sits inside the upload, beyond the ±20 ms');
  // A short server request well inside its client request is certain even though it lasts < 20 ms…
  const cfg = it('web-widget', 'http /widget/:id/config');
  const scfg = it('server', 'http GET /widget/:id/config');
  assert.strictEqual(cfg.overlaps.find((o) => o.order === scfg.order).approx, false);
  // …and so is one 31 ms inside a client step's edge ([2351, 2371] in prover_wasm_load [2320, 2620])…
  const vstart = it('server', 'http POST /widget/:id/verify/start');
  assert.strictEqual(vstart.overlaps.find((o) => o.order === it('web-widget', 'prover_wasm_load').order).approx, false);
  // …but one within the ±20 ms of a client step's edge could fall either side of it: a server
  // request at [3885, 3905] against the passkey prompt ending at 3895.
  const edge = sessionTimeline([...rows, srow('http', T0 + 3905, 20, { method: 'GET', route: '/v1/other', status: 200 })], { rootId: SID });
  const ePrompt = edge.items.find((i) => i.key === 'passkey_prompt');
  const eReq = edge.items.find((i) => i.key === 'http GET /v1/other');
  assert.strictEqual(eReq.start, 3885);
  assert.strictEqual(ePrompt.end, 3895);
  assert.strictEqual(eReq.overlaps.find((o) => o.order === ePrompt.order).approx, true);
  // Anything against the phone (device clock, unknown error) is approximate.
  const phoneLoad = it('web-mobile', 'page_load');
  assert(phoneLoad.overlaps.length > 0 && phoneLoad.overlaps.every((o) => o.approx));
  // Envelopes (flow_end, session_authenticated) list no overlaps and aren't listed as overlapping.
  assert.deepStrictEqual(it('web-widget', 'flow_end').overlaps, []);
  const envOrders = tl.items.filter((i) => ['flow_end', 'session_authenticated'].includes(i.event)).map((i) => i.order);
  assert(!tl.items.some((i) => i.overlaps.some((o) => envOrders.includes(o.order))));
}

// --- end to end: from the tap that starts the widget, every client and the server on one clock ---
{
  // A widget from before first_click, without a checkbox_click: the clock starts at the click that
  // started the flow (2000). The PIR upload that a hover started at 900 does not count.
  const old = journeyTimelines([...serverRows(), ...widgetRunV2('w1')]);
  assert.strictEqual(old.length, 1);
  const j = old[0];
  assert.strictEqual(j.flow, 'verify');
  assert.strictEqual(j.flows, 1);
  assert.strictEqual(j.fromFirstClick, 0);
  assert.strictEqual(j.total.p50, 6800 - 2000);
  const step = (g, id) => g.steps.find((x) => x.key === id);
  assert.strictEqual(step(j, 'web-widget|signin_click').start.p50, 0);
  assert.strictEqual(step(j, 'web-widget|signin_click').source, 'web-widget');
  assert.strictEqual(step(j, 'web-widget|signin_click').step, 'signin_click');
  // Server steps on the same axis, to within the widget's alignment (±20 ms).
  assert(Math.abs(step(j, 'server|proof_verified').start.p50 - (6495 + 260 - 180 - 2000)) <= 20);
  assert(step(j, 'server|http POST /widget/:id/verify/start'));
  // Everything over before the start tap is left out: page load, the config request, session
  // creation, the hover that started the PIR upload and the PIR steps already done by then.
  for (const gone of ['web-widget|page_load', 'web-widget|http /widget/:id/config', 'server|http GET /widget/:id/config', 'server|session_created', 'web-widget|widget_ready', 'web-widget|pir_upload_start', 'web-widget|pir_keygen']) {
    assert(!step(j, gone), `${gone} is before the start tap`);
  }
  // Still running at the click: the parameter upload (1455–3655), from before 0.
  assert.strictEqual(step(j, 'web-widget|pir_params').start.p50, 1455 - 2000);
  // session_authenticated spans from the session's creation: only its end, as a moment.
  const auth = step(j, 'server|session_authenticated');
  assert(auth.point && Math.abs(auth.start.p50 - (6495 + 262 - 2000)) <= 20);
  // Server verification inside the client's upload: an overlap across clocks that survives the error.
  const ov = step(j, 'web-widget|proof_submit').overlaps.find((o) => o.key === 'server|proof_verified');
  assert(ov && ov.flows === 1 && !ov.approx);

  // Not even when a press started it: only the checkbox tap starts the widget.
  const pressed = widgetRunV2('w1').map((r) => (r.event === 'pir_upload_start' ? { ...r, meta: { reason: 'pointerdown' } } : r));
  assert.strictEqual(journeyTimelines([...serverRows(), ...pressed])[0].total.p50, 6800 - 2000);
  // An older widget's checkbox_click.
  const box = [...widgetRunV2('w1'), row('web-widget', 'w1', 23, 'checkbox_click', 1200, null, { flow: null })];
  const boxed = journeyTimelines([...serverRows(), ...box])[0];
  assert.strictEqual(boxed.total.p50, 6800 - 1200);
  assert.strictEqual(boxed.fromFirstClick, 0);

  // With the first_click mark, the clock starts there.
  const w = widgetRunV2('w1');
  w.push(row('web-widget', 'w1', 23, 'first_click', 850, null, { flow: null, meta: { ready: true, appClip: false } }));
  const exact = journeyTimelines([...serverRows(), ...w])[0];
  assert.strictEqual(exact.fromFirstClick, 1);
  assert.strictEqual(exact.total.p50, 6800 - 850);
  assert.strictEqual(step(exact, 'web-widget|first_click').start.p50, 0);
  assert.strictEqual(step(exact, 'web-widget|pir_upload_start').start.p50, 50);
}
{
  // App Clip: the widget opens the clip and polls; the clip proves on its own clock and posts the proof.
  const S2 = 'c'.repeat(32);
  const W2 = T0 + 300; // widget t 0 on the server clock
  const C2 = T0 + 1500; // clip t 0 on the server clock
  const r = (src, run, seq, ev, t, d, extra = {}) => row(src, run, seq, ev, t, d, { session: S2, flow: 'appclip', ...extra });
  const rows = [
    srow('session_created', T0, null, { kind: 'widget', parentId: null }, S2),
    r('web-widget', 'w', -1, 'context', null, null, { flow: null, meta: { tv: 2, epochMs: W2 + 5000 } }),
    r('web-widget', 'w', 0, 'first_click', 500, null, { flow: null, meta: { ready: true, appClip: true } }),
    r('web-widget', 'w', 1, 'appclip_open', 600, null, { ok: true }),
    ...[1000, 2000, 3000].flatMap((t, i) => [
      r('web-widget', 'w', 2 + i, 'http', t, 50, { ok: true, meta: { path: '/widget/:id/status', status: 200 } }),
      srow('http', W2 + t + 40, 10, { method: 'GET', route: '/widget/:id/status', status: 200 }, S2),
    ]),
    r('web-widget', 'w', 5, 'flow_end', 600, 3500, { ok: true }),
    r('ios-clip', 'c', -1, 'context', null, null, { flow: null, meta: { tv: 2, epochMs: C2 - 3000 } }),
    r('ios-clip', 'c', 0, 'prover_setup', 100, 800),
    r('ios-clip', 'c', 1, 'proof_submit', 1200, 200, { ok: true, meta: { path: '/v1/appclip/proof', status: 200 } }),
    srow('http', C2 + 1350, 100, { method: 'POST', route: '/v1/appclip/proof', status: 200 }, S2),
  ];
  const [j] = journeyTimelines(rows);
  assert.strictEqual(j.flow, 'appclip');
  assert.deepStrictEqual(j.sources.sort(), ['ios-clip', 'server', 'web-widget']);
  assert.strictEqual(j.total.p50, 3600);
  const step = (id) => j.steps.find((x) => x.key === id);
  // The clip's steps, relative to the start tap on the other device (truth 800 = 1500 + 100 − 300 − 500).
  assert(Math.abs(step('ios-clip|prover_setup').start.p50 - 800) <= 30, `clip setup at ${step('ios-clip|prover_setup').start.p50}`);
  assert.strictEqual(step('ios-clip|prover_setup').unaligned, 0);
  // The widget's polls merge into one bar: first start to last end, three times.
  const poll = step('web-widget|http /widget/:id/status');
  assert.deepStrictEqual(poll.times, { p50: 3, max: 3 });
  assert.strictEqual(poll.start.p50, 500);
  assert.strictEqual(poll.end.p50, 2550);
  assert.strictEqual(step('server|http GET /widget/:id/status').times.p50, 3);
  // The session view reports where the widget was started.
  const tl = sessionTimeline(rows, { rootId: S2 });
  assert.strictEqual(tl.firstClicks.length, 1);
  assert.strictEqual(tl.firstClicks[0].event, 'first_click');
  assert(Math.abs(tl.firstClicks[0].start - 800) <= 20);
}

{
  // An App Clip build that reports no rows (21.1): only its requests on the server, under its own
  // User-Agent. The widget that opened it never shows verified (the visitor did not go back to the
  // tab); the page the clip returned to opens on the verified session and does. Real case: 3039ee77.
  const S3 = 'd'.repeat(32);
  const W = T0 + 100; // widget t 0 on the server clock
  const R = W + 66000; // the returned page's t 0
  const UA = 'PirsonaClip/21.1 CFNetwork/3896.100.1.2.1 Darwin/27.0.0';
  const r = (src, run, seq, ev, t, d, extra = {}) => row(src, run, seq, ev, t, d, { session: S3, flow: null, ...extra });
  const s = (ev, end, d, meta) => srow(ev, end, d, meta, S3);
  const cfg = (end, ua = null) => s('http', end, 2, { method: 'GET', route: '/widget/:id/config', status: 200, ua });
  const widget = (polls) => [
    r('web-widget', 'w', -1, 'context', null, null, { meta: { tv: 2, epochMs: W + 400 } }),
    r('web-widget', 'w', 1, 'http', 100, 40, { ok: true, meta: { path: '/widget/:id/config', status: 200 } }),
    r('web-widget', 'w', 2, 'first_click', 2700, null, { meta: { ready: true, appClip: true } }),
    r('web-widget', 'w', 3, 'appclip_open', 2780, null, { flow: 'appclip', ok: true }),
    ...(polls ? [0, 1, 2, 3].flatMap((k) => [
      r('web-widget', 'w', 4 + k, 'relay_request', 2800 + k * 2000 + k * k * 37, 50, { flow: 'appclip', meta: { path: '/widget/:id/status' } }),
      s('http', W + 2800 + k * 2000 + k * k * 37 + 30, 1, { method: 'GET', route: '/widget/:id/status', status: 200 }),
    ]) : []),
  ];
  const rest = [
    s('session_created', T0, null, { kind: 'widget', parentId: null }),
    cfg(W + 130),
    cfg(W + 60000, UA),
    s('http', W + 62000, 1.4, { method: 'POST', route: '/widget/:id/verify/start', status: 200, ua: UA }),
    s('proof_verified', W + 64000 - 5, 900, null),
    s('session_authenticated', W + 64000, 64100, { via: 'verify/appattest/proof', kind: 'widget', parentId: null }),
    s('http', W + 64000 + 2, 914, { method: 'POST', route: '/widget/:id/verify/appattest/proof', status: 200, ua: UA }),
    cfg(R + 130),
    r('web-widget', 'b', -1, 'context', null, null, { meta: { tv: 2, epochMs: R - 300 } }),
    r('web-widget', 'b', 1, 'http', 100, 40, { ok: true, meta: { path: '/widget/:id/config', status: 200 } }),
    r('web-widget', 'b', 2, 'widget_ready', 0, 160, { meta: { returned: true, appClip: true } }),
  ];
  for (const polls of [true, false]) {
    // Without the polls the widget's one /config request fits three server rows (its own, the
    // clip's, the returned page's): the device clock picks its own.
    const all = journeyTimelines([...widget(polls), ...rest]);
    assert.strictEqual(all.length, 1, 'one client, so no all-clients group');
    const [j] = all;
    assert.strictEqual(j.flow, 'appclip');
    assert.strictEqual(j.client, 'ios-clip 21.1');
    assert.deepStrictEqual(j.endVia, { returned: 1 });
    assert(Math.abs(j.total.p50 - (66000 + 160 - 2700)) <= 25, `total ${j.total.p50}`);
    const [x] = j.sessions;
    assert.strictEqual(x.client, 'ios-clip 21.1');
    assert.strictEqual(x.clientRows, false);
    const near = (v, want) => assert(Math.abs(v - want) <= 25, `${v} vs ${want}`);
    near(x.milestones.opened, 60000 - 2 - 2700);
    near(x.milestones.tap, 62000 - 1.4 - 2700);
    near(x.milestones.authenticated, 64000 - 2700);
    near(x.milestones.shown, 66000 + 160 - 2700);
    // The clip's requests are its steps, not the server's (and not merged with the widget's /config).
    assert(j.steps.find((st) => st.key === 'ios-clip|http POST /widget/:id/verify/start'));
    assert(!j.steps.find((st) => st.key === 'server|http POST /widget/:id/verify/start'));
    const ph = (from, to) => j.phases.between.find((p) => p.from === from && p.to === to);
    near(ph('authenticated', 'shown').p50, 2160);
    assert.strictEqual(all.unshown.length, 0);
  }
  // Without the returned page: verified on the server, never shown, so not timed but listed.
  const gone = journeyTimelines([...widget(true), ...rest.filter((x) => x.run !== 'b' && !(x.meta?.route === '/widget/:id/config' && !x.meta.ua && x.received_at > iso(W + 1000)))]);
  assert.strictEqual(gone.length, 0);
  assert.deepStrictEqual(gone.unshown.map((u) => [u.client, u.reason]), [['ios-clip 21.1', 'never shown in the widget']]);
  // A sync with a single request and three equally good server rows: the device clock decides.
  const one = syncFromRequests([{ event: 'http', placed: true, point: false, start: 100, end: 140, duration: 40, meta: { path: '/a' } }],
    [0, 60000, 66000].map((t) => ({ route: '/a', start: t + 110, end: t + 112, duration: 2 })), 60000);
  assert(Math.abs(one.theta - 60000) <= 30 && one.ambiguous);
}
{
  // The end-to-end benchmark is its own client, apart from visitors.
  const bench = widgetRunV2('w1').map((r) => (r.event === 'context' ? { ...r, meta: { ...r.meta, bench: true, mockPasskey: true } } : r));
  const [j] = journeyTimelines([...serverRows(), ...bench]);
  assert.strictEqual(j.client, 'web-widget bench');
  assert.strictEqual(journeyTimelines([...serverRows(), ...widgetRunV2('w1')])[0].client, 'web-widget');
}

// --- Demo results (metrics.js demoRuns): first touch → server verified, per run ---
{
  const { demoRuns } = require('../metrics');
  const near = (v, want, tol = 60) => assert(Math.abs(v - want) <= tol, `${v} vs ${want}`);
  const rows = [...serverRows(), ...widgetRunV2('w1')];
  const [j] = journeyTimelines(rows);
  // The hover that started the PIR upload came 1.1 s before the click.
  near(j.sessions[0].touch, 900 - 2000);
  assert.deepStrictEqual(j.sessions[0].devices, { widget: null, client: null }, 'a User-Agent that names no browser');
  // The early parameter upload and the proof both took 2.2 s: the first reported wins.
  assert.deepStrictEqual(j.sessions[0].slowest, { source: 'web-widget', step: 'pir_params', ms: 2200 });

  const now = T0 + 3600 * 1000;
  const d = demoRuns(rows, { since: iso(T0 - 1000), now });
  assert.strictEqual(d.verified, 1);
  assert.strictEqual(d.runs.length, 1);
  const r = d.runs[0];
  // Hover at 900, proof accepted at 6495 + 262 on the widget's clock.
  near(r.ms, 6495 + 262 - 900);
  near(r.points.startTap, 1100);
  near(Date.parse(r.at), THETA + 900);
  assert.strictEqual(r.points.opened, null, 'the widget proved itself: no app to open');
  assert.strictEqual(r.outlier, false);
  assert.strictEqual(d.stats.n, 1);
  near(d.stats.mean, r.ms, 1);
  // Outside the window: nothing.
  assert.strictEqual(demoRuns(rows, { since: iso(T0 + 60000), now }).runs.length, 0);
  assert.strictEqual(demoRuns(rows, { since: iso(T0 - 1000), until: iso(T0), now }).verified, 0);

  // A session authenticated by a registration is its own kind of run, apart from the proofs.
  const reg = rows.map((x) => (x.event === 'session_authenticated' ? { ...x, meta: { via: 'register/appattest/complete' } } : x));
  const dr = demoRuns(reg, { since: iso(T0 - 1000), now });
  assert.deepStrictEqual([dr.runs[0].flow, dr.runs[0].registration], ['verify-register', true]);
  assert.deepStrictEqual([r.flow, r.registration], ['verify', false]);

  // Four runs of one flow, one of them slow: an outlier, left out of the second average. The
  // devices come from the context rows.
  const UA = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36';
  const many = [];
  [0, 0, 0, 30000].forEach((extra, i) => {
    const sid = String(i + 1).repeat(32);
    const shift = i * 120000;
    const late = (ms) => ms + shift + extra;
    for (const x of serverRows()) {
      const proof = x.event === 'proof_verified' || x.event === 'session_authenticated' || x.meta?.route === '/widget/:id/verify/proof';
      many.push({ ...x, session_id: sid, received_at: iso(Date.parse(x.received_at) + shift + (proof ? extra : 0)) });
    }
    for (const x of widgetRunV2(`w${i}`)) {
      const y = { ...x, session_id: sid };
      if (y.event === 'context') y.meta = { ...y.meta, epochMs: THETA + shift, ua: UA };
      if (y.event === 'proof_submit') y.t_ms += extra;
      if (y.event === 'prove') y.duration_ms += extra;
      if (y.event === 'flow_end') y.duration_ms += extra;
      many.push(y);
    }
  });
  const m = demoRuns(many, { since: iso(T0 - 1000), now: T0 + 3600 * 1000 });
  assert.strictEqual(m.runs.length, 4);
  assert.deepStrictEqual(m.runs.map((x) => x.outlier), [false, false, false, true]);
  assert.strictEqual(m.stats.outliers, 1);
  near(m.stats.meanWithoutOutliers, 5857);
  near(m.stats.mean, 5857 + 30000 / 4);
  assert.deepStrictEqual(m.runs[3].slowest.step, 'prove');
  assert.deepStrictEqual([m.runs[0].device.name, m.runs[0].device.os, m.runs[0].startedOn], ['Mac', 'Chrome 156', null]);
  assert.deepStrictEqual(m.byDevice.map((g) => [g.device, g.flow, g.n]), [['Mac', 'verify', 4]]);

  // A start tap without a proof is listed as not verified; a failed flow says why.
  const lost = [
    srow('session_created', T0, null, { kind: 'widget', parentId: null }, KID),
    row('web-widget', 'x1', 0, 'first_click', 500, null, { session: KID, flow: null }),
    row('ios-clip', 'c1', 0, 'flow_end', 900, 4000, { session: KID, ok: false, meta: { error: 'transport(Error Domain=NSURLErrorDomain Code=-1001 "The request timed out." UserInfo={})' } }),
  ];
  const u = demoRuns([...rows, ...lost], { since: iso(T0 - 1000), now });
  assert.strictEqual(u.verified, 1);
  assert.deepStrictEqual(u.unfinished.map((x) => [x.sessionId, x.error, x.open, x.clients]), [[KID, 'The request timed out.', false, ['web-widget', 'ios-clip']]]);
}

console.log('ok (metrics-timeline.test.js)');
