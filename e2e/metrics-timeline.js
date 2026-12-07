// Step order and overlap from the metrics rows (metrics.js): where each step sits in time, for one
// session (sessionTimeline) and as the typical shape of a flow per client (flowTimelines).
//
// Placing a client row: `t_ms` is ms since that page / launch started (its own clock).
//   timing version 2 (context.tv = 2, widget/src/metrics.ts, ios/Shared/Metrics.swift): `t_ms` is
//     the start of every row with a duration; a row whose start the client did not know carries
//     meta.noStart and is left off the axis.
//   before that: spans carried their start, and a few marks were recorded the moment they ended
//     (start = t − duration). The other marks with a duration (PIR rounds and key generation, prover
//     wasm / setup, page load) were reported after the fact, so their true start is unknown: they
//     are counted as "not placed" rather than drawn at a time they did not run.
// Server rows are recorded when the step ends: start = received_at − duration.

// Before timing version 2: events recorded through span() (t = start) on any client.
const LEGACY_SPANS = new Set([
  'http', 'proof_submit', 'passkey_support', 'passkey_prompt', 'passkey_create_prompt', 'prove',
  'pir_retrieve', 'directory_lookup', 'session_resolve', 'iframe_ready',
  'generate_signing_key', 'appattest_generate_key', 'appattest_attest', 'biometric_prompt',
]);
// Before timing version 2: marks recorded the moment they ended (t = end).
const LEGACY_END_MARKS = new Set(['flow_end', 'relay_request', 'prover_wait', 'widget_ready']);
// Rows that are not steps.
const NOT_STEPS = new Set(['context', 'resources']);
// Rows that span the whole flow or session: they overlap everything, so overlap lists skip them.
const ENVELOPES = new Set(['flow_end', 'session_authenticated', 'session_completed']);
// Client rows that are requests to this server (they bracket a server 'http' row of the same route).
// relay_request: a call through the OHTTP relay (widget/src/widget.ts), the widget's status polls
// among them — without those, a widget that timed only its /config request could pair it with the
// App Clip's or a returned page's /config and land a minute off.
const REQUEST_EVENTS = new Set(['http', 'proof_submit', 'relay_request']);
// The tap that starts the widget: the checkbox, which leads to the passkey screen or the App Clip /
// phone handoff (widget/src/widget.ts first_click, recorded the moment it happens). Widgets from
// before it existed: their checkbox_click (recorded once the session was known, so late after an
// early tap), else the start of the flow (begin(): a create link starts without a tap).
const FIRST_CLICK = 'first_click';
const CLICK_FALLBACK = new Set(['checkbox_click', 'signin_click', 'create_click', 'phone_click', 'appclip_open']);
// Clients that run on the same device as the widget, so share its clock (the SDK hosts the iframe).
const SAME_DEVICE = { 'web-sdk': 'web-widget', 'web-widget': 'web-sdk' };

const round1 = (x) => (x == null ? null : Math.round(x * 10) / 10);

// Identity of a step across flows: the event, plus the route for requests and the round for the
// PIR rows that repeat per round.
function stepKey(event, meta) {
  const m = meta || {};
  if ((event === 'http' || event === 'relay_request') && m.path) return `${event} ${m.path}`;
  if ((event === 'pir_upload' || event === 'pir_decode') && m.round) return `${event} ${m.round}`;
  return event;
}

// The steps of one client run (rows sharing session, source and run), in seq order, each with
// start / end on the run's clock (null when it can't be placed).
function runItems(rows) {
  const ctx = rows.find((r) => r.event === 'context');
  const tv = Number(ctx?.meta?.tv) || 1;
  const items = [];
  for (const r of rows) {
    if (NOT_STEPS.has(r.event) || r.t_ms == null) continue;
    const d = r.duration_ms;
    const point = d == null;
    let start = r.t_ms;
    let placed = true;
    if (!point) {
      if (tv >= 2) placed = !r.meta?.noStart;
      else if (LEGACY_END_MARKS.has(r.event)) start = r.t_ms - d;
      else if (!LEGACY_SPANS.has(r.event)) placed = false;
    }
    items.push({
      key: stepKey(r.event, r.meta), event: r.event, flow: r.flow, seq: r.seq, ok: r.ok,
      start: placed ? start : null, end: placed ? (point ? start : start + d) : null, duration: d, point, placed,
      bytesUp: r.bytes_up, bytesDown: r.bytes_down, meta: r.meta, receivedAt: Date.parse(r.received_at),
    });
  }
  items.sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
  const epochMs = Number(ctx?.meta?.epochMs);
  return { items, tv, epochMs: Number.isFinite(epochMs) ? epochMs : null, context: ctx?.meta || null };
}

// Splits a run into flow instances: every step up to and including a flow_end belongs to that flow
// (so the steps before the click, like page load and the early PIR upload, belong to the first).
function flowInstances(items) {
  const out = [];
  let cur = [];
  for (const it of items) {
    cur.push(it);
    if (it.event === 'flow_end') {
      out.push({ items: cur, end: it });
      cur = [];
    }
  }
  if (cur.length) out.push({ items: cur, end: null });
  return out;
}

