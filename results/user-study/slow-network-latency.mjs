#!/usr/bin/env node
// Rebuttal: first touch -> server verified for the App Clip flow on a slow link.
//
// Combines the user-interaction and on-device crypto times measured in the
// deployed system with request times measured separately on a shaped link
// (10 Mbit/s up and down, 100 ms round trip). The PIR parameter upload runs in
// parallel with the user interaction; everything after Face ID is sequential.
//
//   T = U_open + max(U_tap + start + U_faceid, info + K + params)
//       + info + lookup + path + P + submit
//
// Usage:
//   node results/user-study/slow-network-latency.mjs
//       Recompute from the per-run inputs stored in app-clip-runs.json and rewrite that file.
//   node results/user-study/slow-network-latency.mjs --export rows.ndjson --demo demo.json
//       Rebuild the per-run inputs from a deployment's raw metric rows and its list of verified
//       runs for the window (the server's export.ndjson and demo.json, see e2e/README.md), then compute.
//   Add --check to compare against the stored file instead of writing it.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const OUT = path.join(here, 'app-clip-runs.json');

// Study period (2026-11-11 09:00 to 21:38 CET).
const WINDOW = { since: '2026-11-11T08:00:00Z', until: '2026-11-11T20:38:00Z' };
// Raw rows are pulled with a margin so sessions that straddle the edges are whole.
const EXPORT_WINDOW = { since: '2026-11-11T07:50:00Z', until: '2026-11-11T20:50:00Z' };

// Request times measured on the shaped link, in ms. `server` is the server's own
// compute inside that total, where it was measured.
const NETWORK = {
  link: { upMbit: 10, downMbit: 10, rttMs: 100 },
  requests: {
    info: { request: 'GET /v1/pir', ms: 151, assumed: 'not measured; taken equal to GET /widget/:id/config' },
    start: { request: 'POST /widget/:id/verify/start', ms: 160, bytesUp: 197, bytesDown: 230 },
    params: { request: 'POST /v1/pir/params', ms: 6600, bytesUp: 6.75e6, bytesDown: 38, uploadMs: 5520, waitMs: 1100 },
    lookup: { request: 'POST /v1/pir/lookup', ms: 709, serverMs: 287, bytesUp: 181e3, bytesDown: 84.7e3 },
    path: { request: 'POST /v1/pir/path', ms: 1060, serverMs: 437, bytesUp: 329e3, bytesDown: 154e3 },
    submit: {
      request: 'POST /widget/:id/verify/proof',
      ms: 1500,
      bytesUp: 113e3,
      bytesDown: 209,
      assumed: 'measured on the widget endpoint; used for the App Clip endpoint verify/appattest/proof',
    },
  },
};

const ASSUMPTIONS = [
  'GET /v1/pir happens twice (before the parameter upload and before the lookup) and costs 151 ms each, the measured time of GET /widget/:id/config; it was not measured itself.',
  'The 1.50 s measured for the widget POST /widget/:id/verify/proof is used for the App Clip POST /widget/:id/verify/appattest/proof.',
  'On-device crypto (PIR key generation K, proving P) and the server proof verification time are the values each phone reported in the demo, not from the shaped-link benchmark.',
  'User interaction times (to App Clip open, to tap, Face ID) are taken unchanged from the demo; the App Clip download itself is inside U_open and is not rescaled to the slow link.',
  'Transmission = request total minus server compute; the parameter upload has no server compute split out, so all 6.60 s counts as transmission.',
];

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const opt = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : null);

const r1 = (x) => Math.round(x * 10) / 10;
const mean = (a) => a.reduce((s, x) => s + x, 0) / a.length;
const median = (a) => {
  const s = [...a].sort((x, y) => x - y);
  return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
};
const stat = (a) => ({ mean: r1(mean(a)), median: r1(median(a)), min: r1(Math.min(...a)), max: r1(Math.max(...a)) });

async function loadRaw() {
  if (opt('--export') && opt('--demo')) {
    return {
      rows: fs.readFileSync(opt('--export'), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)),
      demo: JSON.parse(fs.readFileSync(opt('--demo'), 'utf8')),
    };
  }
  throw new Error('Give --export rows.ndjson and --demo demo.json');
}

