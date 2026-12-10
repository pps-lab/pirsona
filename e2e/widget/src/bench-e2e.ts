/**
 * End-to-end benchmark (public/bench-e2e.html, served at /bench/e2e): N full verifications in a row,
 * each a fresh session and a fresh widget iframe, exactly what a visitor gets, except that the
 * passkey is a software key (auth/mock-passkey.ts) so nobody has to touch a sensor N times. The
 * widget clicks through by itself (`bench=1`) and posts its metric rows here when the flow ends.
 *
 * The mock key is registered once per origin through /widget/:id/register/dev, which is open on
 * servers with ALLOW_UNATTESTED_REGISTRATION=1 (the local deployment).
 */

import { createMockPasskey, loadMockPasskey, saveMockPasskey, type MockPasskey } from './auth/mock-passkey';
import type { MetricEvent } from './metrics';
import { startRegistration } from '@simplewebauthn/browser';

const $ = <T extends HTMLElement>(sel: string) => document.querySelector(sel) as T;
const params = new URLSearchParams(location.search);


// --- The mock passkey ---

// The last session request's body sizes, for the communication table.
let sessionBytes = { up: 0, down: 0 };

async function createSession(): Promise<string> {
  const body = '{}';
  const res = await fetch('/widget/session', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body,
  });
  const text = await res.text();
  sessionBytes = { up: new TextEncoder().encode(body).length, down: new TextEncoder().encode(text).length };
  let data: any = {};
  try { data = JSON.parse(text); } catch { /* reported below */ }
  if (!res.ok) throw new Error(data.error || `Could not create a session (HTTP ${res.status})`);
  return data.sessionId;
}

async function keyIsRegistered(key: MockPasskey): Promise<boolean> {
  const res = await fetch('/v1/pubkey/' + encodeURIComponent(key.credentialId));
  return res.ok;
}

async function registerMockPasskey(): Promise<MockPasskey> {
  const key = await createMockPasskey();
  const sessionId = await createSession();
  const res = await fetch(`/widget/${sessionId}/register/dev`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ x: key.x, y: key.y, credentialId: key.credentialId }),
  });
  if (res.status === 404) throw new Error('This server does not accept unattested keys: run it with ALLOW_UNATTESTED_REGISTRATION=1.');
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || `Registration failed (HTTP ${res.status})`);
  saveMockPasskey(key);
  return key;
}

function showKey(key: MockPasskey | null, note = '') {
  const el = $('#keyStatus');
  el.dataset.state = key ? 'ok' : 'none';
  el.textContent = key ? `Mock passkey ${key.credentialId.slice(0, 10)}… registered ${new Date(key.createdAt).toLocaleString()}${note}` : `No mock passkey on this origin${note}`;
}

// --- A real authenticator (passkey on this device, or a security key) ---

type Authenticator = 'mock' | 'platform' | 'cross-platform';
const authenticator = (): Authenticator => ($<HTMLInputElement>('#authenticator input:checked')?.value || 'mock') as Authenticator;
const REAL_KEY = (a: Authenticator) => `pirsona-bench-real-${a}`;
interface RealKey { credentialId: string; attested: boolean; fmt: string; aaguid: string; createdAt: number }
function loadRealKey(a: Authenticator): RealKey | null {
  try { return JSON.parse(localStorage.getItem(REAL_KEY(a)) || 'null'); } catch { return null; }
}

// Safari only opens the registration prompt in the click that asks for it, so the session and the
// options are fetched beforehand (when the authenticator is picked) and the click only prompts.
let prepared: { sessionId: string; options: any } | null = null;
async function prepareRegistration() {
  prepared = null;
  const a = authenticator();
  if (a === 'mock') return;
  const sessionId = await createSession();
  const res = await fetch(`/widget/${sessionId}/register/start?attachment=${a}`, { method: 'POST' });
  if (!res.ok) throw new Error(`Could not start a registration (HTTP ${res.status})`);
  prepared = { sessionId, options: await res.json() };
}