// Overlap of two placed intervals in ms (> 0 means they ran at the same time for that long).
function overlapMs(a, b) {
  return Math.min(a.end, b.end) - Math.max(a.start, b.start);
}
const isInterval = (it) => it.placed && !it.point && it.end > it.start && !ENVELOPES.has(it.event);

function quantile(sorted, p) {
  if (!sorted.length) return null;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil(p * sorted.length) - 1));
  return sorted[idx];
}

function groupRuns(rows) {
  const runs = new Map();
  for (const r of rows) {
    if (r.source === 'server' || !r.session_id) continue;
    const key = `${r.session_id}\u0000${r.source}\u0000${r.run}`;
    let run = runs.get(key);
    if (!run) runs.set(key, (run = { sessionId: r.session_id, source: r.source, run: r.run, rows: [] }));
    run.rows.push(r);
  }
  return runs;
}

// Step statistics over many flows (instances: { origin, items }), each item { id, key, event, point,
// placed, start, end, duration, ok, lane?, unc? } on one clock per instance. Per step: start and end
// relative to the instance's origin, duration, and — from the individual instances, not the
// medians — which steps ran at the same time, and how often. A step repeated within one instance is
// either its own step ("key #2", per client) or, with mergeRepeats, one bar from its first start to
// its last end (polls, PIR rounds across devices). Across two clocks (different lanes) an overlap
// only counts if it survives the alignment error (see sessionTimeline); otherwise it is `approx`.
function aggregateSteps(instances, { minShare = 0.1, mergeRepeats = false } = {}) {
  const steps = new Map();
  const both = new Map(); // `${a}\u0000${b}` → instances where both were intervals
  const over = new Map(); // same key → instances where they surely overlapped
  const approxOver = new Map(); // same key → instances where they overlapped within the alignment error
  const inside = new Map(); // `${a}\u0000${b}` → instances where a ran entirely inside b
  const unplaced = new Map();
  for (const inst of instances) {
    const seen = new Map();
    const occ = [];
    const here = new Map(); // id → merged step in this instance
    for (const it of inst.items) {
      const base = it.id || it.key;
      const nth = (seen.get(base) || 0) + 1;
      seen.set(base, nth);
      const id = nth === 1 || mergeRepeats ? base : `${base} #${nth}`;
      if (!it.placed) {
        if (nth === 1 || !mergeRepeats) unplaced.set(id, (unplaced.get(id) || 0) + 1);
        continue;
      }
      const h = here.get(id);
      if (!h) here.set(id, { id, it, start: it.start, end: it.end, times: 1, fail: it.ok === false });
      else {
        h.start = Math.min(h.start, it.start);
        h.end = Math.max(h.end, it.end);
        h.times++;
        if (it.ok === false) h.fail = true;
      }
      if (isInterval(it)) occ.push({ id, start: it.start, end: it.end, lane: it.lane, unc: it.unc });
    }
    for (const h of here.values()) {
      let s = steps.get(h.id);
      if (!s) steps.set(h.id, (s = { id: h.id, key: h.it.key, event: h.it.event, source: h.it.source, starts: [], durations: [], ends: [], times: [], fail: 0, unaligned: 0 }));
      s.starts.push(h.start - inst.origin);
      s.ends.push(h.end - inst.origin);
      if (!h.it.point || h.times > 1) s.durations.push(h.times > 1 ? h.end - h.start : h.it.duration);
      s.times.push(h.times);
      if (h.fail) s.fail++;
      if (h.it.lane != null && (h.it.offsetUnc !== undefined ? h.it.offsetUnc : h.it.unc) === null) s.unaligned++;
    }
    const ivIds = [...new Set(occ.map((o) => o.id))];
    for (const x of ivIds) for (const y of ivIds) if (x !== y) { const k = `${x}\u0000${y}`; both.set(k, (both.get(k) || 0) + 1); }
    const sure = new Set(), near = new Set(), ins = new Set();
    for (let i = 0; i < occ.length; i++) {
      for (let j = i + 1; j < occ.length; j++) {
        const a = occ[i], b = occ[j];
        if (a.id === b.id || overlapMs(a, b) <= 0) continue;
        let approx = false;
        if (a.lane !== b.lane) {
          const u = a.unc == null || b.unc == null ? null : a.unc + b.unc;
          approx = u == null || !(a.end - b.start > u && b.end - a.start > u);
        }
        for (const [x, y] of [[a, b], [b, a]]) {
          const k = `${x.id}\u0000${y.id}`;
          (approx ? near : sure).add(k);
          if (!approx && x.start >= y.start && x.end <= y.end) ins.add(k);
        }
      }
    }
    for (const k of sure) over.set(k, (over.get(k) || 0) + 1);
    for (const k of near) if (!sure.has(k)) approxOver.set(k, (approxOver.get(k) || 0) + 1);
    for (const k of ins) inside.set(k, (inside.get(k) || 0) + 1);
  }

  const n = instances.length;
  const listed = [...steps.values()].filter((s) => s.starts.length >= Math.max(1, Math.ceil(minShare * n)));
  const rows = listed.map((s) => {
    const st = [...s.starts].sort((a, b) => a - b);
    const du = [...s.durations].sort((a, b) => a - b);
    const en = [...s.ends].sort((a, b) => a - b);
    const tm = [...s.times].sort((a, b) => a - b);
    const overlaps = [];
    for (const o of listed) {
      if (o.id === s.id) continue;
      const k = `${s.id}\u0000${o.id}`;
      const c = over.get(k) || 0;
      const ap = approxOver.get(k) || 0;
      if (!c && !ap) continue;
      const ov = { key: o.id, flows: c, of: both.get(k), inside: inside.get(k) || 0, contains: inside.get(`${o.id}\u0000${s.id}`) || 0 };
      if (ap) ov.approx = ap;
      overlaps.push(ov);
    }
    overlaps.sort((a, b) => (b.flows + (b.approx || 0)) / b.of - (a.flows + (a.approx || 0)) / a.of || b.flows - a.flows);
    const row = {
      key: s.id, event: s.event, point: s.durations.length === 0, n: s.starts.length, fail: s.fail,
      start: { p10: round1(quantile(st, 0.1)), p50: round1(quantile(st, 0.5)), p90: round1(quantile(st, 0.9)) },
      duration: du.length ? { p50: round1(quantile(du, 0.5)), p90: round1(quantile(du, 0.9)) } : null,
      end: { p50: round1(quantile(en, 0.5)), p90: round1(quantile(en, 0.9)) },
      overlaps,
    };
    if (mergeRepeats) {
      row.source = s.source;
      row.step = s.key;
      row.times = { p50: quantile(tm, 0.5), max: tm[tm.length - 1] };
      row.unaligned = s.unaligned;
    }
    return row;
  });
  rows.sort((a, b) => a.start.p50 - b.start.p50 || (a.end.p50 - b.end.p50) || a.key.localeCompare(b.key));
  return {
    steps: rows,
    hidden: steps.size - listed.length,
    unplaced: [...unplaced.entries()].map(([key, count]) => ({ key, count })).sort((a, b) => b.count - a.count),
  };
}

