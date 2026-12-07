#!/usr/bin/env node
// Summarize an NDJSON metrics export for the paper: per client and event the duration percentiles
// and transfer sizes, per route the server timings, and end-to-end flow numbers.
//
//   curl -s "http://localhost:3000/metrics/$METRICS_TOKEN/export.ndjson?since=2026-11-01T00:00:00Z" > metrics.ndjson
//   node metrics-summary.js metrics.ndjson            # tables
//   node metrics-summary.js metrics.ndjson --json     # the same as JSON (metrics.js summarize())
//   node metrics-summary.js metrics.ndjson --csv      # one line per (source, event) for a spreadsheet
//   node metrics-summary.js metrics.ndjson --e2e [--since=<ISO>] [--until=<ISO>] [--bench]
//                                                     # start tap → verified in the widget, per flow and
//                                                     # client (old App Clip builds included), per session
//
// Reads stdin when no file is given.
const fs = require('fs');
const { summarize } = require('./metrics');
const { journeyTimelines } = require('./metrics-timeline');

const args = process.argv.slice(2);
const file = args.find((a) => !a.startsWith('--'));
const text = fs.readFileSync(file || 0, 'utf8');
const rows = text.split('\n').filter(Boolean).map((l) => JSON.parse(l));

if (args.includes('--e2e')) {
  e2eReport(rows, args);
  process.exit(0);
}
const s = summarize(rows);

if (args.includes('--json')) {
  process.stdout.write(JSON.stringify(s, null, 2) + '\n');
  process.exit(0);
}

const fmt = (v) => (v == null ? '' : Number.isInteger(v) ? String(v) : v.toFixed(1));
const line = (cells, widths) => cells.map((c, i) => (i === 0 ? String(c).padEnd(widths[i]) : String(c).padStart(widths[i]))).join('  ');

if (args.includes('--csv')) {
  console.log('source,event,n,ok,fail,min_ms,p50_ms,p90_ms,p99_ms,max_ms,mean_ms,up_p50_bytes,down_p50_bytes');
  for (const e of s.events) {
    const d = e.duration;
    console.log([e.source, e.event, d.n, e.ok, e.fail, d.min, d.p50, d.p90, d.p99, d.max, d.mean, e.bytesUp.p50, e.bytesDown.p50].map(fmt).join(','));
  }
  for (const r of s.routes) {
    const d = r.duration;
    console.log(['server', r.route, d.n, r.ok, r.fail, d.min, d.p50, d.p90, d.p99, d.max, d.mean, r.bytesUp.p50, r.bytesDown.p50].map(fmt).join(','));
  }
  process.exit(0);
}

console.log(`${s.rows} rows, ${s.window.from} → ${s.window.to}`);
console.log(`flows ended: ${s.flows.total} (${s.flows.ok} verified, ${s.flows.failed} failed)`);
console.log();

const widths = [38, 6, 9, 9, 9, 9, 9, 9, 9];
const header = ['event', 'n', 'p50 ms', 'p90 ms', 'p99 ms', 'max ms', 'fail', 'up p50', 'down p50'];
for (const source of [...new Set(s.events.map((e) => e.source))]) {
  console.log(`== ${source}`);
  console.log(line(header, widths));
  for (const e of s.events.filter((e) => e.source === source)) {
    if (!e.duration.n && !e.fail) continue;
    const d = e.duration;
    console.log(line([e.event, d.n, fmt(d.p50), fmt(d.p90), fmt(d.p99), fmt(d.max), e.fail || '', fmt(e.bytesUp.p50), fmt(e.bytesDown.p50)], widths));
  }
  console.log();
}
console.log('== server routes');
console.log(line(['route', 'n', 'p50 ms', 'p90 ms', 'p99 ms', 'max ms', 'fail', 'up p50', 'down p50'], widths));
for (const r of s.routes) {
  const d = r.duration;
  console.log(line([r.route, d.n, fmt(d.p50), fmt(d.p90), fmt(d.p99), fmt(d.max), r.fail || '', fmt(r.bytesUp.p50), fmt(r.bytesDown.p50)], widths));
}
if (s.days.length) {
  console.log();
  console.log('== verified flows per day');
  for (const d of s.days) console.log(`${d.day}  ${Object.entries(d).filter(([k]) => k !== 'day').map(([k, v]) => `${k}=${v}`).join('  ')}`);
}