async function registerReal() {
  const a = authenticator();
  if (!prepared) { setStatus('Preparing the registration, press Register again in a moment…'); await prepareRegistration(); return; }
  const { sessionId, options } = prepared;
  prepared = null;
  try {
    const credential = await startRegistration(options);
    const res = await fetch(`/widget/${sessionId}/register/complete`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(credential) });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.code === 'no_attestation' ? 'This authenticator gave no attestation, and this server only accepts attested keys.' : data.error || `Registration failed (HTTP ${res.status})`);
    const key: RealKey = { credentialId: data.credentialId, attested: data.attested, fmt: data.fmt, aaguid: data.aaguid, createdAt: Date.now() };
    localStorage.setItem(REAL_KEY(a), JSON.stringify(key));
    showReal(key);
    setStatus('Registered. Press Start.');
  } catch (e: any) {
    setStatus(e?.message || String(e), true);
  } finally {
    prepareRegistration().catch(() => {});
  }
}

function showReal(key: RealKey | null) {
  const a = authenticator();
  const el = $('#keyStatus');
  const note = $('#attestationNote');
  el.dataset.state = key ? 'ok' : 'none';
  const what = a === 'platform' ? 'Passkey' : 'Security key';
  el.textContent = key ? `${what} ${key.credentialId.slice(0, 10)}… registered ${new Date(key.createdAt).toLocaleString()} (attestation: ${key.fmt})` : `No ${what.toLowerCase()} registered from this browser`;
  note.hidden = !key || key.attested;
  note.textContent = 'This authenticator gave no attestation (format "none"), as synced passkeys do: the server cannot tell it is hardware-backed. A deployment that requires attestation would refuse it; this benchmark server stored it anyway.';
}

function onAuthenticatorChange() {
  const a = authenticator();
  $<HTMLButtonElement>('#registerReal').hidden = a === 'mock';
  $<HTMLButtonElement>('#resetKey').hidden = a !== 'mock';
  if (a === 'mock') { $('#attestationNote').hidden = true; showKey(loadMockPasskey()); return; }
  showReal(loadRealKey(a));
  prepareRegistration().catch(e => setStatus(e?.message || String(e), true));
}

async function ensureKey(): Promise<MockPasskey> {
  const existing = loadMockPasskey();
  if (existing && await keyIsRegistered(existing)) return existing;
  setStatus(existing ? 'The stored mock passkey is not on this server (database reset?); registering a new one…' : 'Registering a mock passkey…');
  const key = await registerMockPasskey();
  showKey(key, ' (just now)');
  return key;
}

// --- One run ---

interface Run {
  n: number;
  coldCache: boolean;
  sessionId: string | null;
  ok: boolean;
  error?: string;
  /** Everything below in ms since the run started (session request sent), on this page's clock. */
  totalMs: number;
  sessionMs?: number;
  readyAt?: number; // widget showed the checkbox
  tapAt?: number; // the (automatic) tap on the checkbox
  tapToVerifiedMs?: number;
  spans: { name: string; start: number; end: number; bg?: boolean }[];
  stages: Record<string, number | undefined>;
  keyVia?: 'pir' | 'directory' | 'pir→directory';
  /** How the prover and PIR wasm arrived: downloaded (bytes over the wire) or from the HTTP cache. */
  wasm?: string;
  /** Every request of the run, in order: this page's session request, then the widget's relayed calls. */
  requests: Transfer[];
  /** What the widget's page downloaded (resource timing), and the workers' wasm. */
  resources: Download[];
  events: MetricEvent[];
}

/** One request. Times in ms; `start` is ms since the run started. Bytes are what went over the wire
 *  for a relayed call (the encrypted messages), and the bodies for a direct one. */
interface Transfer {
  path: string;
  method: string;
  via: 'relay' | 'direct';
  start: number;
  uploadMs?: number;
  waitMs?: number;
  downloadMs?: number;
  totalMs: number;
  bytesUp: number;
  bytesDown: number;
  plainUp?: number;
  plainDown?: number;
  encryptMs?: number;
  decryptMs?: number;
  status?: number;
  /** The handler's own time, from its Server-Timing (`total`, else the sum of the entries). */
  serverMs?: number;
  serverTiming?: string | null;
}

interface Download { path: string; type: string; start: number; duration: number; transfer: number; body: number; opaque?: boolean; newConnection?: boolean; protocol?: string }

function serverMs(header: string | null | undefined): number | undefined {
  if (!header) return undefined;
  const entries = header.split(',').map(part => ({ name: part.trim().split(';')[0], dur: Number(/dur=([\d.]+)/.exec(part)?.[1]) })).filter(e => Number.isFinite(e.dur));
  if (!entries.length) return undefined;
  return entries.find(e => e.name === 'total')?.dur ?? entries.reduce((sum, e) => sum + e.dur, 0);
}