// The typical flow per (client, flow): for every flow that ended verified, each step relative to the
// flow's start (the user's click: begin()). Steps in fewer than `minShare` of the flows are counted
// but not listed.
function flowTimelines(rows, { minShare = 0.1 } = {}) {
  const groups = new Map();
  for (const run of groupRuns(rows).values()) {
    const { items, tv } = runItems(run.rows);
    for (const inst of flowInstances(items)) {
      if (!inst.end || inst.end.ok !== true || !inst.end.placed) continue;
      const flow = inst.end.flow || 'unknown';
      const gk = `${run.source}\u0000${flow}`;
      let g = groups.get(gk);
      if (!g) groups.set(gk, (g = { source: run.source, flow, instances: [], legacy: 0 }));
      g.instances.push({ origin: inst.end.start, items: inst.items });
      if (tv < 2) g.legacy++;
    }
  }
  const out = [];
  for (const g of groups.values()) {
    out.push({ source: g.source, flow: g.flow, flows: g.instances.length, legacyFlows: g.legacy, ...aggregateSteps(g.instances, { minShare }) });
  }
  return out.sort((a, b) => b.flows - a.flows);
}

// --- One session ---

// Offset θ that puts a client run on the server clock (server ms = client t + θ), from the requests
// the client timed and the server timed too: the server's handling lies inside the client's request,
// so each pair bounds θ to [s.end − c.end, s.start − c.start]. Takes the θ range consistent with
// the most requests (the pairing is not known: retries, polls); among equals, the one nearest the
// device clock's θ (`hint`, from the context's epochMs) when known, else the narrowest.
function syncFromRequests(items, serverHttp, hint = null) {
  const intervals = [];
  items.forEach((c, ci) => {
    if (!REQUEST_EVENTS.has(c.event) || !c.placed || c.point || !c.meta?.path) return;
    for (const s of serverHttp) {
      if (s.route !== c.meta.path || s.duration > c.duration) continue;
      const lo = s.end - c.end;
      const hi = s.start - c.start;
      if (lo <= hi) intervals.push({ ci, lo, hi });
    }
  });
  if (!intervals.length) return null;
  // Walk the axis in order: each endpoint, then the open range up to the next one. Count the
  // requests consistent with each; consecutive pieces with the same requests form one range.
  const xs = [...new Set(intervals.flatMap((i) => [i.lo, i.hi]))].sort((a, b) => a - b);
  const pieces = [];
  for (let k = 0; k < xs.length; k++) {
    pieces.push([xs[k], xs[k], xs[k]]);
    if (k + 1 < xs.length) pieces.push([xs[k], xs[k + 1], (xs[k] + xs[k + 1]) / 2]);
  }
  const ranges = [];
  for (const [lo, hi, probe] of pieces) {
    const set = new Set(intervals.filter((i) => i.lo <= probe && probe <= i.hi).map((i) => i.ci));
    const last = ranges[ranges.length - 1];
    if (last && last.hi === lo && sameSet(last.set, set)) last.hi = hi;
    else ranges.push({ lo, hi, set });
  }
  const most = Math.max(...ranges.map((r) => r.set.size));
  const best = ranges.filter((r) => r.set.size === most);
  // Two separate ranges explain the same number of requests (e.g. identical polls, or one /config
  // request that the widget, the App Clip and a returned page all made): nearest the device clock,
  // else the narrowest.
  const dist = (r) => (hint == null ? 0 : hint < r.lo ? r.lo - hint : hint > r.hi ? hint - r.hi : 0);
  best.sort((a, b) => dist(a) - dist(b) || (a.hi - a.lo) - (b.hi - b.lo));
  const r = best[0];
  return {
    theta: (r.lo + r.hi) / 2, uncertaintyMs: round1((r.hi - r.lo) / 2), pairs: most,
    requests: new Set(intervals.map((i) => i.ci)).size, ambiguous: best.length > 1,
  };
}
function sameSet(a, b) {
  if (a.size !== b.size) return false;
  for (const x of a) if (!b.has(x)) return false;
  return true;
}

