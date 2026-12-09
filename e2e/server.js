// Presence-check server for the end-to-end benchmark (bench page at /bench/e2e).
//
// A cut of the deployment's server to what one presence check needs: sessions, the widget's
// verify routes, the software-key registration the benchmark uses, the credential Merkle tree and
// its sync to the PIR service, the Oblivious HTTP gateway and the latency metrics. Accounts, the
// product pages, the phone handoff and the native-app routes are not part of this artifact.
const express = require('express');
const { generateAuthenticationOptions, generateRegistrationOptions, verifyRegistrationResponse } = require('@simplewebauthn/server');
const { decodeCredentialPublicKey, cose, isoBase64URL, isoCBOR } = require('@simplewebauthn/server/helpers');
const crypto = require('crypto');
const fs = require('fs');


// Vega verifier (vega/pkg/node, built by `npm run build:vega`). Setup is transparent and deterministic,
// so the verifier key is derived from the circuit at startup rather than loaded from a file. That and
// each verify are CPU-bound, so they run in a worker thread (vega-verifier-worker.js); the main thread
// only uses the wasm module for cheap calls (expectedPublicValues, and Poseidon in merkle.js).
//
// The client names its circuit in the `x-pirsona-circuit` header; this artifact has the one the
// rebuttal measurements used (clientDataJSON must start with
// {"type":"webauthn.get","challenge":"<challenge>", flags must have UP and UV).
// Version 3 is the same statement as a split proof (proofType zk-webauthn-split): a signature half,
// which the client proves while the Merkle path is still on its way, and an accumulator half, joined
// by a blinded link. That is the form the paper measures.
const VEGA_CIRCUIT_VERSION = 2;
const VEGA_SPLIT_CIRCUIT_VERSION = 3;
function parseCircuitVersion(header) {
  const v = Number(header);
  return v === VEGA_CIRCUIT_VERSION || v === VEGA_SPLIT_CIRCUIT_VERSION ? v : null;
}
const vega = require('./vega/pkg/node/pop_vega.js');
let vegaWorker = null;
let vegaNextId = 0;
const vegaPending = new Map();
function getVegaWorker() {
  if (vegaWorker) return vegaWorker;
  const { Worker } = require('worker_threads');
  const worker = new Worker(require('path').join(__dirname, 'vega-verifier-worker.js'), { workerData: { depth: merkle.TREE_DEPTH } });
  worker.on('message', (msg) => {
    if (msg.ready) return console.log(`[pirsona] Vega verifier keys derived: ${msg.circuits.map((c) => `v${c.circuit} ${c.ms}ms`).join(', ')}`);
    const p = vegaPending.get(msg.id);
    if (!p) return;
    vegaPending.delete(msg.id);
    if (msg.ok) p.resolve(msg.publicValues);
    else p.reject(new Error(msg.error));
  });
  const fail = (err) => {
    console.error('[pirsona] Vega verifier worker failed:', err && err.message ? err.message : err);
    for (const p of vegaPending.values()) p.reject(new Error('Vega verifier unavailable'));
    vegaPending.clear();
    vegaWorker = null; // restart on next use
  };
  worker.on('error', fail);
  worker.on('exit', (code) => { if (code !== 0) fail(new Error(`exit ${code}`)); });
  vegaWorker = worker;
  return worker;
}
// `accumulator`: the second half of a split proof (circuit 3).
function vegaVerify(proofBytes, circuit = VEGA_CIRCUIT_VERSION, accumulator = null) {
  const worker = getVegaWorker();
  const id = vegaNextId++;
  return new Promise((resolve, reject) => {
    vegaPending.set(id, { resolve, reject });
    worker.postMessage({ id, proof: proofBytes, circuit, accumulator });
  });
}

const app = express();
// Behind a local HTTPS proxy (run-local.js --public-host: Caddy), take the scheme from it.
if (process.env.TRUST_PROXY) app.set('trust proxy', 'loopback');


// Latency instrumentation (metrics.js): times every widget / registry request and asset the widget
// loads; the clients post their own timings to /widget/:id/metrics. Mounted before the body parsers,
// so a request's time starts when its headers arrive, not once a slow upload has finished.
const metrics = require('./metrics');
app.use(metrics.requestTimer());

// Oblivious HTTP gateway (ohttp.js): off unless configured. Before the parsers, so it reads raw bytes.
app.use(require('./ohttp').router({ port: process.env.PORT || 3000 }));

// Cross-origin isolation, so the prover can use the multithreaded build (SharedArrayBuffer), as the
// paper's phone measurements do. Every response of this server is same-site, so require-corp holds;
// the PIR service and the relay are fetched with CORS, which isolation allows. CROSS_ORIGIN_ISOLATION=0
// turns it off (the prover then runs on one thread).
if (process.env.CROSS_ORIGIN_ISOLATION !== '0') {
  app.use((req, res, next) => {
    res.set({
      'Cross-Origin-Opener-Policy': 'same-origin',
      'Cross-Origin-Embedder-Policy': 'require-corp',
      'Cross-Origin-Resource-Policy': 'cross-origin',
    });
    next();
  });
}

// The bench page's results from another device (bench-e2e.ts with ?report=1; scripts/bench.js
// --external polls for them). Only on a benchmark deployment, and before the 1 MB body limit.
let benchResults = null;
if (process.env.ALLOW_UNATTESTED_REGISTRATION === '1') {
  app.post('/bench/results', express.json({ limit: '100mb' }), (req, res) => {
    benchResults = { receivedAt: Date.now(), result: req.body };
    console.log(`[pirsona] bench results received: ${(req.body.runs || []).length} runs from ${req.get('user-agent')}`);
    res.status(204).end();
  });
  app.get('/bench/results', (req, res) => {
    const since = Number(req.query.since) || 0;
    if (!benchResults || benchResults.receivedAt < since) return res.status(204).end();
    res.json(benchResults);
  });
}