type Find = (name: string, where?: (e: MetricEvent) => boolean) => MetricEvent | undefined;

// The flow's stages, in order. `bg` ones run alongside the flow (the PIR key upload starts on the first
// touch, before the passkey) and get the timeline's lower lane. A stage without `pick` is its event.
const STAGES: { key: string; label: string; title: string; event?: string; pick?: (find: Find) => MetricEvent | undefined; bg?: boolean; timeline?: false }[] = [
  { key: 'passkey', label: 'Passkey', title: 'passkey_prompt: the (mock) passkey prompt', event: 'passkey_prompt' },
  {
    key: 'upload', label: 'PIR key upload', bg: true,
    title: 'pir_params: uploading the PIR client’s public parameters (~7 MB), started on the first touch, ahead of round 1. When round 1 carried them itself, its own upload (pir_upload, round lookup)',
    pick: find => find('pir_params') || find('pir_upload', e => e.meta?.round === 'lookup'),
  },
  { key: 'uploadWait', label: 'Upload wait', title: 'pir_params waitMs: how long round 1 still waited for the key upload, i.e. the part of the upload on the critical path', timeline: false },
  { key: 'round1', label: 'PIR round 1', title: 'pir_lookup: the lookup query (credential fingerprint → leaf index), request to answer', event: 'pir_lookup' },
  { key: 'round2', label: 'PIR round 2', title: 'pir_path: the key + Merkle path query, request to answer', event: 'pir_path' },
  { key: 'pir', label: 'PIR total', title: 'pir_retrieve: from the signed assertion to the decoded key and path (both rounds, decoding, any wait for the upload)', event: 'pir_retrieve', timeline: false },
  { key: 'directory', label: 'Key (directory)', title: 'directory_lookup: the whole key directory, when there is no PIR service or PIR failed', event: 'directory_lookup' },
  { key: 'proverWait', label: 'Prover wait', title: 'prover_wait: how long the flow waited for the prover to be ready', event: 'prover_wait' },
  { key: 'proveSignature', label: 'Signature proof', bg: true, title: 'prove_signature: the signature half of the split proof, started once round 1 has the key, alongside round 2', event: 'prove_signature' },
  { key: 'prove', label: 'Accumulator proof', title: 'prove_accumulator: the accumulator half, once round 2 has the Merkle path (waits for the signature half on the same prover)', event: 'prove_accumulator' },
  { key: 'submit', label: 'Submit + verify', title: 'proof_submit: POST /verify/proof, including the server’s verification', event: 'proof_submit' },
];

function waitForMessage(frame: HTMLIFrameElement, type: string, timeoutMs: number): Promise<any> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => { removeEventListener('message', onMsg); reject(new Error(`No result after ${timeoutMs / 1000}s`)); }, timeoutMs);
    function onMsg(e: MessageEvent) {
      if (e.source !== frame.contentWindow || e.origin !== location.origin) return;
      if (e.data?.type !== type) return;
      clearTimeout(timer);
      removeEventListener('message', onMsg);
      resolve(e.data.data);
    }
    addEventListener('message', onMsg);
  });
}

