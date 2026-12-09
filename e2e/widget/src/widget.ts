import { startRegistration, startAuthentication } from '@simplewebauthn/browser';
import QRCode from 'qrcode';
import type { ProofStrategy, WebAuthnCredential } from './proof/types';
import type { PirConfig, PirRetriever } from './pir';
import { FlowMetrics, clientContext, resourceTimings, fromEpoch } from './metrics';
import { installRelayFetch, type RelayTiming } from './core/ohttp';
import { loadMockPasskey, mockAuthenticate } from './auth/mock-passkey';

// Parse URL parameters
const params = new URLSearchParams(window.location.search);
const relayed = params.get('ohttp') === '1';
// In relay mode the id is in the fragment (popup) or comes later from createSessionThroughRelay.
let sessionId = params.get('session') || new URLSearchParams(location.hash.slice(1)).get('session');
const mode = params.get('mode') || 'iframe';
const theme = params.get('theme') || 'light';
const action = params.get('action') || '';

// End-to-end benchmark (public/bench-e2e.html). `mockPasskey=1` signs with the software key the bench
// page registered (auth/mock-passkey.ts) instead of opening the passkey prompt; `promptMs` holds that
// fake prompt open for as long as a real biometric would take. `bench=1` clicks through by itself
// (checkbox, then "Use existing" after `thinkMs`) and posts the flow's rows to the parent at the end.
const mockPasskey = params.get('mockPasskey') === '1' ? loadMockPasskey() : null;
const bench = params.get('bench') === '1';
const benchNum = (name: string) => Math.max(0, Number(params.get(name)) || 0);
// `coldWasm=1`: the prover and PIR workers download their wasm again (and are themselves loaded from
// a fresh URL) instead of taking them from the HTTP cache.
const workerSuffix = params.get('coldWasm') === '1' ? `?cold=${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}` : '';

// The benchmark's own record of every relayed call, metrics uploads included (bench-e2e.ts).
const relayLog: RelayTiming[] = [];
// The SDK sets this wherever a relay is available (see relayMode in core/session.ts).
if (relayed) {
  installRelayFetch((timing) => {
    const path = timing.path.replace(/^\/widget\/[0-9a-f]{32}(?=\/|$)/, '/widget/:id');
    if (bench) relayLog.push({ ...timing, path });
    if (path.endsWith('/metrics')) return; // Its own row would only keep the next flush busy.
    const { uploadMs, waitMs, downloadMs, bytesUp, bytesDown } = timing;
    metrics.mark('relay_request', {
      duration: uploadMs + waitMs + downloadMs,
      bytesUp,
      bytesDown,
      meta: { path, uploadMs, waitMs, downloadMs },
    });
  });
}

let baseUrl = '/widget/' + sessionId;
let parentOrigin: string | null = null;
// Latency instrumentation (metrics.ts): user steps, transfers and compute stages, posted to the
// server per session. Flows: verify, register, handoff (QR to a phone), appclip (iOS).
const metrics = new FlowMetrics({
  source: 'web-widget',
  sessionId,
  context: clientContext({
    mode, theme, prover: 'vega', inIframe: window.self !== window.top,
    // Benchmark rows are tagged so they can be told apart from real visitors.
    ...(bench || mockPasskey ? { bench, mockPasskey: Boolean(mockPasskey), promptMs: benchNum('promptMs'), thinkMs: benchNum('thinkMs'), coldWasm: Boolean(workerSuffix) } : {}),
  }),
});
let proverTimingsRecorded = false;
let currentState = 'checkbox';
let pollingInterval: ReturnType<typeof setInterval> | null = null;
let pollTick: (() => void) | null = null;
// The host page shows a large copy of the handoff QR outside the iframe while this is true.
let hostQrShown = false;
let proof: any = null;
let passkeysSupported: boolean | null = null;
let proofStrategy: ProofStrategy | null = null;
let stateBeforeError = 'form';
// A passkey ceremony is in flight. A second click would start another WebAuthn request, which
// aborts the first one and surfaces as "No passkey used" — so both buttons are off until it ends.
let passkeyBusy = false;
// Private retrieval of our key + Merkle path (see pir.ts); null when the server has no PIR service,
// in which case the whole key directory is downloaded instead (fetchPubKey).
let pirConfig: PirConfig | null = null;
// The credential tree's height (from /config), for the prover's accumulator circuit.
let treeDepth = 20;
let pirRetriever: PirRetriever | null = null;
// The one retriever being created: getPir() is called by the early upload and again by the lookup,
// and both must get the same client even while its module is still loading.
let pirRetrieverPromise: Promise<PirRetriever> | null = null;
let pirUploadStarted = false;

// Resolves once /config has loaded (and, in relay mode, the session exists). Handlers are bound as
// soon as the script runs, so a click during that first request is held here instead of dropped.
let markReady: () => void;
const ready = new Promise<void>(r => { markReady = r; });
let isReady = false;
let checkboxClicked = false;

// Passkey options fetched while the form is on screen, so "Use existing" goes straight to the prompt
// (and stays inside Safari's user-activation window). One use only: the server keeps one challenge per
// session, and /register/start replaces it.
let verifyOptions: Promise<any> | null = null;

// --- App Clip (iOS) ---
// When the server has an App Clip configured and we're in iOS Safari, ticking the checkbox opens the
// clip instead of showing passkeys. The clip authenticates THIS widget session (we're already on the
// phone, so no handoff session is needed) — the invocation URL just carries our own id, and we poll
// our own status. An iframe can't show the App Clip card itself, so the URL is opened as a new tab.
let appClipEnabled = false;
// Opened on the sibling app host (appClip.appLinkOrigin) when the server has one: iOS only opens an
// installed app for a universal link to a different domain than the page's. Without the app, that
// host redirects to our own /mobile, which shows the App Clip card.
let appClipUrl = `${location.origin}/mobile?sessionId=${sessionId}`;

// App Clip cards only render in Safari / SFSafariViewController; other iOS browsers and in-app
// WKWebViews get passkeys.
function isIOSSafari(): boolean {
  const ua = navigator.userAgent;
  const ios = /iPhone|iPad|iPod/.test(ua)
    || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1); // iPadOS masquerades as a Mac
  return ios && /Safari\//.test(ua) && !/CriOS|FxiOS|EdgiOS|OPiOS|DuckDuckGo/.test(ua);
}

// A session started with appClipRedirect: false (config.mobileWebPage) opens /mobile_demo the same way:
// the phone page without the redirect to the App Clip link (banner and card stay).
let mobileWebPage = false;