// Everything a session recorded, from the server and every client (its handoff child sessions
// included), on one time axis: ms since the root session was created, on the server's clock.
function sessionTimeline(rows, { rootId = null } = {}) {
  const created = rows.filter((r) => r.source === 'server' && r.event === 'session_created');
  const sessions = created.map((r) => ({ id: r.session_id, kind: r.meta?.kind || null, parentId: r.meta?.parentId || null, origin: r.meta?.origin || null, createdAt: r.received_at }));
  const root = rootId || sessions.find((s) => !s.parentId)?.id || rows[0]?.session_id || null;

  // Server steps, absolute ms.
  const serverBySession = new Map();
  const lanes = [];
  const items = [];
  for (const r of rows) {
    if (r.source !== 'server') continue;
    const end = Date.parse(r.received_at);
    const d = r.duration_ms;
    const http = r.event === 'http';
    const it = {
      key: http ? `http ${r.meta?.method || ''} ${r.meta?.route || ''}`.replace(/\s+/g, ' ').trim() : r.event,
      event: r.event, flow: r.flow, ok: r.ok, point: d == null, placed: true,
      start: d == null ? end : end - d, end, duration: d, bytesUp: r.bytes_up, bytesDown: r.bytes_down, meta: r.meta,
      route: r.meta?.route || null, lane: `server ${r.session_id}`,
    };
    let list = serverBySession.get(r.session_id);
    if (!list) serverBySession.set(r.session_id, (list = []));
    list.push(it);
  }
  for (const [sid, list] of serverBySession) {
    lanes.push({ id: `server ${sid}`, source: 'server', sessionId: sid, run: null, sync: { method: 'server' } });
    items.push(...list);
  }

  // Client runs: put each on the server clock.
  const runs = [...groupRuns(rows).values()].map((run) => ({ ...run, ...runItems(run.rows) }));
  for (const run of runs) {
    const serverHttp = (serverBySession.get(run.sessionId) || []).filter((s) => s.event === 'http' && !s.point);
    const fromReq = syncFromRequests(run.items, serverHttp, run.epochMs);
    if (fromReq) run.sync = { method: 'requests', theta: fromReq.theta, uncertaintyMs: fromReq.uncertaintyMs, pairs: fromReq.pairs, requests: fromReq.requests, ambiguous: fromReq.ambiguous };
  }
  for (const run of runs) {
    if (run.sync) continue;
    // Same device as a run that is aligned: its device clock is off from the server's by the same amount.
    const sib = runs.find((o) => o.sync?.method === 'requests' && o.sessionId === run.sessionId && SAME_DEVICE[run.source] === o.source && o.epochMs != null);
    if (sib && run.epochMs != null) {
      run.sync = { method: 'same-device', theta: run.epochMs + (sib.sync.theta - sib.epochMs), uncertaintyMs: sib.sync.uncertaintyMs, via: sib.source };
    } else if (run.epochMs != null) {
      run.sync = { method: 'device-clock', theta: run.epochMs, uncertaintyMs: null };
    } else {
      // Older clients: nothing but the upload time, which bounds every step's end from above.
      const bounds = run.items.filter((it) => it.placed && Number.isFinite(it.receivedAt)).map((it) => it.receivedAt - it.end);
      run.sync = bounds.length ? { method: 'upload-time', theta: Math.min(...bounds), uncertaintyMs: null } : { method: 'none', theta: null };
    }
  }

  const unplaced = [];
  for (const run of runs) {
    const laneId = `${run.source} ${run.run} ${run.sessionId}`;
    lanes.push({
      id: laneId, source: run.source, run: run.run, sessionId: run.sessionId, sync: { ...run.sync, theta: undefined },
      device: run.context ? (run.context.model || run.context.platform || null) : null,
      network: run.context?.connection?.effectiveType || run.context?.network || null,
      timingVersion: run.tv,
    });
    for (const it of run.items) {
      if (!it.placed || run.sync.theta == null) {
        unplaced.push({ lane: laneId, key: it.key, event: it.event, duration: it.duration });
        continue;
      }
      items.push({ ...it, start: it.start + run.sync.theta, end: it.end + run.sync.theta, lane: laneId });
    }
  }

  // Origin: the root session's creation on the server, else the first step.
  const rootCreated = created.find((r) => r.session_id === root);
  const t0 = rootCreated ? Date.parse(rootCreated.received_at) : Math.min(...items.map((i) => i.start));
  const laneUnc = new Map(lanes.map((l) => [l.id, l.source === 'server' ? 0 : l.sync.uncertaintyMs]));
  const out = items
    .map((it) => ({
      lane: it.lane, key: it.key, event: it.event, flow: it.flow || null, ok: it.ok ?? null, point: it.point,
      start: round1(it.start - t0), end: round1(it.end - t0), duration: it.duration ?? null,
      bytesUp: it.bytesUp ?? null, bytesDown: it.bytesDown ?? null, meta: it.meta || null,
    }))
    .sort((a, b) => a.start - b.start || a.end - b.end);
  out.forEach((it, i) => { it.order = i + 1; });

  // Overlaps, from the placed intervals. Across two clocks an overlap is certain only if it survives
  // shifting one side by the alignments' combined uncertainty u in either direction (a.end − b.start
  // > u and b.end − a.start > u); otherwise, or with an unknown u, it is flagged `approx`.
  for (const it of out) it.overlaps = [];
  const iv = out.filter((it) => !it.point && it.end > it.start && !ENVELOPES.has(it.event));
  for (let i = 0; i < iv.length; i++) {
    for (let j = i + 1; j < iv.length; j++) {
      const a = iv[i], b = iv[j];
      if (b.start >= a.end) continue;
      const ms = overlapMs(a, b);
      if (ms <= 0) continue;
      let approx = false;
      if (a.lane !== b.lane) {
        const ua = laneUnc.get(a.lane), ub = laneUnc.get(b.lane);
        const u = ua == null || ub == null ? null : ua + ub;
        approx = u == null || !(a.end - b.start > u && b.end - a.start > u);
      }
      a.overlaps.push({ order: b.order, ms: round1(ms), approx });
      b.overlaps.push({ order: a.order, ms: round1(ms), approx });
    }
  }

  const clicks = [];
  for (const l of lanes) {
    if (l.source !== 'web-widget') continue;
    const fi = firstClick(out.filter((it) => it.lane === l.id));
    if (fi) clicks.push({ lane: l.id, start: fi.start, event: fi.event, exact: fi.exact });
  }
  clicks.sort((a, b) => a.start - b.start);

  return {
    sessionId: root,
    start: Number.isFinite(t0) ? new Date(t0).toISOString() : null,
    sessions,
    lanes,
    items: out,
    unplaced,
    firstClicks: clicks,
  };
}