async function runOnce(n: number, opts: { promptMs: number; thinkMs: number; timeoutMs: number; coldCache: boolean }): Promise<Run> {
  const stage = $('#stage');
  stage.replaceChildren();
  const startEpoch = performance.timeOrigin + performance.now();
  const since = (epoch: number) => epoch - startEpoch;
  const run: Run = { n, coldCache: opts.coldCache, sessionId: null, ok: false, totalMs: 0, spans: [], stages: {}, requests: [], resources: [], events: [] };
  try {
    const sessionId = await createSession();
    run.sessionId = sessionId;
    run.sessionMs = since(performance.timeOrigin + performance.now());
    run.requests.push({ path: '/widget/session', method: 'POST', via: 'direct', start: 0, totalMs: run.sessionMs, bytesUp: sessionBytes.up, bytesDown: sessionBytes.down });
    const frame = document.createElement('iframe');
    frame.title = `Pirsona widget, run ${n}`;
    frame.allow = 'publickey-credentials-get *; publickey-credentials-create *';
    const real = authenticator() !== 'mock';
    const q = new URLSearchParams(real
      ? { session: sessionId, bench: '1', authenticator: authenticator() }
      : { session: sessionId, bench: '1', mockPasskey: '1', promptMs: String(opts.promptMs), thinkMs: String(opts.thinkMs) });
    if (real) setStatus(`Run ${n}: tap “Use existing” in the widget, then confirm with your ${authenticator() === 'platform' ? 'passkey' : 'security key'}`);
    if (params.get('prover')) q.set('prover', params.get('prover')!);
    if (params.get('proverThreads')) q.set('proverThreads', params.get('proverThreads')!);
    // The workers fetch their wasm past the HTTP cache (cache: 'reload'). Not Clear-Site-Data: Chrome
    // can hold that response for minutes while it wipes a large cache. Only the wasm is re-fetched;
    // scripts/bench.js gives every run a new browser context instead (a whole first visit).
    if (opts.coldCache) q.set('coldWasm', '1');
    // ?pirsona_ohttp=1 on this page sends every request of the widget through the Oblivious HTTP relay.
    if (params.get('pirsona_ohttp') === '1') q.set('ohttp', '1');
    frame.src = `/widget?${q}`;
    const result = waitForMessage(frame, 'pirsona:bench', opts.timeoutMs);
    // The widget's requests and downloads follow the result, once its last upload is through.
    const transfers = waitForMessage(frame, 'pirsona:bench-transfers', opts.timeoutMs + 10_000).catch(() => null);
    stage.appendChild(frame);
    const data = await result;
    run.totalMs = since(performance.timeOrigin + performance.now());
    const sent = await Promise.race([transfers, new Promise<null>(resolve => setTimeout(() => resolve(null), 10_000))]);
    for (const r of sent?.requests || []) {
      run.requests.push({
        path: r.path, method: r.method, via: 'relay', start: since(r.startEpoch),
        uploadMs: r.uploadMs, waitMs: r.waitMs, downloadMs: r.downloadMs, totalMs: r.uploadMs + r.waitMs + r.downloadMs,
        bytesUp: r.bytesUp, bytesDown: r.bytesDown, plainUp: r.plainUp, plainDown: r.plainDown,
        encryptMs: r.encryptMs, decryptMs: r.decryptMs, status: r.status, serverMs: serverMs(r.serverTiming), serverTiming: r.serverTiming,
      });
    }
    run.resources = (sent?.resources || []).map((r: any) => ({ path: r.path, type: r.type, start: since(r.startEpoch), duration: r.duration, transfer: r.transfer, body: r.body, opaque: r.opaque || undefined, newConnection: r.newConnection, protocol: r.protocol }));
    run.ok = Boolean(data.ok);
    if (!run.ok) run.error = String(data.meta?.error || data.meta?.stage || 'failed');
    run.events = data.events || [];
    const at = (e: MetricEvent) => since(data.startEpoch + e.t);
    const find: Find = (name, where) => run.events.filter(e => e.event === name && (!where || where(e))).pop();

    const ready = find('widget_ready');
    if (ready) run.readyAt = at(ready);
    // A real authenticator: the run starts with the visitor's tap on "Use existing" (the checkbox
    // was clicked by the page); the mock one: with the checkbox tap.
    const tap = authenticator() !== 'mock' ? find('signin_click') : find('first_click');
    if (tap) run.tapAt = at(tap);
    const end = find('flow_end');
    if (end && tap) run.tapToVerifiedMs = at(end) + (end.duration || 0) - at(tap);
    if (ready) run.spans.push({ name: 'load', start: 0, end: run.readyAt! });
    for (const s of STAGES) {
      const e = s.pick ? s.pick(find) : s.event ? find(s.event) : undefined;
      if (!e || e.duration == null) continue;
      run.stages[s.key] = e.duration;
      if (s.timeline !== false) run.spans.push({ name: s.key, start: at(e), end: at(e) + e.duration, bg: s.bg });
    }
    const wait = find('pir_params')?.meta?.waitMs;
    if (typeof wait === 'number') run.stages.uploadWait = wait;
    const wasmVia = (name: string, label: string) => {
      const w = find(name)?.meta?.wasm as { transfer?: number | null; cached?: boolean } | null | undefined;
      if (!w) return null;
      return `${label} ${w.cached ? 'cached' : w.transfer ? (w.transfer / 1048576).toFixed(1) + ' MB' : '?'}`;
    };
    run.wasm = [wasmVia('prover_wasm_load', 'prover'), wasmVia('pir_wasm_load', 'PIR')].filter(Boolean).join(', ') || undefined;
    // The workers fetch their wasm themselves, so it is not in the page's resource timing.
    for (const [name, path] of [['prover_wasm_load', '/vega/pop_vega_bg.wasm'], ['pir_wasm_load', '/pir/pop_pir_bg.wasm']]) {
      const e = find(name);
      const w = e?.meta?.wasm as { durationMs?: number; transfer?: number | null; body?: number | null } | null | undefined;
      if (e && w) run.resources.push({ path, type: 'worker', start: at(e), duration: w.durationMs || 0, transfer: w.transfer || 0, body: w.body || 0 });
    }
    const pir = find('pir_retrieve');
    run.keyVia = pir ? (pir.ok === false ? 'pir→directory' : 'pir') : find('directory_lookup') ? 'directory' : undefined;
  } catch (e: any) {
    run.totalMs = since(performance.timeOrigin + performance.now());
    run.error = e?.message || String(e);
  }
  return run;
}