const useAppClip = () => (appClipEnabled || mobileWebPage) && isIOSSafari();

// --- ZK proof strategy (lazy-loaded) ---
const PROVER = 'vega';

let proofStrategyPromise: Promise<ProofStrategy> | null = null;
function getProofStrategy(): Promise<ProofStrategy> {
  if (!proofStrategyPromise) {
    proofStrategyPromise = (async () => {
      const { VegaProofStrategy } = await import('./proof/vegaproof');
      // The tree depth fixes the accumulator circuit; the paper's phone measurements prove with 4
      // threads (the multithreaded build needs a cross-origin isolated page, else 1 thread).
      const threads = benchNum('proverThreads') || Math.min(4, navigator.hardwareConcurrency || 1);
      proofStrategy = new VegaProofStrategy('/vega-worker.js' + workerSuffix, pirConfig?.height ?? treeDepth, threads);
      await proofStrategy.init();
      return proofStrategy;
    })();
    proofStrategyPromise.catch(() => { proofStrategyPromise = null; });
  }
  return proofStrategyPromise;
}

// Start of a stage reported after the fact, for mark(): from a worker's wall-clock start, or a page
// performance.now() value. A worker from before these fields (cached) has none: the row is then
// flagged so the dashboard leaves it off the timeline instead of placing it at the wrong time.
function placed(start: number | undefined, epoch = true): { start?: number } {
  return typeof start === 'number' && Number.isFinite(start) ? { start: epoch ? fromEpoch(start) : start } : {};
}
function noStart(start: number | undefined): { noStart?: true } {
  return typeof start === 'number' && Number.isFinite(start) ? {} : { noStart: true };
}

// The prover's own init timings (wasm load, key setup), once; `waitMs` is how long the flow actually
// waited for it at this point, which is what the user felt.
function recordProverReady(strategy: ProofStrategy, waitMs: number) {
  if (proverTimingsRecorded) return;
  proverTimingsRecorded = true;
  const t = (strategy as any).timings;
  if (t) {
    // Both ran in the worker, possibly long before now: their starts come from the worker.
    metrics.mark('prover_wasm_load', { duration: t.wasmLoadMs, bytesDown: t.wasm?.transfer ?? undefined, ...placed(t.wasmStart), meta: { wasm: t.wasm ?? null, prover: PROVER, ...noStart(t.wasmStart) } });
    metrics.mark('prover_setup', { duration: t.setupMs, ...placed(t.setupStart), meta: { prover: PROVER, ...noStart(t.setupStart) } });
  }
  // Recorded the moment the wait ended.
  metrics.mark('prover_wait', { duration: waitMs, meta: { prover: PROVER } });
}

function encodeProof(type: string, proof: Uint8Array): string {
  if (type === 'zk-webauthn-v2') {
    let binary = '';
    for (let i = 0; i < proof.length; i++) binary += String.fromCharCode(proof[i]);
    return btoa(binary);
  }
  return Array.from(proof).map(b => b.toString(16).padStart(2, '0')).join('');
}