// --- End to end, from the start tap in the widget until it shows verified ---
function e2eReport(rows, args) {
  const opt = (name) => args.find((a) => a.startsWith(`--${name}=`))?.slice(name.length + 3);
  const since = opt('since') ? Date.parse(opt('since')) : -Infinity;
  const until = opt('until') ? Date.parse(opt('until')) : Infinity;
  const withBench = args.includes('--bench');
  const sec = (v) => (v == null ? '-' : (v / 1000).toFixed(1));
  const pad = (v, n) => String(v).padStart(n);
  const inWindow = (at) => { const t = Date.parse(at); return t >= since && t < until; };
  const all = journeyTimelines(rows);
  const groups = all.filter((g) => g.client && (withBench || g.client !== 'web-widget bench'));

  console.log('Start tap → widget shows verified (s). Phases between the milestones, each from the flows that saw both:');
  console.log('  opened = the proving app / phone page started, tap = the tap there that started the proof,');
  console.log('  authenticated = the server accepted the proof, shown = the widget showed verified.');
  console.log('  Old App Clip builds (21.1) send no rows: their milestones come from their requests on the server.');
  for (const g of groups) {
    const ss = g.sessions.filter((x) => inWindow(x.at));
    if (!ss.length) continue;
    const tot = ss.map((x) => x.total).sort((a, b) => a - b);
    const q = (p) => tot[Math.min(tot.length - 1, Math.max(0, Math.ceil(p * tot.length) - 1))];
    const ret = ss.filter((x) => x.endVia === 'returned').length;
    console.log();
    console.log(`== ${g.flow} · ${g.client} · ${ss.length} flow${ss.length === 1 ? '' : 's'}: median ${sec(q(0.5))} s, p10 ${sec(q(0.1))}, p90 ${sec(q(0.9))}${ret ? ` · ${ret} shown on the page the app returned to` : ''}`);
    const pts = ['start', 'opened', 'tap', 'authenticated', 'shown'];
    const val = (x, m) => (m === 'start' ? 0 : x.milestones[m]);
    const parts = [];
    for (let i = 0; i < pts.length - 1; i++) {
      const ds = [];
      for (const x of ss) {
        const a = val(x, pts[i]);
        if (a == null) continue;
        const j = pts.findIndex((m, k) => k > i && val(x, m) != null);
        if (j === i + 1) ds.push(val(x, pts[j]) - a);
      }
      if (!ds.length) continue;
      ds.sort((a, b) => a - b);
      parts.push(`${pts[i]}→${pts[i + 1]} ${sec(ds[Math.ceil(ds.length / 2) - 1])}`);
    }
    if (parts.length) console.log(`   median phases: ${parts.join(' · ')}`);
    console.log(`   ${'at (UTC)'.padEnd(19)}  ${'session'.padEnd(8)}  ${pad('total', 6)}  ${pad('opened', 6)}  ${pad('tap', 6)}  ${pad('auth', 6)}  ${pad('shown', 6)}  notes`);
    for (const x of ss) {
      const m = x.milestones;
      const notes = [x.endVia === 'returned' ? 'shown on returned page' : '', x.exactStart ? '' : 'start ≈ (old widget)', x.retried ? 'after a failed try' : ''].filter(Boolean).join(', ');
      console.log(`   ${x.at.slice(0, 19)}  ${x.sessionId.slice(0, 8)}  ${pad(sec(x.total), 6)}  ${pad(sec(m.opened), 6)}  ${pad(sec(m.tap), 6)}  ${pad(sec(m.authenticated), 6)}  ${pad(sec(m.shown), 6)}  ${notes}`);
    }
  }
  const miss = (all.unshown || []).filter((x) => inWindow(x.at));
  if (miss.length) {
    console.log();
    console.log(`== verified on the server, not measurable end to end: ${miss.length}`);
    for (const x of miss) console.log(`   ${x.at.slice(0, 19)}  ${x.sessionId.slice(0, 8)}  ${x.client.padEnd(14)}  ${x.reason}`);
  }
}