// --- Rendering ---

const fmt = (n: number | undefined) => (n == null || !Number.isFinite(n) ? '—' : n >= 10000 ? (n / 1000).toFixed(1) + ' s' : Math.round(n) + ' ms');

function stats(xs: number[]) {
  const s = xs.filter(Number.isFinite).sort((a, b) => a - b);
  if (!s.length) return null;
  const q = (p: number) => s[Math.min(s.length - 1, Math.ceil(p * s.length) - 1)];
  return { n: s.length, median: s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2, mean: s.reduce((a, b) => a + b, 0) / s.length, p90: q(0.9), min: s[0], max: s[s.length - 1] };
}

const COLUMNS: { label: string; get: (r: Run) => number | undefined; title?: string }[] = [
  { label: 'Total', get: r => r.totalMs, title: 'Session request sent → widget verified, on this page’s clock' },
  { label: 'Tap → verified', get: r => r.tapToVerifiedMs, title: 'The widget’s own end-to-end: the tap on the checkbox to verified ' },
  { label: 'Session', get: r => r.sessionMs, title: 'POST /widget/session' },
  { label: 'Widget ready', get: r => r.readyAt, title: 'Run start → the widget shows the checkbox (iframe load + /config)' },
  ...STAGES.map(s => ({ label: s.label, get: (r: Run) => r.stages[s.key], title: s.title })),
];

function render(runs: Run[], total: number) {
  const done = runs.filter(r => r.ok);
  const head = `<tr><th>Run</th>${COLUMNS.map(c => `<th title="${c.title || ''}">${c.label}</th>`).join('')}<th>Key via</th><th title="How the prover and PIR wasm arrived: downloaded, or from the HTTP cache">Wasm</th></tr>`;
  const body = runs.map(r => `<tr class="${r.ok ? '' : 'is-err'}"><td>${r.n}${r.n === 1 || r.coldCache ? ' <span class="tag">cold</span>' : ''}</td>${COLUMNS.map(c => `<td>${fmt(c.get(r))}</td>`).join('')}<td>${r.keyVia || '—'}</td><td>${r.wasm || '—'}</td></tr>${r.error ? `<tr class="is-err"><td></td><td colspan="${COLUMNS.length + 2}" class="err">${escapeHtml(r.error)}</td></tr>` : ''}`).join('');
  const summaryRows = (label: string, set: Run[]) => {
    if (set.length < 2) return '';
    return (['median', 'mean', 'p90', 'min', 'max'] as const).map((k, i) => `<tr class="sum${i === 0 ? ' first' : ''}"><td>${i === 0 ? `<b>${label}</b> ` : ''}${k}</td>${COLUMNS.map(c => `<td>${fmt(stats(set.map(c.get).filter((v): v is number => v != null))?.[k])}</td>`).join('')}<td></td><td></td></tr>`).join('');
  };
  // With a cold cache every run is like run 1, so there is no warm subset to show apart.
  const warm = done.filter(r => r.n !== 1 && !r.coldCache);
  $('#results').innerHTML = runs.length ? `<table><thead>${head}</thead><tbody>${body}</tbody>
    <tbody>${summaryRows(`All ${done.length}`, done)}${warm.length !== done.length ? summaryRows(`Warm ${warm.length}`, warm) : ''}</tbody></table>` : '';
  renderTimeline(runs);
  renderTransfers(done);
  $('#progress').textContent = runs.length < total ? `Run ${runs.length + 1} of ${total}…` : `${done.length} of ${total} verified`;
  ($('#export') as HTMLButtonElement).disabled = !runs.length;
}