// --- Base64url helpers ---
function base64urlToBytes(b64url: string): Uint8Array {
  const b64 = b64url.replace(/-/g, '+').replace(/_/g, '/');
  const pad = b64.length % 4 === 0 ? '' : '='.repeat(4 - (b64.length % 4));
  const binary = atob(b64 + pad);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

// --- Public key lookup ---
// Downloads the whole key directory and picks our own entry locally, so the server can't tell
// which credential is about to prove. A stand-in for PIR (cheaper than PIR up to ~2^16 keys).
// The inclusion path is read straight from the served tree levels; no hashing happens here.
interface KeyDirectory {
  root: string;
  depth: number;
  zeros: string[];
  keys: [string, string | null, string | null][];
  levels: string[][];
}

async function fetchPubKey(credentialId: string) {
  const res = await metrics.timeFetch('http', '/v1/pubkeys');
  if (!res.ok) throw new Error('Could not load the key directory');
  const dir: KeyDirectory = await res.json();
  const index = dir.keys.findIndex(k => k && k[0] === credentialId);
  if (index < 0) throw new Error('Public key not found');
  const [, x, y] = dir.keys[index];
  if (!x || !y) throw new Error('Not a P-256 key');

  const merklePath: string[] = [];
  const merklePathIndices: number[] = [];
  for (let i = 0, idx = index; i < dir.depth; i++, idx >>= 1) {
    merklePath.push(dir.levels[i][idx ^ 1] ?? dir.zeros[i]);
    merklePathIndices.push(idx & 1);
  }
  return {
    pubKeyX: base64urlToBytes(x),
    pubKeyY: base64urlToBytes(y),
    merkleRoot: dir.root,
    merklePath,
    merklePathIndices,
  };
}

// --- Private key lookup (PIR) ---
// Each presence check gets a fresh client (fresh Spiral keys), so two checks cannot be linked.
function getPir(): Promise<PirRetriever> {
  if (!pirRetrieverPromise) {
    // Before this was shared, a lookup that came while the module loaded made a second client: round 1
    // then sent the parameters itself while the first client's upload (unrecorded) competed with it.
    const p: Promise<PirRetriever> = import('./pir').then(({ PirRetriever }) => {
      pirRetriever = new PirRetriever(pirConfig!, '/pir-worker.js' + workerSuffix);
      return pirRetriever;
    });
    pirRetrieverPromise = p;
    p.catch(() => { if (pirRetrieverPromise === p) pirRetrieverPromise = null; });
  }
  return pirRetrieverPromise;
}

// The visitor's first touch of the widget (hover, focus or press on the checkbox, or the sign-in
// button): start the PIR client and upload its public parameters (~7 MB) now, so that by the time
// the passkey has signed, round 1 only carries the queries. Once per retriever; a check that
// discards the retriever (fresh keys) starts over on the next click.
function startPirUpload(reason: string) {
  if (!pirConfig || pirUploadStarted || useAppClip()) return;
  pirUploadStarted = true;
  metrics.mark('pir_upload_start', { meta: { reason } });
  getPir().then(pir => pir.upload()).catch(() => {});
  // The prover's keys as well (a few seconds of setup): both are ready before the passkey answers.
  getProofStrategy().catch(() => {});
}

const PIR_UPLOAD_EVENTS = ['pointerenter', 'pointerdown', 'focus', 'keydown'];
function bindPirUpload(el: Element | null) {
  if (!el) return;
  for (const type of PIR_UPLOAD_EVENTS) el.addEventListener(type, () => startPirUpload(type), { passive: true });
}

// Key + path for the credential that just signed: through the PIR service when configured, else the
// directory. The assertion signature picks our key among the (rare) fingerprint collisions.
async function fetchKeyData(
  credential: { id: string; response: { authenticatorData: string; clientDataJSON: string; signature: string } },
  onKey?: (key: { pubKeyX: Uint8Array; pubKeyY: Uint8Array }) => void,
) {
  if (pirConfig) {
    const pir = await getPir();
    const endPir = metrics.span('pir_retrieve');
    try {
      const authData = base64urlToBytes(credential.response.authenticatorData);
      const clientDataJSON = base64urlToBytes(credential.response.clientDataJSON);
      const clientDataHash = new Uint8Array(await crypto.subtle.digest('SHA-256', clientDataJSON.buffer as ArrayBuffer));
      const signedMessage = new Uint8Array(authData.length + clientDataHash.length);
      signedMessage.set(authData);
      signedMessage.set(clientDataHash, authData.length);
      const keyData = await pir.retrieve(
        { credentialId: base64urlToBytes(credential.id), signedMessage, signature: base64urlToBytes(credential.response.signature) },
        status => setProgress(0.15, status),
        onKey,
      );
      recordPirTimings(pir);
      endPir({ ok: true, bytesUp: pir.timings.uploadBytes, meta: { candidates: pir.timings.candidates ?? null } });
      return keyData;
    } catch (e: any) {
      // A key registered seconds ago may not have reached the service yet; the directory has it.
      console.warn('[pirsona] PIR retrieval failed, falling back to the key directory:', e);
      recordPirTimings(pir);
      endPir({ ok: false, bytesUp: pir.timings.uploadBytes, meta: { error: String(e && e.message || e).slice(0, 200) } });
    } finally {
      pir.dispose();
      pirRetriever = null;
      pirRetrieverPromise = null;
      pirUploadStarted = false;
    }
  }
  const endDir = metrics.span('directory_lookup');
  try {
    const keyData = await fetchPubKey(credential.id);
    endDir({ ok: true });
    return keyData;
  } catch (e: any) {
    endDir({ ok: false, meta: { error: String(e && e.message || e).slice(0, 200) } });
    throw e;
  }
}

// One row per PIR stage from the retriever's timings: key generation, each round's transfer with the
// service's Server-Timing, and decoding.
function recordPirTimings(pir: PirRetriever) {
  const t = pir.timings;
  // All of these are reported after the retrieval: each carries its own start (worker stages as
  // wall-clock ms, the rounds as page performance.now()).
  if (t.keygenMs != null) {
    metrics.mark('pir_wasm_load', { duration: t.wasmLoadMs, bytesDown: t.wasm?.transfer ?? undefined, ...placed(t.wasmStart), meta: { wasm: t.wasm ?? null, ...noStart(t.wasmStart) } });
    metrics.mark('pir_keygen', { duration: t.keygenMs, ...placed(t.keygenStart), meta: { ...noStart(t.keygenStart) } });
  }
  // The early upload (ahead of the passkey prompt) and how much of it round 1 still had to wait for.
  if (t.params) {
    if (t.params.uploadMs != null) metrics.mark('pir_upload', { duration: t.params.uploadMs, bytesUp: t.params.up, ...placed(t.params.postStart, false), meta: { round: 'params' } });
    metrics.mark('pir_params', { duration: t.params.ms, bytesUp: t.params.up, ok: t.params.status === 204 || t.params.status === 200, ...placed(t.params.start, false), meta: { fetchMs: t.params.fetchMs, uploadMs: t.params.uploadMs, status: t.params.status, waitMs: t.paramsWaitMs ?? null } });
  }
  for (const round of ['lookup', 'path'] as const) {
    const r = t[round];
    if (!r) continue;
    // Only the requests carrying the client's public parameters: a round 1 that did not have them
    // uploaded ahead of time, or a round that re-sends them.
    const sentKeys = (r as any).resentParams || (round === 'lookup' && !(r as any).paramsAhead);
    if (sentKeys && r.uploadMs != null) metrics.mark('pir_upload', { duration: r.uploadMs, bytesUp: r.up, ...placed(r.postStart, false), meta: { round } });
    metrics.mark(`pir_${round}`, { duration: r.ms, bytesUp: r.up, bytesDown: r.down, ok: r.status === 200, ...placed(r.start, false), meta: { fetchMs: r.fetchMs, uploadMs: r.uploadMs, status: r.status, serverTiming: r.serverTiming, resentParams: (r as any).resentParams ?? false, paramsAhead: (r as any).paramsAhead ?? false } });
  }
  // One row per round's decode (they are apart in time: each follows its own round trip).
  for (const d of t.decodes || []) metrics.mark('pir_decode', { duration: d.ms, ...placed(d.start), meta: { round: d.round, ...noStart(d.start) } });
}

// --- Masking identity: status line and the 2px progress edge ---
function setProgress(fraction: number, status?: string) {
  const bar = document.querySelector('.progress') as HTMLElement | null;
  if (bar) {
    bar.classList.remove('is-done');
    (bar.firstElementChild as HTMLElement).style.width = Math.round(fraction * 100) + '%';
  }
  if (status) {
    const el = document.querySelector('.loading-status');
    if (el) el.textContent = status;
  }
}

function announce(text: string) {
  const el = document.querySelector('.sr');
  if (el) el.textContent = text;
}

// --- Browser capability detection ---
function canCreateInIframe() {
  if (window.self === window.top) return true;
  const isSafari = /Safari/.test(navigator.userAgent) && !/Chrome/.test(navigator.userAgent);
  if (isSafari) return false;
  const doc = document as any;
  if (doc.permissionsPolicy && doc.permissionsPolicy.allowsFeature) {
    return doc.permissionsPolicy.allowsFeature('publickey-credentials-create');
  }
  if (doc.featurePolicy && doc.featurePolicy.allowsFeature) {
    return doc.featurePolicy.allowsFeature('publickey-credentials-create');
  }
  return true;
}

// --- postMessage helpers ---
function postToParent(type: string, data: any) {
  const target = mode === 'popup' ? window.opener : window.parent;
  if (!target || !parentOrigin) return;
  target.postMessage({ type, data }, parentOrigin);
}

function sendResize() {
  const container = document.querySelector('.widget-container');
  if (container) {
    postToParent('pirsona:resize', { height: (container as HTMLElement).offsetHeight });
  }
}

// --- State management ---
function setState(state: string) {
  currentState = state;
  document.querySelectorAll('.widget-tooltip.show').forEach(t => t.classList.remove('show'));
  document.querySelectorAll('.state').forEach(s => s.classList.remove('active'));
  const el = document.querySelector('.state-' + state);
  if (el) el.classList.add('active');
  (document.querySelector('.widget-container') as HTMLElement).dataset.state = state;
  if (state !== 'handoff' && hostQrShown) {
    hostQrShown = false;
    postToParent('pirsona:qr', { image: null });
  }
  const title = el?.querySelector('.t, .s');
  if (title) announce(title.textContent || '');
  requestAnimationFrame(sendResize);
}

// The title is the cause (one line, ellipsized; the full text is its tooltip); the line under it
// says what happens next and offers "Try again", which works like dismiss.
function showError(msg: string, returnTo?: string, sub = 'Nothing was shared.', kind: 'fault' | 'policy' = 'fault') {
  stateBeforeError = returnTo || currentState;
  document.querySelector('.state-error')?.classList.toggle('is-policy', kind === 'policy');
  const errorText = document.querySelector('.error-text') as HTMLElement | null;
  if (errorText) { errorText.textContent = msg.replace(/\.$/, ''); errorText.title = msg; }
  const errorSub = document.querySelector('.error-sub');
  if (errorSub) {
    errorSub.textContent = sub + ' ';
    const retry = document.createElement('a');
    retry.textContent = 'Try again';
    retry.addEventListener('click', dismissError);
    errorSub.appendChild(retry);
  }
  setState('error');
}

function dismissError() {
  if (stateBeforeError === 'form') showForm();
  else setState(stateBeforeError);
}

function clearError() {
  const errorText = document.querySelector('.error-text');
  if (errorText) errorText.textContent = '';
}

function stopPolling() {
  if (pollingInterval) { clearInterval(pollingInterval); pollingInterval = null; }
  pollTick = null;
}

// --- Passkey support detection ---
function supportsPasskeys(): Promise<boolean> {
  try {
    if (mockPasskey) return Promise.resolve(true);
    if (typeof window === 'undefined' || typeof window.PublicKeyCredential === 'undefined') return Promise.resolve(false);
    if (typeof PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable === 'function') {
      return PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable();
    }
    return Promise.resolve(false);
  } catch (e) { return Promise.resolve(false); }
}

function applyPasskeySupport(supported: boolean) {
  if (supported) return;
  const signInBtn = document.querySelector('.sign-in-btn') as HTMLElement | null;
  const createBtn = document.querySelector('.create-passkey-btn') as HTMLElement | null;
  const phoneLink = document.querySelector('.use-phone-link') as HTMLElement | null;
  const title = document.querySelector('.widget-title') as HTMLElement | null;
  if (signInBtn) signInBtn.style.display = 'none';
  if (createBtn) createBtn.style.display = 'none';
  if (title) title.textContent = useAppClip() && !mobileWebPage ? 'Verify in the Pirsona app' : 'Verify on your phone';
  if (phoneLink) {
    phoneLink.className = 'wbtn use-phone-link';
    phoneLink.parentElement?.classList.add('is-single');
    const label = phoneLink.querySelector('.phone-label');
    if (label) label.textContent = useAppClip() && !mobileWebPage ? 'Open the Pirsona app' : 'Use your phone';
  }
}

// Every route into the passkey form goes through here: detect platform-authenticator support once,
// then show the form with the right buttons.
// Detection starts at load, so the form is normally shown without waiting on it.
let passkeySupportPromise: Promise<boolean> | null = null;
function detectPasskeySupport(): Promise<boolean> {
  if (!passkeySupportPromise) {
    const endDetect = metrics.span('passkey_support');
    passkeySupportPromise = supportsPasskeys().then(supported => {
      passkeysSupported = supported;
      endDetect({ ok: supported });
      return supported;
    });
  }
  return passkeySupportPromise;
}

function showForm() {
  const show = (supported: boolean) => {
    setState('form');
    applyPasskeySupport(supported);
    metrics.mark('form_shown', { meta: { passkeys: supported } });
    if (supported) prefetchVerifyOptions();
  };
  if (passkeysSupported !== null) show(passkeysSupported);
  else detectPasskeySupport().then(show);
}

function fetchVerifyOptions(prefetch: boolean): Promise<any> {
  return metrics.timeFetch('http', baseUrl + '/verify/start', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
  }, prefetch ? { meta: { prefetch: true } } : {})
  .then(res => {
    if (!res.ok) throw new Error('Failed to start verification');
    return res.json();
  });
}