// Per-run inputs from the demo: one entry per App Clip run on the Demo tab.
function inputsFromRaw({ rows, demo }) {
  const bySession = new Map();
  for (const x of rows) {
    if (!bySession.has(x.session_id)) bySession.set(x.session_id, []);
    bySession.get(x.session_id).push(x);
  }
  // Registrations are dropped here, so the result is the same whether the dashboard lists
  // them under App Clip (as it did when this was first run: 28 runs, 5 of them
  // registrations) or as their own kind of run (as it does now).
  return demo.runs
    .filter((r) => r.flow === 'appclip')
    .map((r) => {
      const all = bySession.get(r.sessionId) || [];
      const clip = all.filter((x) => x.source === 'ios-clip');
      const via = all.find((x) => x.event === 'session_authenticated')?.meta?.via || '';
      const end = clip.find((x) => x.event === 'flow_end' && x.ok);
      const mine = end ? clip.filter((x) => x.run === end.run) : [];
      const g = (e) => mine.find((x) => x.event === e);
      const registration = /register/.test(via) || !g('biometric_prompt');
      const run = {
        sessionId: r.sessionId,
        at: r.at,
        device: r.device?.name ?? null,
        os: r.device?.os ?? null,
        build: r.device?.build ?? null,
        outlier: !!r.outlier,
        demoMs: r.ms,
      };
      if (registration) return null;
      return {
        ...run,
        uOpenMs: r.points.opened,
        uTapMs: r1(r.points.tap - r.points.opened),
        uFaceIdMs: g('biometric_prompt').duration_ms,
        keygenMs: g('pir_keygen').duration_ms,
        proveMs: g('prove').duration_ms,
        serverVerifyMs: all.find((x) => x.event === 'proof_verified').duration_ms,
        demoParamsMs: g('pir_params').duration_ms,
        demoParamsWaitMs: g('pir_params').meta?.waitMs ?? null,
      };
    })
    .filter(Boolean);
}

function model(runs) {
  const C = Object.fromEntries(Object.entries(NETWORK.requests).map(([k, v]) => [k, v.ms]));
  const serverPir = NETWORK.requests.lookup.serverMs + NETWORK.requests.path.serverMs;
  const used = runs;
  const perRun = used.map((r) => {
    const user = r.uTapMs + C.start + r.uFaceIdMs; // after the App Clip opened, until Face ID is done
    const upload = C.info + r.keygenMs + C.params; // runs in parallel with `user`
    const tail = C.info + C.lookup + C.path + r.proveMs + C.submit;
    const total = r.uOpenMs + Math.max(user, upload) + tail;
    const userMs = r.uOpenMs + r.uTapMs + r.uFaceIdMs;
    const sequential = r.uOpenMs + user + upload + tail;
    const uploadCritical = upload > user;
    return {
      sessionId: r.sessionId,
      outlier: r.outlier,
      demoMs: r.demoMs,
      userMs: r1(userMs),
      slowNetworkMs: r1(total),
      overUserMs: r1(total - userMs),
      waitForUploadMs: r1(Math.max(0, upload - user)),
      tailMs: r1(tail),
      sequentialMs: r1(sequential),
      savedByParallelMs: r1(sequential - total),
      uploadCritical,
      // Transmission the user actually waits for: total minus interaction, crypto and server compute.
      visibleTransmissionMs: r1(total - userMs - r.proveMs - (serverPir + r.serverVerifyMs) - (uploadCritical ? r.keygenMs : 0)),
    };
  });

  const col = (k) => perRun.map((r) => r[k]);
  const inp = (k) => used.map((r) => r[k]);
  const verifyMean = mean(inp('serverVerifyMs'));
  const requestMs = 2 * C.info + C.start + C.params + C.lookup + C.path + C.submit;
  const serverMs = serverPir + verifyMean;

  return {
    counts: {
      used: used.length,
      outliersIncluded: used.filter((r) => r.outlier).length,
      uploadOnCriticalPath: perRun.filter((r) => r.uploadCritical).length,
    },
    summaryMs: {
      slowNetwork: stat(col('slowNetworkMs')),
      demoMeasured: stat(col('demoMs')),
      slowNetworkMinusDemo: stat(perRun.map((r) => r.slowNetworkMs - r.demoMs)),
      userInteraction: stat(col('userMs')),
      uOpen: stat(inp('uOpenMs')),
      uTap: stat(inp('uTapMs')),
      uFaceId: stat(inp('uFaceIdMs')),
      overUserInteraction: stat(col('overUserMs')),
      waitForUpload: stat(col('waitForUploadMs')),
      tailAfterFaceIdAndUpload: stat(col('tailMs')),
      sequential: stat(col('sequentialMs')),
      savedByParallel: stat(col('savedByParallelMs')),
      visibleTransmission: stat(col('visibleTransmissionMs')),
      keygen: stat(inp('keygenMs')),
      prove: stat(inp('proveMs')),
      serverVerify: stat(inp('serverVerifyMs')),
      demoParamsUpload: stat(inp('demoParamsMs')),
      demoParamsWait: stat(inp('demoParamsWaitMs').filter((x) => x != null)),
    },
    transmissionMs: {
      criticalPathRequests: r1(requestMs),
      serverCompute: r1(serverMs),
      transmission: r1(requestMs - serverMs),
      byRequest: [
        { request: 'GET /v1/pir x2', total: 2 * C.info, server: null, transmission: 2 * C.info },
        { request: NETWORK.requests.start.request, total: C.start, server: null, transmission: C.start },
        { request: NETWORK.requests.params.request, total: C.params, server: null, transmission: C.params },
        { request: NETWORK.requests.lookup.request, total: C.lookup, server: NETWORK.requests.lookup.serverMs, transmission: C.lookup - NETWORK.requests.lookup.serverMs },
        { request: NETWORK.requests.path.request, total: C.path, server: NETWORK.requests.path.serverMs, transmission: C.path - NETWORK.requests.path.serverMs },
        { request: 'proof upload + verify', total: C.submit, server: r1(verifyMean), transmission: r1(C.submit - verifyMean) },
      ],
    },
    perRun,
  };
}