const bytes = (n: number | undefined) => (n == null || !Number.isFinite(n) ? '—' : n >= 1048576 ? (n / 1048576).toFixed(2) + ' MB' : n >= 10240 ? (n / 1024).toFixed(1) + ' KB' : Math.round(n) + ' B');
const median = (xs: number[]) => stats(xs)?.median;

// The cost of each request, as the median over the verified runs of that request's per-run sum (a
// path called several times in a run, like the status poll, counts once with all its calls).
function renderTransfers(runs: Run[]) {
  const el = $('#transfers');
  if (!runs.some(r => r.requests.length > 1)) {
    el.innerHTML = runs.length ? '<p>Per-request detail is recorded for runs through the relay.</p>' : '';
    return;
  }
  const keyOf = (t: Transfer) => `${t.method} ${t.path}`;
  const keys: string[] = [];
  for (const r of runs) for (const t of r.requests) if (!keys.includes(keyOf(t))) keys.push(keyOf(t));
  const fields: { label: string; title: string; get: (t: Transfer) => number | undefined; show: (n: number | undefined) => string }[] = [
    { label: 'Up', title: 'Bytes sent: the encrypted message for a relayed request, the body for a direct one', get: t => t.bytesUp, show: bytes },
    { label: 'Down', title: 'Bytes received', get: t => t.bytesDown, show: bytes },
    { label: 'Upload', title: 'Sending the request', get: t => t.uploadMs, show: fmt },
    { label: 'Wait', title: 'Request sent → first byte of the answer: relay, gateway and handler', get: t => t.waitMs, show: fmt },
    { label: 'Server', title: 'The handler’s own time, where it reports one (Server-Timing); part of Wait', get: t => t.serverMs, show: fmt },
    { label: 'Download', title: 'Receiving the answer', get: t => t.downloadMs, show: fmt },
    { label: 'Total', title: 'Upload + wait + download', get: t => t.totalMs, show: fmt },
    { label: 'Crypto', title: 'Binary HTTP and HPKE in the browser, both directions', get: t => (t.encryptMs == null ? undefined : t.encryptMs + (t.decryptMs || 0)), show: fmt },
  ];
  // Per run: the sum over the calls matching `pick`; undefined when no call reported the field.
  const perRun = (pick: (t: Transfer) => boolean, get: (t: Transfer) => number | undefined) => runs.map(r => {
    const vals = r.requests.filter(pick).map(get).filter((v): v is number => v != null);
    return vals.length ? vals.reduce((a, b) => a + b, 0) : undefined;
  }).filter((v): v is number => v != null);
  const row = (label: string, pick: (t: Transfer) => boolean, cls = '') => {
    const calls = median(runs.map(r => r.requests.filter(pick).length));
    return `<tr class="${cls}"><td>${label}</td><td>${calls == null ? '—' : calls}</td>${fields.map(f => `<td>${f.show(median(perRun(pick, f.get)))}</td>`).join('')}</tr>`;
  };
  const head = `<tr><th>Request</th><th title="Calls per run (median)">Calls</th>${fields.map(f => `<th title="${f.title}">${f.label}</th>`).join('')}</tr>`;
  const body = keys.map(k => {
    const direct = runs.some(r => r.requests.some(t => keyOf(t) === k && t.via === 'direct'));
    return row(`<code>${escapeHtml(k)}</code>${direct ? ' <span class="tag">direct</span>' : ''}`, t => keyOf(t) === k);
  }).join('');
  const downloads = runs.map(r => r.resources.reduce((sum, d) => sum + d.transfer, 0));
  el.innerHTML = `<table><thead>${head}</thead><tbody>${body}</tbody>
    <tbody>${row('<b>All relayed</b>', t => t.via === 'relay', 'sum first')}</tbody></table>
    <p class="tl-note">Medians over ${runs.length} verified run${runs.length === 1 ? '' : 's'}. Requests overlap, so the times do not add up to the run’s total.
      The widget’s page also downloaded ${bytes(median(downloads))} of scripts, styles and wasm per run (in the JSON, with every request of every run).</p>`;
}

const SPAN_LABEL: Record<string, string> = { load: 'Widget load', ...Object.fromEntries(STAGES.filter(s => s.timeline !== false).map(s => [s.key, s.label])) };