function prefetchVerifyOptions() {
  if (verifyOptions) return;
  const p = fetchVerifyOptions(true);
  verifyOptions = p;
  p.catch(() => { if (verifyOptions === p) verifyOptions = null; });
}

// The prefetched options if there are any (a failed prefetch is retried), else a fresh request.
function takeVerifyOptions(): Promise<any> {
  const p = verifyOptions;
  verifyOptions = null;
  return p ? p.catch(() => fetchVerifyOptions(false)) : fetchVerifyOptions(false);
}

// --- Success handler ---
function showVerified() {
  const bar = document.querySelector('.progress');
  if (bar) bar.classList.add('is-done');
  const expiry = document.querySelector('.success-expiry');
  if (expiry) {
    const mins = proof && proof.expiresAt ? Math.round((proof.expiresAt * 1000 - Date.now()) / 60000) : 0;
    expiry.textContent = mins > 0 ? `Proof expires in ${mins} min` : 'No personal data was shared';
  }
  const check = document.querySelector('.checkbox-hit');
  if (check) check.setAttribute('aria-checked', 'true');
  setState('success');
}

function handleSuccess(proofData: any) {
  proof = proofData;
  showVerified();
  postToParent('pirsona:verified', { proof });

  if (mode === 'popup' && window.opener) {
    setTimeout(() => { window.close(); }, 1500);
  }
}

// --- WebAuthn handlers ---
function setPasskeyBusy(busy: boolean) {
  passkeyBusy = busy;
  document.querySelectorAll<HTMLButtonElement>('.sign-in-btn, .create-passkey-btn').forEach(btn => {
    btn.disabled = busy;
    btn.setAttribute('aria-busy', String(busy));
  });
}