app.use(express.json({ limit: '1mb' }));
app.use('/js', (req, res, next) => {
  if (/\.min\.js(\.map)?$/.test(req.path)) res.set('Cache-Control', 'no-cache');
  next();
});
app.use('/js', express.static('widget/dist'));
// Vega browser prover (wasm-pack --target web output)
app.use('/vega', express.static('vega/pkg/web', { maxAge: '1d' }));
// Multithreaded build (wasm-bindgen-rayon), used when the page is cross-origin isolated.
// Its rayon helper workers import the package by its folder ('../../..' from snippets/…/src), which
// a bundler would resolve; without one, the folder itself answers with the package's module.
app.get('/vega-mt/', (req, res) => res.type('text/javascript').sendFile(require('path').join(__dirname, 'vega/pkg/web-mt/pop_vega.js')));
app.use('/vega-mt', express.static('vega/pkg/web-mt', { maxAge: '1d' }));
// PIR browser client (wasm-pack --target web output of pir/wasm, built by `npm run build:pir`)
app.use('/pir', express.static('pir/pkg/web', { maxAge: '1d' }));
// Public URL of the PIR service (pir/): when set, clients fetch their own key and Merkle path from it
// privately instead of downloading the whole /v1/pubkeys directory. Node pushes credential changes to
// its internal API via pir-sync.js (PIR_INTERNAL_URL + PIR_ADMIN_TOKEN).
const PIR_URL = process.env.PIR_URL || '';
// The site key the bench page uses to create sessions (BENCH_SITE_KEY): put in the page, and made
// valid in the database at startup (seedSiteKey below).
const DEMO_SITE_KEY = process.env.BENCH_SITE_KEY || 'pk_bench_local';
// End-to-end benchmark: N verifications in a row with a mock passkey (widget/src/bench-e2e.ts).
app.get(['/', '/bench/e2e', '/bench-e2e.html'], (req, res) => {
  res.type('html').send(fs.readFileSync('public/bench-e2e.html', 'utf-8').replaceAll('__DEMO_SITE_KEY__', DEMO_SITE_KEY));
});
// The two workers the widget starts (prover and PIR client).
app.get(['/pir-worker.js', '/vega-worker.js'], (req, res) => res.sendFile(req.path.slice(1), { root: 'public' }));

// Persistent credential storage (SQLite in local.db, or PostgreSQL with DATABASE_URL)
const db = require('./db');
const merkle = require('./merkle');
const pirSync = require('./pir-sync');

// --- Verification sessions (in-memory, 5-minute TTL) ---
// Minted by POST /widget/session with the site key; the widget iframe runs its check against it.
const SESSION_TTL_MS = 5 * 60 * 1000;
const sessions = new Map();

setInterval(() => {
  const now = Date.now();
  for (const [id, session] of sessions) {
    if (now > session.expiresAt) sessions.delete(id);
  }
}, 2 * 60 * 1000);

function createSession({ apiKeyId, origin = '', returnUrl = null, parentId = null, webOnly = false }) {
  const id = crypto.randomBytes(16).toString('hex');
  const session = {
    id,
    kind: parentId ? 'handoff' : 'widget',
    status: 'pending',
    createdAt: Date.now(),
    expiresAt: Date.now() + SESSION_TTL_MS,
    apiKeyId,
    origin,
    returnUrl,
    parentId,
    webOnly,
    mobileSessionId: null,
    visitorId: null,
    currentChallenge: null,
    proof: null,
  };
  sessions.set(id, session);
  metrics.record({ sessionId: id, source: 'server', flow: 'session', event: 'session_created', meta: { kind: session.kind, parentId, origin: origin || null } });
  return session;
}

// Live session or null; expired ones are dropped on the way out.
function getLiveSession(id) {
  const session = id && sessions.get(id);
  if (!session) return null;
  if (Date.now() > session.expiresAt) {
    sessions.delete(id);
    return null;
  }
  return session;
}

// The one place a session becomes 'authenticated'. Returns the proof for the response body.
// `via` names the endpoint that completed it (metrics: time from session creation to authentication,
// as the server sees it, i.e. including every user step in between).
async function markAuthenticated(session, via = 'unknown') {
  const token = await issueProofToken(session.apiKeyId);
  const expiresAt = Math.floor(Date.now() / 1000) + 3600;
  session.currentChallenge = null;
  session.status = 'authenticated';
  session.proof = { token, expiresAt };
  metrics.record({
    sessionId: session.id, source: 'server', flow: 'session', event: 'session_authenticated', ok: true,
    durationMs: Date.now() - session.createdAt, meta: { kind: session.kind, via, parentId: session.parentId },
  });
  // The visitor still has to get back to the return URL, however late in the TTL they verified.
  session.expiresAt = Date.now() + SESSION_TTL_MS;
  return session.proof;
}

// Poll body for a session: its status and, once authenticated, the proof. Gone/expired sessions report
// 'expired' with a 200 so pollers stop instead of spinning on a 404.
function sessionStatusBody(id) {
  const session = getLiveSession(id);
  if (!session) return { status: 'expired' };
  return { status: session.status, proof: session.proof };
}
function getWidgetRPConfig(req) {
  if (process.env.WIDGET_RP_ID) {
    return { rpID: process.env.WIDGET_RP_ID, rpName: 'Pirsona', origin: process.env.WIDGET_ORIGIN };
  }
  const host = req.get('host');
  const rpID = host.split(':')[0];
  const origin = `${req.protocol}://${host}`;
  return { rpID, rpName: 'Pirsona', origin };
}

// --- API key middleware ---
async function requireApiKey(req, res, next) {
  const key = req.get('x-api-key') || (req.get('authorization') || '').replace(/^Bearer\s+/i, '');
  if (!key) {
    return res.status(401).json({ error: 'Missing API key. Pass it via x-api-key header.' });
  }
  const keyHash = crypto.createHash('sha256').update(key).digest('hex');
  const apiKey = await db.getApiKeyByHash(keyHash);
  if (!apiKey) {
    return res.status(401).json({ error: 'Invalid site key. Check the siteKey passed to Pirsona.init().', code: 'invalid_key' });
  }

  // Check allowed origins if set
  if (apiKey.allowed_origins) {
    const allowed = apiKey.allowed_origins.split(',').map(s => s.trim()).filter(Boolean);
    if (allowed.length > 0) {
      const origin = req.get('origin') || req.get('referer') || '';
      const matches = allowed.some(a => origin === a || origin.startsWith(a + '/') || origin.startsWith(a + ':'));
      if (!matches) {
        return res.status(403).json({
          error: `This site key is not allowed on ${origin || 'this origin'}.`,
          code: 'origin_not_allowed',
          origin: origin || null,
        });
      }
    }
  }

  req.apiKeyId = apiKey.id;
  req.apiKeyUserId = apiKey.user_id;
  next();
}