// Where a widget run was started: the first_click mark, else the earliest of the older marks (an
// upper bound on the true moment). Items: one lane, placed, any clock.
function firstClick(items) {
  const fi = items.find((it) => it.event === FIRST_CLICK && it.start != null);
  if (fi) return { start: fi.start, event: fi.event, exact: true };
  let best = null;
  for (const it of items) {
    if (it.start == null) continue;
    if (!CLICK_FALLBACK.has(it.event) && it.event !== 'flow_end') continue;
    if (!best || it.start < best.start) best = { start: it.start, event: it.event === 'flow_end' ? 'flow_start' : it.event, exact: false };
  }
  return best;
}

// Sessions grouped with their handoff children (session_created meta.parentId), keyed by the root.
function sessionFamilies(rows) {
  const parent = new Map();
  for (const r of rows) {
    if (r.source === 'server' && r.event === 'session_created' && r.meta?.parentId) parent.set(r.session_id, r.meta.parentId);
  }
  const rootOf = (id) => {
    let cur = id;
    for (let i = 0; i < 10 && parent.has(cur); i++) cur = parent.get(cur);
    return cur;
  };
  const fams = new Map();
  for (const r of rows) {
    if (!r.session_id) continue;
    const root = rootOf(r.session_id);
    let f = fams.get(root);
    if (!f) fams.set(root, (f = []));
    f.push(r);
  }
  return fams;
}

// The iOS app and App Clip builds that report no rows of their own (before Metrics.swift: build
// 21.1) call the server directly, so their User-Agent ("PirsonaClip/21.1 CFNetwork/…") is on the
// server's request rows. Newer builds and the widget go through the OHTTP relay: no User-Agent.
function appFromUserAgent(ua) {
  const m = /^(PirsonaClip|Pirsona)\/([\w.]+)/.exec(ua || '');
  return m ? { source: m[1] === 'PirsonaClip' ? 'ios-clip' : 'ios-app', build: m[2] } : null;
}

// The taps that start the proof on each client (the user's go-ahead after the start tap).
const PROOF_TAPS = new Set(['verify_tap', 'register_tap', 'prove_tap', 'create_tap', 'signin_click', 'create_click']);
const OLD_APP_TAP = /\/(verify\/start|register\/appattest\/start)$/;
// Milestones of one flow, in order, and the phases between them.
const MILESTONES = ['opened', 'tap', 'authenticated', 'shown'];

// Who proved, for one flow: the client that authenticated the session (the server's
// session_authenticated, `via` the endpoint) — the widget itself, the phone page, or the iOS app /
// App Clip with its build (from its context row, else from its User-Agent on the server's rows).
function completingClient(flowItems, laneById, auth) {
  const via = auth?.meta?.via || '';
  const lanesOf = (src) => [...new Set(flowItems.filter((it) => laneById.get(it.lane).source === src).map((it) => it.lane))];
  if (/appattest/.test(via)) {
    for (const src of ['ios-clip', 'ios-app']) {
      const lanes = lanesOf(src);
      if (lanes.length) return { source: src, build: laneById.get(lanes[lanes.length - 1]).build || null, rows: true };
    }
    for (const it of flowItems) {
      const app = it.app;
      if (app && /appattest/.test(it.route || '')) return { ...app, rows: false };
    }
    return { source: 'ios', build: null, rows: false };
  }
  if (via === 'register/dev') return { source: 'dev', build: null, rows: false };
  if (flowItems.some((it) => it.event === 'flow_end' && it.ok === true && laneById.get(it.lane).source === 'web-mobile')) {
    return { source: 'web-mobile', build: null, rows: true };
  }
  return { source: 'web-widget', build: null, rows: true };
}
const clientName = (c) => (c.build ? `${c.source} ${c.build}` : c.source);