// The passkey prompt, or the benchmark's software key.
function authenticate(options: any): ReturnType<typeof startAuthentication> {
  if (!mockPasskey) return startAuthentication(options);
  const delay = benchNum('promptMs');
  return new Promise(r => setTimeout(r, delay)).then(() => mockAuthenticate(mockPasskey, options)) as any;
}

function handleVerify() {
  if (passkeyBusy) return;
  setPasskeyBusy(true);
  clearError();
  metrics.begin('verify', 'signin_click', { meta: { pir: Boolean(pirConfig) } });

  takeVerifyOptions()
  .then(options => {
    // Start loading the prover (Vega: key setup in a worker) while the passkey prompt is open. The
    // PIR upload normally started on the visitor's first touch of the widget; this is the fallback.
    getProofStrategy().catch(() => {});
    startPirUpload('verify');
    // Save raw challenge bytes for ZK proof generation
    const challengeBytes = base64urlToBytes(options.challenge);

    // The passkey prompt: how long the user takes on the biometric (or to cancel).
    const endPrompt = metrics.span('passkey_prompt');
    return authenticate(options).catch(err => {
      endPrompt({ ok: false, meta: { error: String(err && err.name || err).slice(0, 80) } });
      showError('No passkey used', 'form', 'Create one, or use your phone.');
      metrics.end(false, { stage: 'passkey_prompt' });
      return null;
    }).then(credential => {
      if (!credential) return;
      endPrompt({ ok: true });

      setProgress(0.1, 'Fetching your key');
      setState('loading');

      // Our public key and Merkle path, retrieved privately when the server has a PIR service.
      // The proof is split: the signature half needs only the key, so it starts as soon as round 1
      // has it and runs while round 2 fetches the Merkle path; the accumulator half follows the path.
      const base = {
        credentialId: credential.id,
        authenticatorData: base64urlToBytes(credential.response.authenticatorData),
        clientDataJSON: base64urlToBytes(credential.response.clientDataJSON),
        signature: base64urlToBytes(credential.response.signature),
        challenge: challengeBytes,
      };
      let signatureHalf: Promise<{ strategy: any; blind: string; half: any; endProve: (o?: any) => void }> | null = null;
      const startSignature = (key: { pubKeyX: Uint8Array; pubKeyY: Uint8Array }) => {
        if (signatureHalf) return;
        signatureHalf = (async () => {
          const proverWait = performance.now();
          const strategy: any = await getProofStrategy();
          recordProverReady(strategy, performance.now() - proverWait);
          const blind = strategy.constructor.newBlind();
          const endProve = metrics.span('prove_signature');
          const half = await strategy.proveSignature({ ...base, ...key }, blind);
          endProve({ ok: true, meta: { prover: PROVER, proofBytes: half.proof.length, workerProveMs: half.proveMs, threads: strategy.timings?.threads ?? null } });
          return { strategy, blind, half, endProve };
        })();
        signatureHalf.catch(() => {});
      };
      return fetchKeyData(credential, startSignature).then(async (keyData) => {
        // The directory fallback (or a key only round 2 confirmed) starts it here.
        startSignature({ pubKeyX: keyData.pubKeyX, pubKeyY: keyData.pubKeyY });
        setProgress(0.45, 'Generating your proof');
        const proofStart = performance.now();
        const sig = await signatureHalf!;
        const webauthnCred: WebAuthnCredential = {
          ...base,
          pubKeyX: keyData.pubKeyX,
          pubKeyY: keyData.pubKeyY,
          merkleRoot: keyData.merkleRoot,
          merklePath: keyData.merklePath,
          merklePathIndices: keyData.merklePathIndices,
        };
        const endAcc = metrics.span('prove_accumulator');
        const acc = await sig.strategy.proveAccumulator(webauthnCred, sig.blind);
        endAcc({ ok: true, meta: { prover: PROVER, proofBytes: acc.proof.length, workerProveMs: acc.proveMs, depth: keyData.merklePath.length } });
        const proofTimeMs = Math.round(performance.now() - proofStart);
        const strategy = sig.strategy;
        const zkProof = {
          type: strategy.splitType,
          proof: new Uint8Array(0),
          publicInputs: [...sig.half.publicValues, ...acc.publicValues],
        };
        console.log(`[pirsona] split proof: signature ${sig.half.proveMs}ms, accumulator ${acc.proveMs}ms`);
        const proofEncoded = encodeProof('zk-webauthn-v2', sig.half.proof) + '.' + encodeProof('zk-webauthn-v2', acc.proof);

        // Submit ZK proof to server — token is only issued after verification
        setProgress(0.85, 'Checking the proof');
        const verifyRes = await metrics.timeFetch('proof_submit', baseUrl + '/verify/proof', {
          method: 'POST',
          headers: {
            'Content-Type': 'application/json',
            'x-pirsona-circuit': String(strategy.splitCircuitVersion),
          },
          body: JSON.stringify({ proofType: zkProof.type, proof: proofEncoded, publicInputs: zkProof.publicInputs, clientProofTimeMs: proofTimeMs }),
        });
        if (!verifyRes.ok) {
          const d = await verifyRes.json();
          throw new Error(d.error || 'ZK proof verification failed');
        }
        const serverResult = await verifyRes.json();

        return {
          token: serverResult.proof.token,
          type: zkProof.type,
          proof: proofEncoded,
          publicInputs: zkProof.publicInputs,
          expiresAt: serverResult.proof.expiresAt,
        };
      }).then(proofData => {
        fetch(baseUrl + '/done', { method: 'POST' }).catch(() => {});
        handleSuccess(proofData);
        metrics.mark('resources', { meta: { resources: resourceTimings() } });
        metrics.end(true);
      });
    });
  })
  .catch(error => {
    showError(error.message || 'Verification failed', 'form');
    postToParent('pirsona:error', { error: error.message });
    metrics.end(false, { error: String(error && error.message || error).slice(0, 200) });
  })
  .finally(() => setPasskeyBusy(false));
}