// --- Widget session endpoints (iframe-based cross-site auth) ---

// CORS preflight for widget session creation
app.options('/widget/session', (req, res) => {
  res.set({
    'Access-Control-Allow-Origin': req.get('origin') || '*',
    'Access-Control-Allow-Methods': 'POST',
    'Access-Control-Allow-Headers': 'Content-Type, x-api-key',
    'Access-Control-Max-Age': '86400',
  });
  res.status(204).end();
});

// The page that embedded the widget. Only kept when it is on the session's own origin.
function sameOriginUrl(url, origin) {
  if (typeof url !== 'string' || !origin) return null;
  try {
    const u = new URL(url);
    return u.origin === origin && /^https?:$/.test(u.protocol) ? u.href : null;
  } catch (_) {
    return null;
  }
}

// The session's return URL with the session id attached.
function returnUrlWithSession(session) {
  if (!session.returnUrl) return null;
  const url = new URL(session.returnUrl);
  url.searchParams.set('pirsona_session', session.id);
  return url.href;
}

// Create widget session
app.post('/widget/session', requireApiKey, (req, res) => {
  const origin = req.get('origin') || '';
  const session = createSession({
    apiKeyId: req.apiKeyId,
    origin,
    returnUrl: sameOriginUrl(req.body?.returnUrl, origin),
    webOnly: req.body?.appClipRedirect === false,
  });

  console.log(`[widget] Created session ${session.id} (map size: ${sessions.size})`);

  res.set('Access-Control-Allow-Origin', origin || '*');
  res.json({ sessionId: session.id });
});

// Get widget session config.
app.get('/widget/:id/config', (req, res) => {
  const session = sessions.get(req.params.id);
  if (!session) {
    return res.status(404).json({ error: 'Session not found' });
  }
  if (Date.now() > session.expiresAt) {
    sessions.delete(req.params.id);
    return res.status(410).json({ error: 'Session expired' });
  }
  res.json({
    origin: session.origin,
    status: session.status,
    kind: session.kind,
    proof: session.proof,
    returnUrl: returnUrlWithSession(session),
    appClip: null,
    mobileWebPage: Boolean(session.webOnly),
    pir: PIR_URL ? { url: PIR_URL, height: merkle.TREE_DEPTH } : null,
    treeDepth: merkle.TREE_DEPTH,
    // This server's origin, for a widget served from another host.
    apiOrigin: getWidgetRPConfig(req).origin,
  });
});

// Poll a session: { status, proof }.
app.get('/widget/:id/status', (req, res) => {
  const origin = getLiveSession(req.params.id)?.origin;
  if (origin) res.set('Access-Control-Allow-Origin', origin);
  res.json(sessionStatusBody(req.params.id));
});

function parseSubmittedP256(body) {
  let x, y;
  if (body.x && body.y) {
    x = Buffer.from(isoBase64URL.toBuffer(body.x));
    y = Buffer.from(isoBase64URL.toBuffer(body.y));
  } else if (body.publicKey) {
    const pk = Buffer.from(String(body.publicKey).replace(/-/g, '+').replace(/_/g, '/'), 'base64');
    if (pk.length === 65 && pk[0] === 0x04) {
      x = pk.subarray(1, 33);
      y = pk.subarray(33, 65);
    }
  }
  if (!x || !y || x.length !== 32 || y.length !== 32) return null;
  return { x, y };
}

// Encode a P-256 (x, y) as a COSE EC2 key + derive a canonical credential id (base64url of SHA256 of
// the uncompressed point). The COSE bytes are byte-compatible with decodeCredentialPublicKey /
// buildCredentialMerkleTree / the ZK circuit, exactly like a WebAuthn credential.
function p256ToCredential(x, y) {
  const cosePubKey = Buffer.from(isoCBOR.encode(new Map([
    [cose.COSEKEYS.kty, cose.COSEKTY.EC2],
    [cose.COSEKEYS.alg, cose.COSEALG.ES256],
    [cose.COSEKEYS.crv, cose.COSECRV.P256],
    [cose.COSEKEYS.x, x],
    [cose.COSEKEYS.y, y],
  ])));
  const point = Buffer.concat([Buffer.from([0x04]), x, y]);
  const credentialId = isoBase64URL.fromBuffer(crypto.createHash('sha256').update(point).digest());
  return { cosePubKey, credentialId, point };
}

// --- Unattested registration, for the benchmark's software key ---
// With ALLOW_UNATTESTED_REGISTRATION=1, /widget/:id/register/dev stores a P-256 public key without
// an attestation, so the benchmark can enroll its software key (widget/src/auth/mock-passkey.ts).
// The key is stored like any other credential and joins the Merkle tree. 404 when disabled.
const ALLOW_UNATTESTED_REGISTRATION = process.env.ALLOW_UNATTESTED_REGISTRATION === '1';
app.post('/widget/:id/register/dev', async (req, res) => {
  if (!ALLOW_UNATTESTED_REGISTRATION) {
    return res.status(404).json({ error: 'Not found' });
  }
  try {
    const session = getLiveSession(req.params.id);
    if (!session) {
      return res.status(400).json({ error: 'Session expired' });
    }

    // Accepts { publicKey } (base64 X9.63) or { x, y } (base64url).
    const submitted = parseSubmittedP256(req.body);
    if (!submitted) {
      return res.status(400).json({ error: 'Provide { x, y } (base64url) or { publicKey } (base64 X9.63 point)' });
    }
    const cred = p256ToCredential(submitted.x, submitted.y);
    const credentialId = req.body.credentialId || cred.credentialId;

    const { leafIndex } = await db.saveCredential(credentialId, isoBase64URL.toBuffer(credentialId), cred.cosePubKey, 0);
    pirSync.enqueueUpsert({ leafIndex, credentialId, x: isoBase64URL.fromBuffer(submitted.x), y: isoBase64URL.fromBuffer(submitted.y) });
    console.warn(`[pirsona] ⚠️  DEV registered UNATTESTED credential ${credentialId}`);

    const proof = await markAuthenticated(session, 'register/dev');
    res.json({ verified: true, dev: true, credentialId, proof });
  } catch (error) {
    console.error('Dev registration error:', error.message);
    res.status(500).json({ error: error.message });
  }
});