// The whole flow, end to end, per kind of verification and per client that proved: for every
// widget run that ended verified, everything any client and the server did from the tap that
// starts the widget (0) to the widget showing verified, on one clock (sessionTimeline's alignment).
// "Showing verified" is the widget's own verified flow_end (its poll saw the proof) or, if earlier,
// a new load of the widget on the same session that opened already verified (the app sent the
// visitor back to the site: widget_ready meta.returned). Per (flow, client) the same statistics as
// flowTimelines, with steps identified per client ("ios-clip|prover_setup") and repeats merged
// into one bar (polls, rounds); requests the server saw from an app that reports no rows of its
// own count as that app's ("ios-clip|http POST /widget/:id/verify/start"). Each flow also gets its
// milestones (MILESTONES) on the same clock, so clients with and without rows compare.
function journeyTimelines(rows, { minShare = 0.1 } = {}) {
  const groups = new Map();
  const addTo = (key, flow, client, inst) => {
    let g = groups.get(key);
    if (!g) groups.set(key, (g = { flow, client, instances: [], totals: [], exact: 0, retried: 0, legacy: 0, sources: new Set(), endVia: {}, sessions: [] }));
    g.instances.push(inst.instance);
    g.totals.push(inst.total);
    if (inst.exact) g.exact++;
    if (inst.retried) g.retried++;
    if (inst.legacy) g.legacy++;
    for (const it of inst.instance.items) g.sources.add(it.source);
    g.endVia[inst.endVia] = (g.endVia[inst.endVia] || 0) + 1;
    g.sessions.push(inst.session);
  };
  const unshown = [];
  for (const [rootId, fam] of sessionFamilies(rows)) {
    if (!fam.some((r) => r.source === 'web-widget')) continue;
    const tl = sessionTimeline(fam, { rootId });
    let counted = false;
    const laneById = new Map(tl.lanes.map((l) => [l.id, l]));
    for (const l of tl.lanes) {
      const ctx = fam.find((r) => r.event === 'context' && r.source === l.source && r.run === l.run && r.session_id === l.sessionId);
      l.build = ctx?.meta?.build || null;
      l.context = ctx?.meta || null;
      // The end-to-end benchmark (public/bench-e2e.html) clicks through by itself with a software key.
      l.bench = Boolean(ctx?.meta?.bench || ctx?.meta?.mockPasskey);
    }
    for (const it of tl.items) {
      if (it.event === 'http' && laneById.get(it.lane).source === 'server') {
        it.app = appFromUserAgent(it.meta?.ua);
        it.route = it.meta?.route || null;
      }
    }
    const laneUnc = (l) => (l.source === 'server' ? 0 : l.sync?.uncertaintyMs ?? null);
    const widgetLanes = tl.lanes.filter((l) => l.source === 'web-widget');
    const starts = new Map();
    for (const wl of widgetLanes) {
      const fi = firstClick(tl.items.filter((it) => it.lane === wl.id));
      if (fi) starts.set(wl.id, fi);
    }
    // Widget loads that opened on a session already verified: the visitor is back from the app.
    const returned = tl.items.filter((it) => it.event === 'widget_ready' && it.meta?.returned === true && laneById.get(it.lane).source === 'web-widget');
    for (const wl of widgetLanes) {
      const mine = tl.items.filter((it) => it.lane === wl.id);
      const fi = starts.get(wl.id);
      if (!fi) continue;
      const own = mine.find((it) => it.event === 'flow_end' && it.ok === true && it.end >= fi.start);
      // A returned page counts for this start tap only if no other widget load was tapped in between.
      const back = returned.find((it) => it.lane !== wl.id && it.start >= fi.start &&
        ![...starts].some(([id, f]) => id !== wl.id && f.start > fi.start && f.start < it.start));
      const end = own && (!back || own.end <= back.end) ? own : back;
      if (!end) continue;
      const endVia = end === own ? 'widget' : 'returned';
      const flowOf = own?.flow || [...mine].reverse().find((it) => it.flow && it.start >= fi.start && it.start <= end.end)?.flow;
      const retried = mine.some((it) => it.event === 'flow_end' && it.ok === false && it.end >= fi.start && it.end <= end.end);
      const wUnc = laneUnc(wl);
      const items = [];
      for (const it of tl.items) {
        const l = laneById.get(it.lane);
        if (l.id !== wl.id && l.source === wl.source && it !== end) continue; // another load of the widget
        if (it.event === 'session_created' && it.start < fi.start) continue;
        if (it.event === 'flow_end' && l.source === 'web-sdk') continue; // the host page's mount: mirrors the widget
        if (it.point ? it.start < fi.start : it.end <= fi.start) continue;
        if (it.start > end.end) continue;
        const u = laneUnc(l);
        // An envelope that began before the start tap (session_authenticated counts from the
        // session's creation): only its end belongs to this flow, as a moment.
        const cut = ENVELOPES.has(it.event) && it.lane !== end.lane && it.start < fi.start ? { start: it.end, point: true, duration: null } : null;
        // A request from an app without rows of its own is that app's step, as the server saw it.
        const src = it.app ? it.app.source : l.source;
        items.push({
          ...it, ...cut, id: `${src}|${it.key}`, source: src, placed: true, unc: u,
          offsetUnc: l.id === wl.id ? 0 : u == null || wUnc == null ? null : u + wUnc,
        });
      }
      const auth = items.find((it) => it.event === 'session_authenticated' && laneById.get(it.lane).source === 'server');
      const client = wl.bench ? { source: 'web-widget', build: 'bench', rows: true } : completingClient(items, laneById, auth);
      const ms = milestones(items, laneById, client, wl, fi, auth, end);
      unplacedFor(tl, wl, fi, end, items);
      const flow = flowOf || 'unknown';
      const inst = {
        instance: { origin: fi.start, items },
        total: end.end - fi.start,
        exact: fi.exact,
        retried,
        endVia,
        legacy: tl.lanes.some((l) => l.timingVersion != null && l.timingVersion < 2 && items.some((it) => it.lane === l.id)),
      };
      // The visitor's first touch of the widget, when it came before the start tap: hovering or
      // pressing the checkbox starts the PIR upload (pir_upload_start). ms from the start tap, <= 0.
      const touched = mine.filter((it) => it.event === 'pir_upload_start' && it.start <= fi.start).map((it) => it.start);
      const proverLane = client.source === 'web-widget' ? wl
        : [...items].reverse().map((it) => laneById.get(it.lane)).find((l) => l && l.source === client.source) || null;
      inst.session = {
        sessionId: rootId, run: wl.run, at: tl.start ? new Date(Date.parse(tl.start) + fi.start).toISOString() : null,
        flow, client: clientName(client), clientRows: client.rows, endVia, exactStart: fi.exact, retried,
        total: round1(inst.total), milestones: ms,
        // The endpoint that authenticated the session: a proof, or a registration.
        via: auth?.meta?.via || null,
        touch: touched.length ? round1(Math.min(...touched) - fi.start) : 0,
        devices: { widget: deviceInfo(wl.context), client: proverLane === wl ? null : deviceInfo(proverLane?.context) },
        slowest: slowestStep(fam.filter((r) => r.source !== 'server' && (r.source !== 'web-widget' || r.run === wl.run))),
      };
      counted = true;
      addTo(`${flow}\u0000${clientName(client)}`, flow, clientName(client), inst);
      addTo(`${flow}\u0000`, flow, null, inst);
    }
    // Verified on the server, but no widget load both recorded the start tap and showed it: the
    // visitor never went back to the tab, or the app was opened some other way than the widget.
    const auth = fam.find((r) => r.source === 'server' && r.event === 'session_authenticated');
    if (!counted && auth) {
      const client = completingClient(tl.items, laneById, tl.items.find((it) => it.event === 'session_authenticated'));
      unshown.push({
        sessionId: rootId, at: auth.received_at, client: clientName(client),
        reason: starts.size ? 'never shown in the widget' : 'no start tap in a widget',
      });
    }
  }
  const out = [];
  out.unshown = unshown;
  const byFlow = new Map();
  for (const g of groups.values()) if (g.client) byFlow.set(g.flow, (byFlow.get(g.flow) || 0) + 1);
  for (const g of groups.values()) {
    // The all-clients group only where a flow had more than one client.
    if (!g.client && byFlow.get(g.flow) === 1) continue;
    const totals = [...g.totals].sort((a, b) => a - b);
    out.push({
      flow: g.flow, client: g.client, flows: g.instances.length, fromFirstClick: g.exact, retried: g.retried, legacyFlows: g.legacy,
      sources: [...g.sources], endVia: g.endVia,
      total: { p10: round1(quantile(totals, 0.1)), p50: round1(quantile(totals, 0.5)), p90: round1(quantile(totals, 0.9)) },
      phases: phaseStats(g.sessions),
      sessions: g.sessions.sort((a, b) => String(a.at).localeCompare(String(b.at))),
      ...aggregateSteps(g.instances, { minShare, mergeRepeats: true }),
    });
  }
  return out.sort((a, b) => (a.client == null) - (b.client == null) || b.flows - a.flows);
}