function handleCreatePasskey() {
  if (passkeyBusy) return;
  clearError();
  metrics.begin('register', 'create_click', { meta: { popup: !canCreateInIframe() } });

  if (!canCreateInIframe()) {
    postToParent('pirsona:need-popup', { sessionId });
    metrics.mark('popup_requested');
    metrics.flush();
    return;
  }

  setPasskeyBusy(true);
  verifyOptions = null; // register/start replaces the session's challenge
  metrics.timeFetch('http', baseUrl + '/register/start', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
  })
  .then(res => {
    if (!res.ok) throw new Error('Failed to start registration');
    return res.json();
  })
  .then(regOptions => {
    const endPrompt = metrics.span('passkey_create_prompt');
    return startRegistration(regOptions).then(regCredential => {
      endPrompt({ ok: true });
      return metrics.timeFetch('http', baseUrl + '/register/complete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(regCredential),
      }).then(res => {
        if (!res.ok) return res.json().then(d => {
          throw Object.assign(new Error(d.error || 'Registration failed'), { code: d.code });
        });
        return res.json();
      }).then(result => {
        // Stored without an attestation (a benchmark server): say so, the key is not proven hardware-backed.
        if (result.attested === false) console.warn(`[pirsona] registered without attestation (format ${result.fmt})`);
        setProgress(0.6, result.attested === false ? 'Registered without attestation: not proven hardware-backed' : 'Registering your key');
        setState('loading');

        return new Promise<void>(r => { setTimeout(r, 3000); }).then(() => {
            fetch(baseUrl + '/done', { method: 'POST' }).catch(() => {});
          handleSuccess(result.proof);
          metrics.end(true);
        });
      });
    }, err => {
      endPrompt({ ok: false, meta: { error: String(err && err.name || err).slice(0, 80) } });
      throw err;
    });
  })
  .catch(error => {
    const policy = KEY_POLICY_HINTS[error.code];
    if (policy) showError(error.message, 'form', policy, 'policy');
    else showError(error.message || 'Something went wrong', 'form');
    postToParent('pirsona:error', { error: error.message, code: error.code });
    metrics.end(false, { error: String(error && error.message || error).slice(0, 200), code: error.code ?? null });
  })
  .finally(() => setPasskeyBusy(false));
}

// Subline for a passkey the server refused to add to the set (see registrationPolicyRejection).
const KEY_POLICY_HINTS: Record<string, string> = {
  no_attestation: 'Use a hardware-backed key.',
  untrusted_attestation: 'Use a hardware-backed key.',
  backup_eligible: 'Use a device-bound key.',
};

// --- Handoff: another device (QR) or the App Clip (iOS) completes a session while we poll it ---

// Poll a session until it carries a proof. 'authenticated' is enough — the proof is on the session;
// 'completed' is only the finishing page's UI acknowledgement (/done), which native clients may skip.
function watchSession(id: string) {
  stopPolling();
  let polls = 0;
  pollTick = () => {
    polls++;
    fetch('/widget/' + id + '/status')
    .then(res => res.ok ? res.json() : null)
    .then(data => {
      if (!data || currentState !== 'handoff') return;

      if (data.status === 'authenticated' || data.status === 'completed') {
        stopPolling();
        const p = data.proof || {};
        const remoteProof = {
          token: p.token || '',
          expiresAt: p.expiresAt || Math.floor(Date.now() / 1000) + 3600,
        };

        // The proof was generated on the other device — no "Masking identity" here.
        handleSuccess(remoteProof);
        metrics.end(true, { polls, remote: id === sessionId ? 'appclip' : 'phone' });
      } else if (data.status === 'expired') {
        stopPolling();
        showError('Session expired. Please try again.', 'form');
        metrics.end(false, { polls, error: 'expired' });
      }
    })
    .catch(() => {});
  };
  pollingInterval = setInterval(pollTick, 2000);
  pollTick();
}

// iOS pauses timers in background tabs; poll right away when the user comes back from the clip.
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && pollTick) pollTick();
});

// QR: "Open the camera, or use a passkey". App Clip: "Open again · Use a passkey".
function setHandoffMode(mode: 'qr' | 'app', label: string) {
  const el = document.querySelector('.state-handoff')!;
  el.classList.toggle('mode-qr', mode === 'qr');
  el.classList.toggle('mode-app', mode === 'app');
  const labelEl = document.querySelector('.handoff-label');
  if (labelEl) labelEl.textContent = label;
  const sub = document.querySelector('.handoff-sublabel');
  if (!sub) return;
  const passkey = document.createElement('a');
  passkey.addEventListener('click', e => { e.preventDefault(); stopPolling(); showForm(); });
  if (mode === 'qr') {
    passkey.textContent = 'use a passkey';
    sub.replaceChildren('Open the camera, or ', passkey);
  } else {
    const open = document.createElement('a');
    open.textContent = 'Open again';
    open.href = appClipUrl;
    open.target = '_blank';
    open.rel = 'noopener';
    passkey.textContent = 'Use a passkey';
    sub.replaceChildren(open, ' \u00b7 ', passkey);
  }
}

// Must be the first thing that runs on the tap: Safari drops any window.open that happens after an
// await. Returns false when the popup was blocked — the handoff row's link is then the tap target.
function openAppClipTab(): boolean {
  return window.open(appClipUrl, '_blank') !== null;
}

// App Clip opened (or blocked) — wait here while it authenticates our own session.
function startAppClipHandoff(opened: boolean) {
  clearError();
  metrics.begin('appclip', 'appclip_open', { ok: opened });
  if (mobileWebPage) setHandoffMode('app', opened ? 'Continue in the new tab' : 'Open the verification page');
  else setHandoffMode('app', opened ? 'Continue in the App Clip' : 'Open the App Clip');
  setState('handoff');
  watchSession(sessionId!);
}

// Desktop: mint a handoff session for the phone, show it as a QR, and poll it.
function startQRHandoff() {
  clearError();
  metrics.begin('handoff', 'phone_click');

  metrics.timeFetch('http', baseUrl + '/mobile-session', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
  })
  .then(res => {
    if (!res.ok) throw new Error('Failed to create mobile session');
    return res.json();
  })
  .then(session => {
    setHandoffMode('qr', 'Scan with your phone');
    setState('handoff');
    metrics.mark('qr_shown');

    const canvas = document.querySelector('.qr-canvas') as HTMLCanvasElement | null;
    if (canvas) {
      // Dark on light with a quiet zone: inverted codes are refused by some phone cameras.
      QRCode.toCanvas(canvas, session.url, { width: 120, margin: 1, errorCorrectionLevel: 'M', color: { dark: '#1a1816', light: '#ffffff' } });
    }
    // The row is too small to scan comfortably, so the host page draws a large copy outside the frame
    // (widget/src/auth/iframe.ts). Hosts on an older SDK ignore the message and keep the small one.
    QRCode.toDataURL(session.url, { width: 440, margin: 2, errorCorrectionLevel: 'M', color: { dark: '#1a1816', light: '#ffffff' } })
      .then(image => {
        if (currentState !== 'handoff') return;
        hostQrShown = true;
        postToParent('pirsona:qr', { image });
      })
      .catch(() => {});

    watchSession(session.sessionId);
  })
  .catch(error => {
    showError(error.message || 'Failed to create mobile session', 'form');
    metrics.end(false, { error: String(error && error.message || error).slice(0, 200) });
  });
}