const stored = fs.existsSync(OUT) ? JSON.parse(fs.readFileSync(OUT, 'utf8')) : null;
const fromRaw = opt('--export') && opt('--demo');
if (!fromRaw && !stored) throw new Error(`${OUT} is missing; run with --export and --demo`);

const runs = fromRaw ? inputsFromRaw(await loadRaw()) : stored.runs;
const result = {
  title: 'Rebuttal: App Clip first touch -> server verified at 10 Mbit/s, 100 ms RTT',
  generatedBy: 'results/user-study/slow-network-latency.mjs',
  unit: 'ms',
  window: { ...WINDOW, local: '2026-11-11 09:00 to 21:38 CET', source: "the deployment's metrics (demo.json for the window)", exportWindow: EXPORT_WINDOW },
  selection: 'All App Clip runs on the Demo tab in the window, outliers included; first-use registrations (App Attest, no PIR or proof) excluded: 5 in this window.',
  formula: 'T = U_open + max(U_tap + start + U_faceid, info + K + params) + info + lookup + path + P + submit',
  network: NETWORK,
  assumptions: ASSUMPTIONS,
  ...model(runs),
  runs,
};

const text = JSON.stringify(result, null, 2) + '\n';
if (flag('--check')) {
  const same = stored && JSON.stringify(stored) === JSON.stringify(result);
  console.log(same ? 'matches app-clip-runs.json' : 'DIFFERS from app-clip-runs.json');
  process.exit(same ? 0 : 1);
}
fs.writeFileSync(OUT, text);
const s = result.summaryMs;
console.log(`${result.counts.used} runs (registrations excluded, ${result.counts.outliersIncluded} outliers included)`);
console.log(`slow network  mean ${(s.slowNetwork.mean / 1000).toFixed(2)} s  median ${(s.slowNetwork.median / 1000).toFixed(2)} s`);
console.log(`demo measured mean ${(s.demoMeasured.mean / 1000).toFixed(2)} s  median ${(s.demoMeasured.median / 1000).toFixed(2)} s`);
console.log(`transmission  ${(result.transmissionMs.transmission / 1000).toFixed(2)} s of ${(result.transmissionMs.criticalPathRequests / 1000).toFixed(2)} s; visible mean ${(s.visibleTransmission.mean / 1000).toFixed(2)} s`);
console.log(`wrote ${path.relative(process.cwd(), OUT)}`);
