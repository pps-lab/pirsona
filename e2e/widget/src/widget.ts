import { startRegistration, startAuthentication } from '@simplewebauthn/browser';
import type { ProofStrategy, WebAuthnCredential } from './proof/types';
import type { PirConfig, PirRetriever } from './pir';
import { FlowMetrics, resourceTimings, fromEpoch } from './metrics';
import { installRelayFetch, type RelayTiming } from './core/ohttp';
import { loadMockPasskey, mockAuthenticate } from './auth/mock-passkey';

// Parse URL parameters
const params = new URLSearchParams(window.location.search);
const relayed = params.get('ohttp') === '1';
// The session the page created.
const sessionId = params.get('session');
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

// The benchmark's own record of every relayed call (bench-e2e.ts).
const relayLog: RelayTiming[] = [];
if (relayed) {
  installRelayFetch((timing) => {
    const path = timing.path.replace(/^\/widget\/[0-9a-f]{32}(?=\/|$)/, '/widget/:id');
    if (bench) relayLog.push({ ...timing, path });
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
// Latency instrumentation (metrics.ts): user steps, transfers and compute stages of this page.
const metrics = new FlowMetrics();
let proverTimingsRecorded = false;
let currentState = 'checkbox';
let proof: any = null;
let passkeysSupported: boolean | null = null;
let proofStrategy: ProofStrategy | null = null;
let stateBeforeError = 'form';
// A passkey ceremony is in flight. A second click would start another WebAuthn request, which
// aborts the first one and surfaces as "No passkey used" — so both buttons are off until it ends.
let passkeyBusy = false;
// Private retrieval of our key + Merkle path (see pir.ts).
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

// --- ZK proof strategy (lazy-loaded) ---
const PROVER = 'vega';

let proofStrategyPromise: Promise<ProofStrategy> | null = null;
function getProofStrategy(): Promise<ProofStrategy> {
  if (!proofStrategyPromise) {
    proofStrategyPromise = (async () => {
      const { VegaProofStrategy, defaultProverThreads } = await import('./proof/vegaproof');
      // The tree depth fixes the accumulator circuit; the paper's measurements prove with 8
      // threads on the laptop and 4 on the phone (the multithreaded build needs a cross-origin
      // isolated page, else 1 thread).
      const threads = benchNum('proverThreads') || defaultProverThreads();
      proofStrategy = new VegaProofStrategy('/vega-worker.js' + workerSuffix, pirConfig?.height ?? treeDepth, threads);
      await proofStrategy.init();
      return proofStrategy;
    })();
    proofStrategyPromise.catch(() => { proofStrategyPromise = null; });
  }
  return proofStrategyPromise;
}

// Start of a stage reported after the fact, for mark(): from a worker's wall-clock start, or a page
// performance.now() value. A worker that reports none gets its row flagged.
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
  if (!pirConfig || pirUploadStarted) return;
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

// Key + path for the credential that just signed, from the PIR service. The assertion signature
// picks our key among the (rare) fingerprint collisions.
async function fetchKeyData(
  credential: { id: string; response: { authenticatorData: string; clientDataJSON: string; signature: string } },
  onKey?: (key: { pubKeyX: Uint8Array; pubKeyY: Uint8Array }) => void,
) {
  if (!pirConfig) throw new Error('This server has no PIR service');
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
    recordPirTimings(pir);
    endPir({ ok: false, bytesUp: pir.timings.uploadBytes, meta: { error: String(e && e.message || e).slice(0, 200) } });
    throw e;
  } finally {
    pir.dispose();
    pirRetriever = null;
    pirRetrieverPromise = null;
    pirUploadStarted = false;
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

// --- postMessage helpers ---
function postToParent(type: string, data: any) {
  const target = window.parent;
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

// --- Passkey support detection ---
function supportsPasskeys(): Promise<boolean> {
  try {
    if (mockPasskey) return Promise.resolve(true);
    // The benchmark with a security key: a desktop without a built-in authenticator still uses it.
    if (params.get('bench') === '1' && params.get('authenticator') === 'cross-platform') return Promise.resolve(true);
    if (typeof window === 'undefined' || typeof window.PublicKeyCredential === 'undefined') return Promise.resolve(false);
    if (typeof PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable === 'function') {
      return PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable();
    }
    return Promise.resolve(false);
  } catch (e) { return Promise.resolve(false); }
}

function applyPasskeySupport(supported: boolean) {
  if (supported) return;
  const title = document.querySelector('.widget-title') as HTMLElement | null;
  if (title) title.textContent = 'No passkey support in this browser';
  document.querySelectorAll<HTMLElement>('.sign-in-btn, .create-passkey-btn').forEach(btn => { btn.style.display = 'none'; });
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
      showError('No passkey used', 'form', 'Create one first.');
      metrics.end(false, { stage: 'passkey_prompt' });
      return null;
    }).then(credential => {
      if (!credential) return;
      endPrompt({ ok: true });

      setProgress(0.1, 'Fetching your key');
      setState('loading');

      // Our public key and Merkle path, retrieved privately.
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
        // A key only round 2 confirmed starts it here.
        startSignature({ pubKeyX: keyData.pubKeyX, pubKeyY: keyData.pubKeyY });
        setProgress(0.45, 'Generating your proof');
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
        const strategy = sig.strategy;
        const zkProof = {
          type: strategy.splitType,
          proof: new Uint8Array(0),
          publicInputs: [...sig.half.publicValues, ...acc.publicValues],
        };
        console.log(`[pirsona] split proof: signature ${sig.half.proveMs}ms, accumulator ${acc.proveMs}ms`);
        const proofEncoded = encodeProof('zk-webauthn-v2', sig.half.proof) + '.' + encodeProof('zk-webauthn-v2', acc.proof);
        // On the wire the proofs go as raw bytes (base64 would add a third): the signature half's
        // length (4 bytes, big-endian), that half, then the accumulator half.
        const body = new Uint8Array(4 + sig.half.proof.length + acc.proof.length);
        new DataView(body.buffer).setUint32(0, sig.half.proof.length);
        body.set(sig.half.proof, 4);
        body.set(acc.proof, 4 + sig.half.proof.length);

        // Submit the ZK proof to the server, which verifies it.
        setProgress(0.85, 'Checking the proof');
        const verifyRes = await metrics.timeFetch('proof_submit', baseUrl + '/verify/proof', {
          method: 'POST',
          headers: {
            'Content-Type': 'application/octet-stream',
            'x-pirsona-circuit': String(strategy.splitCircuitVersion),
          },
          body,
        });
        if (!verifyRes.ok) {
          const d = await verifyRes.json();
          throw new Error(d.error || 'ZK proof verification failed');
        }
        const serverResult = await verifyRes.json();

        return {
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
  metrics.begin('register', 'create_click');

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

// Subline for a passkey the server refused to add to the set.
const KEY_POLICY_HINTS: Record<string, string> = {
  no_attestation: 'Use a hardware-backed key.',
};

// --- Checkbox click ---
function handleCheckboxClick() {
  if (checkboxClicked) return;
  checkboxClicked = true;
  // The tap that starts the widget, at the moment it happens, even while the session is still
  // loading. checkbox_click below is recorded once the session is known.
  metrics.mark('first_click', { meta: { ready: isReady } });
  const check = document.querySelector('.checkbox-hit')!;
  check.classList.add('is-checked');
  check.setAttribute('aria-checked', 'true');

  if (!isReady) {
    // Clicked while the first request is still out: tick now, continue once the session is known.
    check.classList.add('is-pending');
    const clickedAt = performance.now();
    ready.then(() => {
      check.classList.remove('is-pending');
      if (currentState !== 'checkbox') return; // e.g. the session came back already verified
      startPirUpload('early_click');
      metrics.mark('checkbox_click', { meta: { earlyMs: Math.round(performance.now() - clickedAt) } });
      showForm();
    });
    return;
  }

  metrics.mark('checkbox_click');
  showForm();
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
      // Whether the request opened a connection (a reused one has connectStart = connectEnd), and
      // the protocol: on HTTP/1.1, requests to one origin at once each need a connection of their own.
      newConnection: e.connectEnd > e.connectStart,
      protocol: e.nextHopProtocol || undefined,
    });
  }
  return rows;
}

// Sent after the flow's result: /done is still on its way then.
async function sendBenchTransfers() {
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

  if (!sessionId) {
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
    // Relay mode: same-origin paths, so PIR goes through the relay like every other API call.
    if (config.treeDepth) treeDepth = config.treeDepth;
    pirConfig = config.pir && config.pir.url ? { url: relayed ? '' : config.pir.url, height: config.pir.height } : null;

    isReady = true;
    markReady();

    if (config.proof) {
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
    metrics.mark('widget_ready', { duration: metrics.now(), meta: { returned: Boolean(config.proof), pir: Boolean(pirConfig) } });
  })
  .catch(() => {
    showFatal('Session expired');
  });
}

init();