// --- Checkbox click ---
function handleCheckboxClick() {
  if (checkboxClicked) return;
  checkboxClicked = true;
  // The tap that starts the widget (to the passkey screen, or the App Clip / phone handoff), at the
  // moment it happens, even while the session is still loading: where the dashboard's end-to-end
  // view starts its clock. checkbox_click below keeps its old timing (after the session is known).
  metrics.mark('first_click', { meta: { ready: isReady, appClip: useAppClip() } });
  const check = document.querySelector('.checkbox-hit')!;
  check.classList.add('is-checked');
  check.setAttribute('aria-checked', 'true');

  if (!isReady) {
    // Clicked while the first request is still out: tick now, continue once the session is known.
    // (An App Clip tab can then no longer open by itself; the handoff row's link takes over.)
    check.classList.add('is-pending');
    const clickedAt = performance.now();
    ready.then(() => {
      check.classList.remove('is-pending');
      if (currentState !== 'checkbox') return; // e.g. the session came back already verified
      startPirUpload('early_click');
      metrics.mark('checkbox_click', { meta: { appClip: useAppClip(), earlyMs: Math.round(performance.now() - clickedAt) } });
      if (useAppClip()) startAppClipHandoff(false);
      else showForm();
    });
    return;
  }

  // The visitor's first action; how long after the widget was ready they took it.
  metrics.mark('checkbox_click', { meta: { appClip: useAppClip() } });

  if (useAppClip()) {
    startAppClipHandoff(openAppClipTab());
    return;
  }
  showForm();
}

// The phone button: on iOS it means "hand off to the app", elsewhere "show a QR for my phone".
function handlePhoneClick() {
  if (useAppClip()) startAppClipHandoff(openAppClipTab());
  else startQRHandoff();
}

// --- Event binding ---
function bindEvents() {
  const checkboxHit = document.querySelector('.checkbox-hit');
  if (checkboxHit) checkboxHit.addEventListener('click', handleCheckboxClick);

  const checkboxLabel = document.querySelector('.checkbox-hit-label');
  if (checkboxLabel) checkboxLabel.addEventListener('click', handleCheckboxClick);

  const signInBtn = document.querySelector('.sign-in-btn');
  if (signInBtn) signInBtn.addEventListener('click', handleVerify);

  // The PIR parameter upload starts on the first touch of the checkbox or the sign-in button.
  bindPirUpload(checkboxHit);
  bindPirUpload(checkboxLabel);
  bindPirUpload(signInBtn);

  const createBtn = document.querySelector('.create-passkey-btn');
  if (createBtn) createBtn.addEventListener('click', handleCreatePasskey);

  const phoneLink = document.querySelector('.use-phone-link');
  if (phoneLink) phoneLink.addEventListener('click', handlePhoneClick);

  const infoBtn = document.querySelector('.widget-info-btn');
  if (infoBtn) infoBtn.addEventListener('click', () => {
    setState('info');
  });

  const infoClose = document.querySelector('.info-close');
  if (infoClose) infoClose.addEventListener('click', () => {
    setState('form');
  });

  const errorClose = document.querySelector('.error-close');
  if (errorClose) errorClose.addEventListener('click', dismissError);
}

// --- Listen for messages from parent ---
window.addEventListener('message', e => {
  if (!parentOrigin || e.origin !== parentOrigin) return;
  const msg = e.data || {};

  if (msg.type === 'pirsona:popup-result' && msg.data && msg.data.proof) {
    proof = msg.data.proof;
    showVerified();
    metrics.end(true, { via: 'popup' });
  } else if (msg.type === 'pirsona:popup-error') {
    showError((msg.data && msg.data.error) || 'Popup verification failed');
    metrics.end(false, { via: 'popup' });
  }
});

// --- ResizeObserver ---
const observer = new ResizeObserver(() => { sendResize(); });
observer.observe(document.querySelector('.widget-container')!);

// Unrecoverable (no usable session): the error row without a retry or dismiss.
function showFatal(msg: string, sub = 'Reload the page to try again.') {
  document.querySelector('.error-text')!.textContent = msg;
  document.querySelector('.error-sub')!.textContent = sub;
  (document.querySelector('.error-close') as HTMLElement).style.display = 'none';
  setState('error');
}

// --- Theme: light, dark or auto (follows the visitor's system setting) ---
function applyTheme() {
  const dark = theme === 'dark' || (theme === 'auto' && matchMedia('(prefers-color-scheme: dark)').matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}

// --- Relay mode: open the session from here ---
// The host page makes no call to Pirsona, so the widget creates the session. It asks the embedding page
// for the site key, and reads which site that is from e.origin, which the browser sets.
function waitForSiteConfig(): Promise<{ origin: string; siteKey: string; returnUrl: string; returnedSession: string | null; appClipRedirect?: boolean }> {
  return new Promise(resolve => {
    window.addEventListener('message', function onInit(e) {
      if (e.source !== window.parent || e.data?.type !== 'pirsona:init') return;
      window.removeEventListener('message', onInit);
      resolve({ ...e.data.data, origin: e.origin });
    });
    window.parent.postMessage({ type: 'pirsona:frame-ready' }, '*');
  });
}

async function createSessionThroughRelay() {
  const { origin, siteKey, returnUrl, returnedSession, appClipRedirect } = await waitForSiteConfig();

  // Back from the app with a verified session: pick that up rather than starting over.
  if (returnedSession) {
    const res = await fetch(`/widget/${encodeURIComponent(returnedSession)}/status`).catch(() => null);
    if (res?.ok && (await res.json()).proof) return returnedSession;
  }

  const res = await fetch('/widget/session', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'x-api-key': siteKey, 'x-pirsona-origin': origin },
    body: JSON.stringify({ returnUrl, appClipRedirect: appClipRedirect !== false }),
  });
  if (!res.ok) {
    const data = await res.json().catch(() => ({}));
    throw Object.assign(new Error(data.error || 'Failed to create widget session'), { code: data.code as string | undefined });
  }
  return (await res.json()).sessionId as string;
}

function useSession(id: string) {
  sessionId = id;
  baseUrl = '/widget/' + id;
  appClipUrl = `${location.origin}/mobile?sessionId=${id}`;
  metrics.attach(id);
}