// Registration with a real authenticator: a passkey on the device (platform) or a security key
// (cross-platform, ?attachment=cross-platform on register/start). The server asks for a direct
// attestation. An authenticator that gives none (format "none", which is what synced passkeys such
// as iCloud Keychain send) cannot be told apart from a software key: it is refused with code
// no_attestation, unless this is a benchmark deployment (ALLOW_UNATTESTED_REGISTRATION=1), which
// stores it and answers attested: false so the page can say so.
app.post('/widget/:id/register/start', async (req, res) => {
  try {
    const session = getLiveSession(req.params.id);
    if (!session) return res.status(400).json({ error: 'Session expired' });
    const { rpID, rpName } = getWidgetRPConfig(req);
    const attachment = ['platform', 'cross-platform'].includes(req.query.attachment) ? req.query.attachment : undefined;
    const options = await generateRegistrationOptions({
      rpName, rpID,
      userName: `pirsona-${crypto.randomBytes(6).toString('hex')}`,
      userDisplayName: 'Pirsona',
      attestationType: 'direct',
      // The circuit proves a P-256 signature (ES256), and the check finds the key without an
      // allow list, so it must be discoverable and verify the user.
      supportedAlgorithmIDs: [-7],
      authenticatorSelection: { residentKey: 'required', userVerification: 'required', ...(attachment ? { authenticatorAttachment: attachment } : {}) },
    });
    session.currentChallenge = options.challenge;
    res.json(options);
  } catch (error) {
    console.error('Registration start error:', error);
    res.status(500).json({ error: error.message });
  }
});

app.post('/widget/:id/register/complete', async (req, res) => {
  try {
    const session = getLiveSession(req.params.id);
    if (!session) return res.status(400).json({ error: 'Session expired' });
    if (!session.currentChallenge) return res.status(400).json({ error: 'No registration started' });
    const { rpID, origin } = getWidgetRPConfig(req);
    const verification = await verifyRegistrationResponse({
      response: req.body,
      expectedChallenge: session.currentChallenge,
      expectedOrigin: origin,
      expectedRPID: rpID,
      requireUserVerification: true,
    });
    session.currentChallenge = null;
    if (!verification.verified || !verification.registrationInfo) return res.status(400).json({ error: 'Registration could not be verified' });
    const info = verification.registrationInfo;
    const attested = info.fmt !== 'none';
    if (!attested && !ALLOW_UNATTESTED_REGISTRATION) {
      return res.status(403).json({ error: 'This authenticator gave no attestation', code: 'no_attestation' });
    }
    const coords = credentialP256Coords(Buffer.from(info.credentialPublicKey));
    if (!coords) return res.status(400).json({ error: 'Only P-256 (ES256) keys are supported' });
    const credentialId = isoBase64URL.fromBuffer(info.credentialID);
    const { leafIndex } = await db.saveCredential(credentialId, Buffer.from(info.credentialID), Buffer.from(info.credentialPublicKey), info.counter);
    pushCredentialToPir(leafIndex, credentialId, Buffer.from(info.credentialPublicKey));
    console.log(`[pirsona] registered ${attested ? `attested (${info.fmt})` : 'UNATTESTED'} credential ${credentialId} (aaguid ${info.aaguid})`);
    const proof = await markAuthenticated(session, 'register/complete');
    res.json({ verified: true, credentialId, attested, fmt: info.fmt, aaguid: info.aaguid, proof });
  } catch (error) {
    console.error('Registration error:', error.message);
    res.status(400).json({ error: error.message });
  }
});

// Widget verification: Start — discoverable credential
app.post('/widget/:id/verify/start', async (req, res) => {
  try {
    const session = getLiveSession(req.params.id);
    if (!session) {
      return res.status(400).json({ error: 'Session expired' });
    }

    const { rpID } = getWidgetRPConfig(req);

    const options = await generateAuthenticationOptions({
      rpID,
      allowCredentials: [],
      userVerification: 'required',
    });

    session.currentChallenge = options.challenge;
    res.json(options);
  } catch (error) {
    console.error('Widget verify start error:', error);
    res.status(500).json({ error: error.message });
  }
});