function renderTimeline(runs: Run[]) {
  const max = Math.max(1, ...runs.map(r => r.totalMs));
  const legend = Object.entries(SPAN_LABEL).filter(([k]) => runs.some(r => r.spans.some(s => s.name === k)))
    .map(([k, l]) => `<span><i class="sw s-${k}"></i>${l}</span>`).join('');
  $('#timeline').innerHTML = runs.length ? `<div class="legend">${legend}</div>${runs.map(r => `<div class="tl-row"><span class="tl-n">${r.n}</span><div class="tl-track">${r.spans
    .map(s => `<i class="s-${s.name}${s.bg ? ' bg' : ''}" style="left:${(s.start / max) * 100}%;width:${Math.max(0.2, ((s.end - s.start) / max) * 100)}%" title="${SPAN_LABEL[s.name]}: ${fmt(s.end - s.start)}"></i>`).join('')}<b class="tl-end" style="left:${(r.totalMs / max) * 100}%"></b></div><span class="tl-total">${fmt(r.totalMs)}</span></div>`).join('')}
    <div class="tl-axis"><span>0</span><span>${fmt(max)}</span></div>
    ${runs.some(r => r.spans.some(s => s.bg)) ? '<p class="tl-note">The lower lane runs alongside the flow: the PIR key upload starts on the first touch.</p>' : ''}` : '';
}

function escapeHtml(s: string) {
  return s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]!));
}

function setStatus(text: string, error = false) {
  const el = $('#progress');
  el.textContent = text;
  el.classList.toggle('err', error);
}

// --- Controls ---

// On a device (?report=1) the browser may reload the page in the middle of a series: iOS Safari
// does when it runs short of memory, which a rotation of the phone can set off. With ?autostart=1
// the series would then start over. What is finished is kept in localStorage under this page's
// address (one per series) and taken up again after a reload; `pageLoads` in the result says how
// often that happened.
const SAVE_KEY = 'pirsona-bench-progress:' + location.pathname + location.search;
const resumable = params.get('report') === '1';
function loadProgress(): { done: any[]; pageLoads: number } {
  if (!resumable) return { done: [], pageLoads: 1 };
  try { const p = JSON.parse(localStorage.getItem(SAVE_KEY) || 'null'); if (p && Array.isArray(p.done)) return p; } catch { /* start afresh */ }
  return { done: [], pageLoads: 0 };
}
function saveProgress(done: any[], pageLoads: number) {
  if (resumable) try { localStorage.setItem(SAVE_KEY, JSON.stringify({ done, pageLoads })); } catch { /* storage full or off */ }
}
function clearProgress() { try { localStorage.removeItem(SAVE_KEY); } catch { /* nothing kept */ } }

let lastResult: { config: Record<string, unknown>; runs: Run[] } | null = null;
let stopRequested = false;

async function start() {
  const runsN = Math.max(1, Math.min(200, Number($<HTMLInputElement>('#runs').value) || 10));
  const promptMs = Math.max(0, Number($<HTMLInputElement>('#promptMs').value) || 0);
  const thinkMs = Math.max(0, Number($<HTMLInputElement>('#thinkMs').value) || 0);
  const pauseMs = Math.max(0, Number($<HTMLInputElement>('#pauseMs').value) || 0);
  const coldCache = $<HTMLInputElement>('#coldCache').checked;
  const startBtn = $<HTMLButtonElement>('#start');
  const stopBtn = $<HTMLButtonElement>('#stop');
  startBtn.disabled = true;
  stopBtn.disabled = false;
  stopRequested = false;
  const progress = loadProgress();
  const pageLoads = progress.pageLoads + 1;
  // The runs finished before a reload, if any. A failed one (the screen turned off, the network
  // dropped) is not kept: reloading the page does it again.
  const runs: Run[] = progress.done.filter((r: Run) => r.ok);
  saveProgress(runs, pageLoads);
  const config = { pageLoads, runs: runsN, promptMs, thinkMs, pauseMs, coldCache, origin: location.origin, userAgent: navigator.userAgent, cores: navigator.hardwareConcurrency, proverThreads: Number(params.get('proverThreads')) || null, authenticator: authenticator(), realKey: authenticator() === 'mock' ? null : loadRealKey(authenticator()), crossOriginIsolated: self.crossOriginIsolated, startedAt: new Date().toISOString() };
  lastResult = { config, runs };
  try {
    if (authenticator() === 'mock') await ensureKey();
    else if (!loadRealKey(authenticator())) throw new Error('Register the authenticator first (Register).');
    render(runs, runsN);
    while (runs.length < runsN && !stopRequested) {
      const i = runs.length + 1;
      runs.push(await runOnce(i, { promptMs, thinkMs, timeoutMs: 180_000, coldCache }));
      saveProgress(runs, pageLoads);
      render(runs, runsN);
      if (i < runsN && pauseMs) await new Promise(r => setTimeout(r, pauseMs));
    }
    if (stopRequested) setStatus(`Stopped after ${runs.length} run${runs.length === 1 ? '' : 's'}`);
    console.log("[bench-e2e] " + JSON.stringify({ config, runs }));
    // ?report=1 (scripts/bench.js --external, e.g. on a phone): hand the result to the server, where
    // bench.js picks it up, instead of only showing it here.
    if (params.get('report') === '1') await report({ config, runs });
  } catch (e: any) {
    setStatus(e?.message || String(e), true);
    // In a suite (scripts/suite.js) the series must still end: send what there is, with the error.
    if (params.get('report') === '1' && params.get('suite')) await report({ config, runs, error: e?.message || String(e) }).catch(() => {});
  } finally {
    startBtn.disabled = false;
    stopBtn.disabled = true;
  }
}