// --- Benchmark autorun ---
// Every download of this page (resource timing), for the benchmark's communication table. The relayed
// calls are left out: relayLog has them exactly, where a cross-origin entry shows no sizes.
function benchResources(): Record<string, unknown>[] {
  const entries = [...performance.getEntriesByType('navigation'), ...performance.getEntriesByType('resource')] as PerformanceResourceTiming[];
  const rows: Record<string, unknown>[] = [];
  for (const e of entries) {
    let url: URL;
    try { url = new URL(e.name, location.href); } catch { continue; }
    const sameOrigin = url.origin === location.origin;
    if (!sameOrigin && e.initiatorType === 'xmlhttprequest') continue;
    rows.push({
      path: sameOrigin ? url.pathname.replace(/^\/widget\/[0-9a-f]{32}(?=\/|$)/, '/widget/:id') : url.origin + url.pathname,
      type: e.entryType === 'navigation' ? 'document' : e.initiatorType,
      startEpoch: performance.timeOrigin + e.startTime,
      duration: Math.round(e.duration),
      transfer: e.transferSize || 0,
      body: e.encodedBodySize || 0,
      // A cross-origin response without Timing-Allow-Origin reports no sizes at all.
      opaque: !sameOrigin && !e.transferSize && !e.encodedBodySize,
    });
  }
  return rows;
}

// Sent after the flow's result: the last metrics upload and /done are still on their way then.
async function sendBenchTransfers() {
  await new Promise(resolve => setTimeout(resolve, 0)); // end() starts its flush after onEnd
  await metrics.idle();
  const deadline = performance.now() + 5000;
  for (let seen = -1; seen !== relayLog.length && performance.now() < deadline;) {
    seen = relayLog.length;
    await new Promise(resolve => setTimeout(resolve, 600));
  }
  postToParent('pirsona:bench-transfers', { sessionId, requests: relayLog.slice(), resources: benchResources() });
}

// The same handlers a visitor's clicks call, in order. The flow's rows go to the parent when it ends
// (success or failure), along with when this page started on the wall clock.
function runBench() {
  metrics.onEnd = (ok, meta) => {
    postToParent('pirsona:bench', { ok, meta, sessionId, startEpoch: metrics.startEpoch, events: metrics.snapshot() });
    sendBenchTransfers();
  };
  if (params.get('mockPasskey') === '1' && !mockPasskey) {
    metrics.begin('verify', 'bench_start');
    showError('No mock passkey on this origin', 'form');
    metrics.end(false, { error: 'no mock passkey' });
    return;
  }
  startPirUpload('bench');
  handleCheckboxClick();
  // A real authenticator (authenticator=platform|cross-platform): the browser opens its prompt only
  // from the visitor's own tap, so the run waits for the tap on "Use existing".
  if (params.get('authenticator')) return;
  const waitForForm = () => {
    if (currentState !== 'form') { setTimeout(waitForForm, 5); return; }
    setTimeout(handleVerify, benchNum('thinkMs'));
  };
  waitForForm();
}

// --- Init ---
async function init() {
  applyTheme();
  bindEvents();
  detectPasskeySupport();
  if (theme === 'auto') matchMedia('(prefers-color-scheme: dark)').addEventListener('change', applyTheme);
  if (mode === 'popup') document.body.classList.add('is-popup');

  const createdHere = relayed && !sessionId;
  if (createdHere) {
    try {
      useSession(await createSessionThroughRelay());
    } catch (e: any) {
      // A misconfigured key is the integrator's to fix: say what is wrong, here and in the console.
      if (e?.code === 'origin_not_allowed') showFatal('Site key not allowed on this site', 'Add this origin to the key’s allowed origins.');
      else if (e?.code === 'invalid_key') showFatal('Invalid site key', 'Check the siteKey passed to Pirsona.init().');
      else showFatal('Could not start verification');
      if (e?.code) console.error('[pirsona] ' + e.message);
      window.parent.postMessage({ type: 'pirsona:error', data: { error: e?.message || 'Session failed' } }, '*');
      return;
    }
  } else if (!sessionId) {
    showFatal('Missing session ID');
    return;
  }

  // Page load as the navigation timing saw it (iframe navigation start → DOM ready).
  try {
    const nav = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
    // domInteractive, not DOMContentLoaded: this module script runs before DCL has finished.
    // Navigation start is performance.now() = 0, before this script ran.
    if (nav) metrics.mark('page_load', { duration: nav.domInteractive || nav.responseEnd, start: 0, bytesDown: nav.transferSize || undefined, meta: { responseEnd: Math.round(nav.responseEnd), domInteractive: Math.round(nav.domInteractive) } });
  } catch { /* ignore */ }

  metrics.timeFetch('http', baseUrl + '/config')
  .then(res => {
    if (!res.ok) throw new Error('Session expired or invalid');
    return res.json();
  })
  .then(config => {
    parentOrigin = config.origin;
    appClipEnabled = Boolean(config.appClip);
    mobileWebPage = Boolean(config.mobileWebPage);
    appClipUrl = `${config.apiOrigin || location.origin}/${mobileWebPage ? 'mobile_demo' : 'mobile'}?sessionId=${sessionId}`;
    if (config.appClip?.appLinkOrigin && !mobileWebPage) appClipUrl = `${config.appClip.appLinkOrigin}/mobile?sessionId=${sessionId}`;
    // Relay mode: same-origin paths, so PIR goes through the relay like every other API call.
    if (config.treeDepth) treeDepth = config.treeDepth;
    pirConfig = config.pir && config.pir.url ? { url: relayed ? '' : config.pir.url, height: config.pir.height } : null;

    isReady = true;
    markReady();

    if (createdHere) postToParent('pirsona:session', { sessionId, returned: Boolean(config.proof) });

    if (config.proof) {
      // The visitor came back from the app on a new page, with this session in the URL.
      handleSuccess(config.proof);
    } else if (action === 'create') {
      setState('form');
      handleCreatePasskey();
    } else {
      setState('checkbox');
    }

    const container = document.querySelector('.widget-container') as HTMLElement;
    postToParent('pirsona:ready', { height: container.offsetHeight });
    if (bench && !config.proof) runBench();
    metrics.mark('widget_ready', { duration: metrics.now(), meta: { returned: Boolean(config.proof), appClip: appClipEnabled, pir: Boolean(pirConfig) } });
    metrics.flush();
  })
  .catch(() => {
    showFatal('Session expired');
  });
}

init();