async function verifyInclusionProof({ proofType = 'zk-webauthn-v2', proof, publicInputs, expectedChallenge, clientProofTimeMs, sessionId = null, circuitVersion = VEGA_CIRCUIT_VERSION }) {
  if (!expectedChallenge) return { ok: false, status: 400, error: 'No challenge issued' };
  if (!proof) return { ok: false, status: 400, error: 'Missing proof' };
  if (circuitVersion === null) return { ok: false, status: 400, error: 'Unsupported x-pirsona-circuit version' };
  // One row per verification attempt: the verifier's own time, the proof size and the prover's
  // self-reported time, so client and server halves of the same proof can be joined by session.
  const recordVerify = (verifyMs, ok, error) => metrics.record({
    sessionId, source: 'server', flow: 'verify', event: 'proof_verified', ok, durationMs: verifyMs,
    bytesUp: proof.length, meta: { proofType, circuitVersion, clientProofTimeMs: clientProofTimeMs ?? null, error: error || null },
  });

  const split = proofType === 'zk-webauthn-split';
  if (split !== (circuitVersion === VEGA_SPLIT_CIRCUIT_VERSION)) return { ok: false, status: 400, error: 'proofType does not match x-pirsona-circuit' };
  if (proofType === 'zk-webauthn-v2' || split) {
    const roots = await acceptableRoots();
    let expected;
    try {
      expected = vega.expectedPublicValues(expectedChallenge, roots[0]);
    } catch (e) {
      return { ok: false, status: 400, error: 'Invalid challenge' };
    }
    const verifyStart = Date.now();
    let publicValues;
    try {
      // A split proof is "<signature half>.<accumulator half>", each base64.
      const [first, second] = split ? proof.split('.') : [proof, null];
      if (split && !second) throw new Error('split proof needs two halves');
      publicValues = await vegaVerify(new Uint8Array(Buffer.from(first, 'base64')), circuitVersion,
        second ? new Uint8Array(Buffer.from(second, 'base64')) : null);
    } catch (e) {
      console.log(`[pirsona] Vega v${circuitVersion} proof rejected in ${Date.now() - verifyStart}ms: ${e.message}`);
      recordVerify(Date.now() - verifyStart, false, 'invalid');
      return { ok: false, status: 400, error: 'ZK proof verification failed' };
    }
    const verifyMs = Date.now() - verifyStart;
    console.log(`[pirsona] Vega v${circuitVersion} proof verified in ${verifyMs}ms (client proof generation: ${clientProofTimeMs || '?'}ms)`);
    if (publicValues[0] !== expected[0] || publicValues[1] !== expected[1]) {
      recordVerify(verifyMs, false, 'challenge');
      return { ok: false, status: 400, error: 'Challenge mismatch' };
    }
    const rootOk = roots.some((root, i) => publicValues[2] === (i === 0 ? expected[2] : vega.expectedPublicValues(expectedChallenge, root)[2]));
    if (!rootOk) {
      recordVerify(verifyMs, false, 'root');
      return { ok: false, status: 400, error: 'Merkle root mismatch' };
    }
    recordVerify(verifyMs, true);
    return { ok: true, verifyMs };
  }

  return { ok: false, status: 400, error: 'Unknown proofType' };
}

// Widget verification (WebAuthn ZK path): submit a ZK inclusion proof. A valid proof means the user
// holds a private key that produced a valid WebAuthn signature over the issued challenge.
app.post('/widget/:id/verify/proof', async (req, res) => {
  try {
    const session = getLiveSession(req.params.id);
    if (!session) {
      return res.status(400).json({ error: 'Session expired' });
    }
    const { proofType, proof, publicInputs, clientProofTimeMs } = req.body;
    const circuitVersion = parseCircuitVersion(req.get('x-pirsona-circuit'));
    const handlerStart = performance.now();
    const result = await verifyInclusionProof({ proofType, proof, publicInputs, expectedChallenge: session.currentChallenge, clientProofTimeMs, sessionId: session.id, circuitVersion });
    if (!result.ok) return res.status(result.status).json({ error: result.error });
    // The server's share of the submission (the benchmark splits it from the time on the link).
    res.set('Server-Timing', `verify;dur=${result.verifyMs}, total;dur=${(performance.now() - handlerStart).toFixed(1)}`);

    res.json({ verified: true, proof: await markAuthenticated(session, 'verify/proof') });
  } catch (error) {
    console.error('Widget ZK proof verification error:', error);
    res.status(500).json({ error: error.message });
  }
});

function credentialP256Coords(publicKey) {
  let pubKey;
  try {
    pubKey = decodeCredentialPublicKey(publicKey);
  } catch (e) {
    return null;
  }
  const x = pubKey.get(cose.COSEKEYS.x);
  const y = pubKey.get(cose.COSEKEYS.y);
  if (!x || !y || x.length !== 32 || y.length !== 32) return null;
  return { x, y };
}

// Build the Poseidon Merkle tree (P-256 field, see merkle.js) from all stored credentials, each at
// its stable leaf_index (db.js). Returns the tree, the leaf commitments and public keys index-aligned
// with the tree (`leaves[i]`, `keys[i] = { id, x, y }` with x/y raw bytes or null for non-P-256 keys;
// `null` in `keys` marks a hole left by a deleted credential), and a map from credential ID to leaf
// index. Hashing is ~40µs per node, so the result is cached until a credential, its index or its key
// changes.
let merkleCache = null;
// Roots that were current recently, root → time they were replaced. A client that fetched its path
// from the PIR service (or the /v1/pubkeys directory) just before a registration or deletion proves
// against the previous root; verifyInclusionProof accepts those for ROOT_WINDOW_MS.
const ROOT_WINDOW_MS = Number(process.env.ROOT_WINDOW_MS) || 10 * 60 * 1000;
const recentRoots = new Map();
async function buildCredentialMerkleTree() {
  const allCreds = await db.getAllCredentials();
  const fp = crypto.createHash('sha256');
  for (const c of allCreds) fp.update(`${c.id}:${c.leaf_index}:${crypto.createHash('sha256').update(c.public_key).digest('hex')}\n`);
  const fingerprint = fp.digest('hex');
  if (merkleCache && merkleCache.fingerprint === fingerprint) return merkleCache;

  const buildStart = Date.now();
  const size = allCreds.length ? allCreds[allCreds.length - 1].leaf_index + 1 : 0;
  const leaves = new Array(size).fill(merkle.EMPTY_LEAF);
  const keys = new Array(size).fill(null);
  const idToIndex = new Map();
  const entries = [];
  for (const c of allCreds) {
    const i = c.leaf_index;
    const coords = credentialP256Coords(c.public_key);
    if (coords) {
      leaves[i] = await merkle.computeKeyCommitment(coords.x, coords.y);
      entries.push([i, leaves[i]]);
    }
    keys[i] = { id: c.id, x: coords ? coords.x : null, y: coords ? coords.y : null };
    idToIndex.set(c.id, i);
  }
  const tree = await merkle.buildMerkleTree(entries);
  if (merkleCache && merkleCache.tree.root !== tree.root) {
    const now = Date.now();
    recentRoots.set(merkleCache.tree.root, now);
    for (const [root, replacedAt] of recentRoots) if (now - replacedAt > ROOT_WINDOW_MS) recentRoots.delete(root);
  }
  merkleCache = { fingerprint, tree, leaves, keys, idToIndex, directory: null };
  metrics.record({ source: 'server', flow: 'registry', event: 'merkle_build', durationMs: Date.now() - buildStart, meta: { credentials: idToIndex.size, leaves: size } });
  return merkleCache;
}