// Hands the result to the server (scripts/bench.js --external picks it up there). In a suite
// (?suite=ORIGIN, scripts/suite.js) the page then goes back to the suite's page for the next series.
async function report(result: Record<string, unknown> & { runs: Run[] }) {
  setStatus('Sending the results to the server…');
  const res = await fetch('/bench/results', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(result) });
  if (res.ok) clearProgress();
  const verified = result.runs.filter(r => r.ok).length;
  setStatus(res.ok ? `Done: ${verified} of ${result.runs.length} runs verified, results sent` : `Sending the results failed (HTTP ${res.status}): use Download JSON`, !res.ok);
  const suite = params.get('suite');
  if (suite && res.ok) {
    setStatus(`Done: ${verified} of ${result.runs.length} runs verified, results sent; back to the suite…`);
    await new Promise(r => setTimeout(r, 1500));
    location.href = `${suite}/?after=${encodeURIComponent(params.get('suiteJob') || '')}`;
  }
}

// Keeps a phone's screen on during a series (a locked screen stops the runs); not everywhere.
async function keepAwake() {
  try {
    const lock = await (navigator as any).wakeLock?.request('screen');
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible' && lock?.released) keepAwake(); }, { once: true });
  } catch (_) { /* not supported or not allowed: set Auto-Lock to Never */ }
}

function download() {
  if (!lastResult) return;
  const blob = new Blob([JSON.stringify(lastResult, null, 2)], { type: 'application/json' });
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = `pirsona-e2e-${new Date().toISOString().replace(/[:.]/g, '-')}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

function init() {
  // Started by a runner (a phone, the suite): the server shapes the link, the tip about throttling
  // in the developer tools does not apply.
  if (params.get('report') === '1' || params.get('autostart') === '1') $('#slower-network-tip').hidden = true;
  for (const id of ['runs', 'promptMs', 'thinkMs', 'pauseMs']) if (params.get(id)) $<HTMLInputElement>('#' + id).value = params.get(id)!;
  if (params.has('coldCache')) $<HTMLInputElement>('#coldCache').checked = params.get('coldCache') !== '0';
  showKey(loadMockPasskey());
  const chosen = params.get('authenticator') && document.querySelector<HTMLInputElement>(`#authenticator input[value="${CSS.escape(params.get('authenticator')!)}"]`);
  if (chosen) chosen.checked = true;
  $('#authenticator').addEventListener('change', onAuthenticatorChange);
  $('#registerReal').addEventListener('click', registerReal);
  if (authenticator() !== 'mock') onAuthenticatorChange();
  $('#start').addEventListener('click', start);
  $('#stop').addEventListener('click', () => { stopRequested = true; setStatus('Stopping after this run…'); });
  $('#export').addEventListener('click', download);
  $('#resetKey').addEventListener('click', () => { saveMockPasskey(null); showKey(null, ' (a new one is registered on the next start)'); });
  if (params.get('report') === '1') keepAwake();
  if (params.get('autostart') === '1') start();
}

init();