// What a client's context row says about its device: the iOS app's model and OS, or the browser's
// platform and name from its User-Agent (major version only).
function deviceInfo(ctx) {
  if (!ctx) return null;
  if (ctx.model) {
    const os = String(ctx.os || '').replace(/^iOS Version /, 'iOS ').replace(/ \(Build [^)]*\)$/, '');
    return { name: ctx.model, os: os || null, build: ctx.build || null, memoryGb: ctx.memoryGb ?? null, lowPower: ctx.lowPower === true, thermal: ctx.thermal || null };
  }
  const ua = String(ctx.ua || '');
  if (!ua) return null;
  const platform = /iPhone/.test(ua) ? 'iPhone' : /iPad/.test(ua) ? 'iPad' : /Android/.test(ua) ? 'Android' : /Macintosh/.test(ua) ? 'Mac'
    : /Windows/.test(ua) ? 'Windows' : /Linux/.test(ua) ? 'Linux' : 'Browser';
  const b = /(Edg|CriOS|FxiOS|Firefox|Chrome)\/(\d+)/.exec(ua) || /(Version)\/(\d+(?:\.\d+)?).*Safari/.exec(ua);
  const names = { Edg: 'Edge', CriOS: 'Chrome', FxiOS: 'Firefox', Version: 'Safari' };
  if (platform === 'Browser' && !b) return null;
  return { name: platform, os: b ? `${names[b[1]] || b[1]} ${b[2]}` : null, build: null, memoryGb: ctx.memoryGb ?? null, lowPower: false, thermal: null };
}