// The current root first, then every root replaced less than ROOT_WINDOW_MS ago. Note that a
// credential deleted within the window can still prove against the root it was part of.
async function acceptableRoots() {
  const { tree } = await buildCredentialMerkleTree();
  const now = Date.now();
  const roots = [tree.root];
  // The PIR service's synthetic fill (benchmarks at large heights): clients get paths in the filled
  // tree, so its root is the one their proofs carry.
  const sync = pirSync.status();
  if (sync.synthetic && sync.serviceRoot && !roots.includes(sync.serviceRoot)) roots.unshift(sync.serviceRoot);
  for (const [root, replacedAt] of recentRoots) {
    if (now - replacedAt <= ROOT_WINDOW_MS && root !== tree.root) roots.push(root);
  }
  return roots;
}

// Queue a stored credential for the PIR service (no-op unless pir-sync is enabled).
function pushCredentialToPir(leafIndex, credentialId, publicKey) {
  const coords = credentialP256Coords(publicKey);
  pirSync.enqueueUpsert({
    leafIndex,
    credentialId,
    x: coords ? isoBase64URL.fromBuffer(coords.x) : null,
    y: coords ? isoBase64URL.fromBuffer(coords.y) : null,
  });
}

// Current Merkle root of all registered credentials.
app.get('/v1/merkle-root', async (req, res) => {
  try {
    const { tree, leaves, idToIndex } = await buildCredentialMerkleTree();
    res.json({ root: tree.root, leafCount: leaves.length, credentialCount: idToIndex.size });
  } catch (error) {
    console.error('Merkle root error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});
// Public key lookup by credential ID.
// Returns raw P-256 x/y coordinates, Poseidon commitment, and Merkle inclusion proof.
// This tells the server which credential is asked about, so no presence check uses it: the
// benchmark page asks whether its software key is registered, and the tests use it as a reference.
app.get('/v1/pubkey/:credentialId', async (req, res) => {
  try {
    const storedCred = await db.getCredential(req.params.credentialId);
    if (!storedCred) {
      return res.status(404).json({ error: 'Credential not found' });
    }

    const coords = credentialP256Coords(storedCred.credentialPublicKey);
    if (!coords) {
      return res.status(400).json({ error: 'Not a P-256 key' });
    }
    const { x, y } = coords;

    const { tree, leaves, idToIndex } = await buildCredentialMerkleTree();
    const leafIndex = idToIndex.get(req.params.credentialId); // the credential's leaf_index
    if (leafIndex === undefined) {
      return res.status(404).json({ error: 'Credential not found' });
    }
    const proof = merkle.getMerkleProof(tree, leafIndex);

    res.json({
      x: isoBase64URL.fromBuffer(x),
      y: isoBase64URL.fromBuffer(y),
      commitment: leaves[leafIndex],
      merkle: {
        root: proof.root,
        index: leafIndex,
        depth: merkle.TREE_DEPTH,
        pathElements: proof.pathElements,
        pathIndices: proof.pathIndices,
        leafCount: leaves.length,
      },
    });
  } catch (error) {
    console.error('Pubkey lookup error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});

// Public key directory: every registered (credentialId, x, y) plus the populated nodes of every
// Merkle level. The client finds its own credential and reads its inclusion path locally, so the
// server never learns which key is about to prove (a stand-in for PIR; downloading everything is
// cheaper than PIR up to ~2^16 keys). No hashing is needed client-side: the path element at level
// i is levels[i][(index >> i) ^ 1], or zeros[i] where that node is unpopulated.
//   { root, depth, leafCount, zeros: [depth+1 hex],
//     keys: [[credentialId, x, y], ...]   // keys[i] is leaf i; x/y base64url, null for non-P-256
//                                        // keys; the entry is null where a deleted credential was
//     levels: [[hex, ...] × depth] }      // levels[0] = leaf commitments; index-aligned from 0, null
//                                        // where a node is unpopulated (read it as zeros[i])
app.get('/v1/pubkeys', async (req, res) => {
  try {
    const cache = await buildCredentialMerkleTree();
    if (!cache.directory) {
      const { tree, keys } = cache;
      const levels = [];
      for (let i = 0; i < merkle.TREE_DEPTH; i++) {
        const length = keys.length ? ((keys.length - 1) >> i) + 1 : 0;
        levels.push(Array.from({ length }, (_, j) => tree.levels[i].get(j) ?? null));
      }
      cache.directory = JSON.stringify({
        root: tree.root,
        depth: merkle.TREE_DEPTH,
        leafCount: keys.length,
        zeros: await merkle.getZeroHashes(),
        keys: keys.map(k => k && [k.id, k.x && isoBase64URL.fromBuffer(k.x), k.y && isoBase64URL.fromBuffer(k.y)]),
        levels,
      });
    }
    res.set('Cache-Control', 'no-cache');
    res.type('json').send(cache.directory);
  } catch (error) {
    console.error('Pubkey directory error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});

// Where clients fetch their key and Merkle path privately (see pir/ and pir-sync.js). 404 when no
// PIR service is configured, so clients fall back to /v1/pubkeys.
app.get('/v1/pir', (req, res) => {
  if (!PIR_URL) return res.status(404).json({ error: 'PIR not configured' });
  res.set('Cache-Control', 'no-cache');
  res.json({ url: PIR_URL, height: merkle.TREE_DEPTH, sync: pirSync.status() });
});


// --- Credential deletion ---
// Only the holder of the private key can delete its credential: it signs a one-time challenge
// with that key, in the same assertion format as authentication
// (ECDSA P-256 over authData || SHA256(clientData), clientData = {"type":"webauthn.get","challenge":"<challenge>"}).
// Deleting changes the credential set, so the Merkle tree rebuilds on the next request.
// Delete challenges are separate from widget-session challenges, so a signature from one flow can't
// be replayed in the other.
const DELETE_CHALLENGE_TTL_MS = 5 * 60 * 1000;
const DELETE_CHALLENGE_MAX = 10000;
const deleteChallenges = new Map(); // challenge → { credentialId, expiresAt }

setInterval(() => {
  const now = Date.now();
  for (const [challenge, entry] of deleteChallenges) {
    if (now > entry.expiresAt) deleteChallenges.delete(challenge);
  }
}, 2 * 60 * 1000);

app.post('/v1/credentials/:credentialId/delete/start', async (req, res) => {
  try {
    const storedCred = await db.getCredential(req.params.credentialId);
    if (!storedCred) return res.status(404).json({ error: 'Credential not found' });
    if (deleteChallenges.size >= DELETE_CHALLENGE_MAX) return res.status(503).json({ error: 'Try again later' });

    const challenge = crypto.randomBytes(32).toString('base64url');
    deleteChallenges.set(challenge, { credentialId: req.params.credentialId, expiresAt: Date.now() + DELETE_CHALLENGE_TTL_MS });
    res.json({ challenge });
  } catch (error) {
    console.error('Credential delete start error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});

// Body: { challenge, authenticatorData, clientData, signature } — the byte fields base64url.
app.post('/v1/credentials/:credentialId/delete', async (req, res) => {
  try {
    const { credentialId } = req.params;
    const { challenge, authenticatorData, clientData, signature } = req.body;
    if (!challenge || !authenticatorData || !clientData || !signature) {
      return res.status(400).json({ error: 'Missing challenge, authenticatorData, clientData or signature' });
    }

    const entry = deleteChallenges.get(challenge);
    deleteChallenges.delete(challenge);
    if (!entry || entry.credentialId !== credentialId || Date.now() > entry.expiresAt) {
      return res.status(400).json({ error: 'Challenge expired or unknown' });
    }

    const clientDataBytes = Buffer.from(isoBase64URL.toBuffer(clientData));
    let signedChallenge;
    try {
      signedChallenge = JSON.parse(clientDataBytes.toString('utf8')).challenge;
    } catch (e) {
      return res.status(400).json({ error: 'Invalid clientData' });
    }
    if (signedChallenge !== challenge) return res.status(400).json({ error: 'Challenge mismatch' });

    const storedCred = await db.getCredential(credentialId);
    if (!storedCred) return res.status(404).json({ error: 'Credential not found' });
    const coords = credentialP256Coords(storedCred.credentialPublicKey);
    if (!coords) return res.status(400).json({ error: 'Not a P-256 key' });
    const { x, y } = coords;

    const key = crypto.createPublicKey({
      key: { kty: 'EC', crv: 'P-256', x: isoBase64URL.fromBuffer(x), y: isoBase64URL.fromBuffer(y) },
      format: 'jwk',
    });
    const signedData = Buffer.concat([
      Buffer.from(isoBase64URL.toBuffer(authenticatorData)),
      crypto.createHash('sha256').update(clientDataBytes).digest(),
    ]);
    const valid = crypto.verify('sha256', signedData, key, Buffer.from(isoBase64URL.toBuffer(signature)));
    if (!valid) return res.status(400).json({ error: 'Signature verification failed' });

    const leafIndex = await db.deleteCredential(credentialId);
    if (leafIndex !== null) pirSync.enqueueDelete(leafIndex);
    console.log(`[pirsona] deleted credential ${credentialId} (leaf ${leafIndex})`);
    res.json({ deleted: true });
  } catch (error) {
    console.error('Credential delete error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});

// Widget done — UI acknowledgement: the page that finished the ceremony has shown its success state.
// Pollers already advance on 'authenticated', so this is optional; native clients need not call it.
app.post('/widget/:id/done', (req, res) => {
  const session = getLiveSession(req.params.id);
  if (!session) {
    return res.status(400).json({ error: 'Session expired' });
  }
  if (session.status !== 'authenticated') {
    return res.status(400).json({ error: 'Session not authenticated' });
  }
  session.status = 'completed';
  metrics.record({ sessionId: session.id, source: 'server', flow: 'session', event: 'session_completed', durationMs: Date.now() - session.createdAt, meta: { kind: session.kind } });
  res.json({ ok: true });
});

// --- Latency metrics ---
// Clients post their timings for a session here (metrics.js ingestHandler). The host-page SDK is on
// the integrator's origin, so the session's origin gets CORS; the body may be text/plain so a
// sendBeacon / keepalive fetch needs no preflight. Any session the server still remembers counts,
// expired or not: the flush often happens after the page's work is done.
function metricsCors(req, res, next) {
  const session = sessions.get(req.params.id);
  const origin = req.get('origin');
  if (session && origin && (origin === session.origin || origin === `${req.protocol}://${req.get('host')}`)) {
    res.set({
      'Access-Control-Allow-Origin': origin,
      'Access-Control-Allow-Methods': 'POST',
      'Access-Control-Allow-Headers': 'Content-Type',
      'Access-Control-Max-Age': '86400',
    });
  }
  if (req.method === 'OPTIONS') return res.status(204).end();
  next();
}
app.options('/widget/:id/metrics', metricsCors);
app.post('/widget/:id/metrics', metricsCors, express.text({ type: ['text/plain', 'application/octet-stream'], limit: '256kb' }),
  metrics.ingestHandler((id) => sessions.get(id)));

// Export, behind a shared token in the URL (METRICS_TOKEN; off when unset):
//   GET /metrics/<token>/summary.json     the aggregates it shows (?days=7)
//   GET /metrics/<token>/session.json     one session's steps in order (?id=<session id or prefix>)
//   GET /metrics/<token>/demo.json        the verified runs of a time window (?since=ISO&until=ISO)
//   GET /metrics/<token>/export.ndjson    every row, oldest first (?since=ISO&until=ISO&after=<id>&limit=N)
//   GET /metrics/<token>/export.csv       the same as CSV
const METRICS_TOKEN = process.env.METRICS_TOKEN || '';
if (!METRICS_TOKEN) console.warn('[metrics] METRICS_TOKEN not set — the metrics export is off.');
function requireMetricsToken(req, res, next) {
  const given = Buffer.from(req.params.token || '');
  const want = Buffer.from(METRICS_TOKEN);
  if (!METRICS_TOKEN || given.length !== want.length || !crypto.timingSafeEqual(given, want)) {
    return res.status(404).send('Not found');
  }
  next();
}
app.get('/metrics/:token/summary.json', requireMetricsToken, async (req, res) => {
  try {
    const days = Math.min(365, Math.max(1, Number(req.query.days) || 7));
    const since = new Date(Date.now() - days * 86400 * 1000).toISOString();
    const rows = [];
    for await (const r of metrics.exportRows({ since, limit: 200000 })) rows.push(r);
    res.set('Cache-Control', 'no-store');
    res.json({ windowDays: days, ...metrics.summarize(rows) });
  } catch (error) {
    console.error('Metrics summary error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});
// The verified runs that started in [since, until), first touch → verified.
app.get('/metrics/:token/demo.json', requireMetricsToken, async (req, res) => {
  try {
    const parse = (v) => (v && !Number.isNaN(Date.parse(v)) ? Date.parse(v) : null);
    const since = parse(req.query.since) ?? Date.now() - 86400 * 1000;
    const until = parse(req.query.until);
    if (until != null && until <= since) return res.status(400).json({ error: 'until must be after since' });
    // Ten minutes either side: a session is created before its start tap, and its last rows
    // (the widget's own batch) arrive after the proof.
    const margin = 10 * 60 * 1000;
    const rows = [];
    for await (const r of metrics.exportRows({
      since: new Date(since - margin).toISOString(), until: until == null ? null : new Date(until + margin).toISOString(), limit: 200000,
    })) rows.push(r);
    res.set('Cache-Control', 'no-store');
    res.json(metrics.demoRuns(rows, { since: new Date(since).toISOString(), until: until == null ? null : new Date(until).toISOString() }));
  } catch (error) {
    console.error('Metrics demo error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});
// One session's steps on a time axis (?id=<session id or unique prefix>), with its handoff sessions.
app.get('/metrics/:token/session.json', requireMetricsToken, async (req, res) => {
  try {
    const out = await metrics.sessionTimeline(String(req.query.id || '').trim());
    res.set('Cache-Control', 'no-store');
    if (out.error === 'bad_id') return res.status(400).json({ error: 'Give a session id (hex, at least 6 characters)' });
    if (out.error === 'not_found') return res.status(404).json({ error: 'No metrics for that session' });
    if (out.error === 'ambiguous') return res.status(409).json({ error: 'Several sessions start with that prefix', matches: out.matches });
    res.json(out);
  } catch (error) {
    console.error('Metrics session error:', error);
    res.status(500).json({ error: 'Internal error' });
  }
});
app.get('/metrics/:token/export.:format(ndjson|csv)', requireMetricsToken, async (req, res) => {
  try {
    const parseDate = (v) => (v && !Number.isNaN(Date.parse(v)) ? new Date(v).toISOString() : null);
    const opts = {
      since: parseDate(req.query.since),
      until: parseDate(req.query.until),
      afterId: Number(req.query.after) || 0,
      limit: Number(req.query.limit) || Infinity,
    };
    const csv = req.params.format === 'csv';
    res.set('Cache-Control', 'no-store');
    res.type(csv ? 'text/csv' : 'application/x-ndjson');
    if (csv) res.write(metrics.CSV_COLUMNS.join(',') + '\n');
    for await (const r of metrics.exportRows(opts)) {
      if (!res.write((csv ? metrics.csvLine(r) : JSON.stringify(r)) + '\n')) {
        await new Promise((resolve) => res.once('drain', resolve));
      }
    }
    res.end();
  } catch (error) {
    console.error('Metrics export error:', error);
    if (!res.headersSent) res.status(500).json({ error: 'Internal error' });
    else res.end();
  }
});

// Serve widget page with correct headers for iframe embedding
app.get('/widget', (req, res) => {
  res.set({
    'Permissions-Policy': 'publickey-credentials-get=(self), publickey-credentials-create=(self)',
    'Content-Security-Policy': "frame-ancestors *;",
  });
  res.sendFile('widget.html', { root: 'public' });
});

async function issueProofToken(apiKeyId) {
  const rawToken = crypto.randomBytes(32).toString('hex');
  const tokenHash = crypto.createHash('sha256').update(rawToken).digest('hex');
  const expiresAt = new Date(Date.now() + 60 * 60 * 1000).toISOString(); // 1 hour
  await db.storeProofToken(tokenHash, apiKeyId, expiresAt);
  return rawToken;
}

// A site key for the bench page: one fixed owner row and one key, allowed on any origin.
async function seedSiteKey() {
  const keyHash = crypto.createHash('sha256').update(DEMO_SITE_KEY).digest('hex');
  if (await db.getApiKeyByHash(keyHash)) return;
  if (!(await db.getUserById('bench'))) await db.createUser('bench', 'bench@localhost');
  await db.createApiKey('bench', 'bench', keyHash, DEMO_SITE_KEY.slice(0, 8), null, null, 'bench', '');
}

for (const signal of ['SIGTERM', 'SIGINT']) {
  process.once(signal, () => {
    metrics.flush().catch(() => {}).finally(() => process.exit(0));
  });
}

const PORT = process.env.PORT || 3000;
seedSiteKey().then(() => app.listen(PORT, () => {
  console.log(`Proof of Person server running on port ${PORT}`);
  // Start deriving the Vega verifier key in its worker so the first proof doesn't wait for it.
  getVegaWorker();
  // Bring the PIR service in line with the database (full snapshot if it is empty or disagrees),
  // then keep checking while idle. No-op unless PIR_INTERNAL_URL and PIR_ADMIN_TOKEN are set.
  pirSync.start({
    cachedRoot: () => (merkleCache ? merkleCache.tree.root : null),
    buildTree: async () => {
      const { tree, keys } = await buildCredentialMerkleTree();
      return { root: tree.root, keys };
    },
  });
}));