// The longest single stage a flow's clients reported (requests and the wrappers around other
// stages aside): what a slow flow was waiting for. From the rows, not the placed steps: older
// clients report a stage's length without a start that can be placed.
const NOT_A_STAGE = new Set(['http', 'relay_request', 'pir_retrieve', 'prover_wait', 'page_load', 'widget_ready', 'resources', ...ENVELOPES]);
function slowestStep(rows) {
  let best = null;
  for (const r of rows) {
    if (r.duration_ms == null || NOT_A_STAGE.has(r.event)) continue;
    if (!best || r.duration_ms > best.duration_ms) best = r;
  }
  return best ? { source: best.source, step: stepKey(best.event, best.meta), ms: round1(best.duration_ms) } : null;
}

// The flow's milestones, ms from the start tap on the server clock (null when not seen):
//   opened         the proving client's first sign of life: the app's launch (invocation, else its
//                  first request) or the phone page's load; null when the widget proves itself
//   tap            the tap that started the proof there (the last one before the server accepted it)
//   authenticated  the server accepted the proof (session_authenticated)
//   shown          the widget showed verified
function milestones(items, laneById, client, wl, fi, auth, end) {
  if (client.build === 'bench') client = { ...client, build: null };
  const rel = (x) => (x == null ? null : round1(x - fi.start));
  const authAt = auth ? auth.end : null;
  const before = (it) => authAt == null || it.start <= authAt;
  const byClient = (it) => {
    const src = laneById.get(it.lane).source;
    if (client.source === 'web-widget') return it.lane === wl.id;
    if (src === client.source) return true;
    return Boolean(it.app && it.app.source === client.source);
  };
  let opened = null;
  if (client.source !== 'web-widget') {
    const mine = items.filter((it) => byClient(it) && it.start >= fi.start && before(it));
    const inv = mine.find((it) => it.event === 'invocation');
    opened = inv ? inv.start : mine.length ? Math.min(...mine.map((it) => it.start)) : null;
  }
  const taps = items.filter((it) => byClient(it) && it.start >= fi.start && before(it) &&
    (PROOF_TAPS.has(it.event) || (it.app && OLD_APP_TAP.test(it.route || ''))));
  const tap = taps.length ? Math.max(...taps.map((it) => it.start)) : null;
  return { opened: rel(opened), tap: rel(tap), authenticated: rel(authAt), shown: rel(end.end) };
}

// Medians of each milestone and of the phases between consecutive ones (each from the flows that
// saw both ends), over the flows of a group.
function phaseStats(sessions) {
  const stat = (xs) => {
    const s = xs.filter((x) => x != null).sort((a, b) => a - b);
    return s.length ? { n: s.length, p10: round1(quantile(s, 0.1)), p50: round1(quantile(s, 0.5)), p90: round1(quantile(s, 0.9)) } : null;
  };
  const out = { at: {}, between: [] };
  for (const m of MILESTONES) out.at[m] = stat(sessions.map((s) => s.milestones[m]));
  const points = ['start', ...MILESTONES];
  const val = (s, m) => (m === 'start' ? 0 : s.milestones[m]);
  for (let i = 0; i < points.length - 1; i++) {
    for (let j = i + 1; j < points.length; j++) {
      // From each point to the next one seen in that flow (opened is null for the widget's own proof).
      const ds = sessions.map((s) => {
        const a = val(s, points[i]);
        if (a == null) return null;
        for (let k = i + 1; k < j; k++) if (val(s, points[k]) != null) return null;
        const b = val(s, points[j]);
        return b == null ? null : b - a;
      });
      const st = stat(ds);
      if (st) out.between.push({ from: points[i], to: points[j], ...st });
    }
  }
  return out;
}

// Steps a flow's clients reported without a known start: counted, not drawn (same as per client).
function unplacedFor(tl, wl, fi, end, items) {
  for (const u of tl.unplaced) {
    const l = tl.lanes.find((x) => x.id === u.lane);
    if (!l || (l.id !== wl.id && l.source === wl.source)) continue;
    items.push({ id: `${l.source}|${u.key}`, key: u.key, event: u.event, source: l.source, placed: false });
  }
}

module.exports = { appFromUserAgent, sessionFamilies, deviceInfo, runItems, flowInstances, flowTimelines, journeyTimelines, sessionTimeline, syncFromRequests, stepKey, firstClick };
