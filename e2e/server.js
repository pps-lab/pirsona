// Presence-check server of the end-to-end measurements (benchmark page at /bench/e2e).
//
// What one presence check needs: sessions, the widget's registration and verify routes, the
// credential Merkle tree and its sync to the PIR service, and the Oblivious HTTP gateway.
const express = require('express');
const { generateAuthenticationOptions, generateRegistrationOptions, verifyRegistrationResponse } = require('@simplewebauthn/server');
const { decodeCredentialPublicKey, cose, isoBase64URL, isoCBOR } = require('@simplewebauthn/server/helpers');
const crypto = require('crypto');
const fs = require('fs');


// Vega verifier (native, vega/pkg/native, built by `npm run build:vega`). Setup is transparent and deterministic,
// so the verifier key is derived from the circuit at startup rather than loaded from a file. That and
// each verify are CPU-bound, so they run in a worker thread (vega-verifier-worker.js); the main thread
// only uses the wasm module for cheap calls (expectedPublicValues, and Poseidon in merkle.js).
//
// The client names its circuit in the `x-pirsona-circuit` header. The statement: clientDataJSON
// starts with {"type":"webauthn.get","challenge":"<challenge>", and the flags have UP and UV.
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
    if (msg.ready) return console.log(`[pirsona] Vega verifier (${msg.backend}, ${msg.threads} threads) keys derived: ${msg.circuits.map((c) => `v${c.circuit} ${c.ms}ms`).join(', ')}`);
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

// Oblivious HTTP gateway (ohttp.js): off unless configured. Before the parsers, so it reads raw bytes.
app.use(require('./ohttp').router({ port: process.env.PORT || 3000 }));

// The PIR service's public routes under this server's own origin (PIR_PROXY=1, with PIR_URL this
// server's address), as a deployment's reverse proxy would route them. A browser that calls the PIR
// service on another origin sends a CORS preflight before each of its three requests (binary
// uploads are not "simple" requests) and opens a second connection: a round trip each, which on a
// slow link made the direct path slower than the relay's single origin. Bodies are streamed, not
// buffered; the internal API (/internal/...) is not forwarded.
if (process.env.PIR_PROXY === '1' && process.env.PIR_INTERNAL_URL) {
  const http = require('http');
  const pirService = new URL(process.env.PIR_INTERNAL_URL);
  const agent = new http.Agent({ keepAlive: true });
  app.use('/v1/pir', (req, res, next) => {
    if (!/^\/(info|params|lookup|path)$/.test(req.path)) return next();
    const upstream = http.request({
      host: pirService.hostname, port: pirService.port, path: `/v1/pir${req.url}`, method: req.method, agent,
      headers: { ...req.headers, host: pirService.host },
    }, (answer) => {
      res.writeHead(answer.statusCode, answer.headers);
      answer.pipe(res);
    });
    upstream.on('error', () => (res.headersSent ? res.destroy() : res.status(502).json({ error: 'PIR service unreachable' })));
    req.pipe(upstream);
  });
}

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

// The bench pages' results from another device (bench-e2e.ts and bench-proofs.ts with ?report=1;
// scripts/bench.js and scripts/proofs.js --external poll for them). Only on a benchmark deployment, and before the 1 MB body limit.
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
// The Noir proofs in a browser (noir/, built by `npm run build:noir`; not part of `npm run build`).
if (require('fs').existsSync(require('path').join(__dirname, 'noir/dist/index.html'))) {
  app.use('/bench/noir', express.static('noir/dist'));
} else {
  app.get('/bench/noir', (req, res) => res.status(404).type('text/plain').send('The Noir prover page is not built: run `npm run build:noir` in e2e/ and restart.\n'));
}
// Public URL of the PIR service (pir/), from which clients fetch their own key and Merkle path
// privately. This server pushes credential changes to its internal API via pir-sync.js
// (PIR_INTERNAL_URL + PIR_ADMIN_TOKEN).
const PIR_URL = process.env.PIR_URL || '';
// End-to-end benchmark: N verifications in a row with a mock passkey (widget/src/bench-e2e.ts).
app.get(['/', '/bench/e2e', '/bench-e2e.html'], (req, res) => {
  res.sendFile('bench-e2e.html', { root: 'public' });
});
// The two workers the widget starts (prover and PIR client).
// Proving benchmark: the Vega proofs alone, per tree height (widget/src/bench-proofs.ts).
app.get(['/bench/proofs', '/bench-proofs.html'], (req, res) => {
  res.sendFile('bench-proofs.html', { root: 'public' });
});

app.get(['/pir-worker.js', '/vega-worker.js'], (req, res) => res.sendFile(req.path.slice(1), { root: 'public' }));

// The registered credentials (in memory, saved to credentials.json).
const db = require('./credentials');
const merkle = require('./merkle');
const pirSync = require('./pir-sync');

// --- Verification sessions (in-memory, 5-minute TTL) ---
// Minted by POST /widget/session; the widget iframe runs its check against it.
const SESSION_TTL_MS = 5 * 60 * 1000;
const sessions = new Map();

setInterval(() => {
  const now = Date.now();
  for (const [id, session] of sessions) {
    if (now > session.expiresAt) sessions.delete(id);
  }
}, 2 * 60 * 1000);

function createSession({ origin = '' }) {
  const id = crypto.randomBytes(16).toString('hex');
  const session = {
    id,
    status: 'pending',
    createdAt: Date.now(),
    expiresAt: Date.now() + SESSION_TTL_MS,
    origin,
    currentChallenge: null,
    proof: null,
  };
  sessions.set(id, session);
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
function markAuthenticated(session) {
  const expiresAt = Math.floor(Date.now() / 1000) + 3600;
  session.currentChallenge = null;
  session.status = 'authenticated';
  session.proof = { verified: true, expiresAt };
  session.expiresAt = Date.now() + SESSION_TTL_MS;
  return session.proof;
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

// --- Widget session endpoints (iframe-based cross-site auth) ---

// CORS preflight for widget session creation
app.options('/widget/session', (req, res) => {
  res.set({
    'Access-Control-Allow-Origin': req.get('origin') || '*',
    'Access-Control-Allow-Methods': 'POST',
    'Access-Control-Allow-Headers': 'Content-Type',
    'Access-Control-Max-Age': '86400',
  });
  res.status(204).end();
});

// Create widget session
app.post('/widget/session', (req, res) => {
  const origin = req.get('origin') || '';
  const session = createSession({ origin });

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
    proof: session.proof,
    pir: PIR_URL ? { url: PIR_URL, height: merkle.TREE_DEPTH } : null,
    treeDepth: merkle.TREE_DEPTH,
    // This server's origin, for a widget served from another host.
    apiOrigin: getWidgetRPConfig(req).origin,
  });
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

    const proof = markAuthenticated(session);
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
    const proof = markAuthenticated(session);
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

// A proof as [first, second] byte buffers (second null for a single proof).
// JSON bodies carry a split proof as "<signature half>.<accumulator half>", each base64.
function base64ProofHalves(proof, proofType) {
  const parts = proofType === 'zk-webauthn-split' ? String(proof).split('.') : [String(proof)];
  return [Buffer.from(parts[0] || '', 'base64'), parts[1] ? Buffer.from(parts[1], 'base64') : null];
}

// A binary body: the proof type follows from the circuit version.
function binaryProofBody(body, circuitVersion) {
  if (circuitVersion !== VEGA_SPLIT_CIRCUIT_VERSION) return { proofType: 'zk-webauthn-v2', proof: [body, null] };
  const n = body.length >= 4 ? body.readUInt32BE(0) : -1;
  if (n < 0 || 4 + n > body.length) return { proofType: 'zk-webauthn-split', proof: [null, null] };
  return { proofType: 'zk-webauthn-split', proof: [body.subarray(4, 4 + n), body.subarray(4 + n)] };
}

async function verifyInclusionProof({ proofType = 'zk-webauthn-v2', proof, expectedChallenge, clientProofTimeMs, circuitVersion = VEGA_CIRCUIT_VERSION }) {
  if (!expectedChallenge) return { ok: false, status: 400, error: 'No challenge issued' };
  if (!proof) return { ok: false, status: 400, error: 'Missing proof' };
  if (circuitVersion === null) return { ok: false, status: 400, error: 'Unsupported x-pirsona-circuit version' };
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
      const [first, second] = proof;
      if (!first?.length || split !== Boolean(second?.length)) throw new Error(split ? 'split proof needs two halves' : 'expected one proof');
      publicValues = await vegaVerify(new Uint8Array(first), circuitVersion, split ? new Uint8Array(second) : null);
    } catch (e) {
      console.log(`[pirsona] Vega v${circuitVersion} proof rejected in ${Date.now() - verifyStart}ms: ${e.message}`);
      return { ok: false, status: 400, error: 'ZK proof verification failed' };
    }
    const verifyMs = Date.now() - verifyStart;
    console.log(`[pirsona] Vega v${circuitVersion} proof verified in ${verifyMs}ms${clientProofTimeMs ? ` (client proof generation: ${clientProofTimeMs}ms)` : ''}`);
    if (publicValues[0] !== expected[0] || publicValues[1] !== expected[1]) {
      return { ok: false, status: 400, error: 'Challenge mismatch' };
    }
    const rootOk = roots.some((root, i) => publicValues[2] === (i === 0 ? expected[2] : vega.expectedPublicValues(expectedChallenge, root)[2]));
    if (!rootOk) {
      return { ok: false, status: 400, error: 'Merkle root mismatch' };
    }
    return { ok: true, verifyMs };
  }

  return { ok: false, status: 400, error: 'Unknown proofType' };
}

// Widget verification (WebAuthn ZK path): submit a ZK inclusion proof. A valid proof means the user
// holds a private key that produced a valid WebAuthn signature over the issued challenge.
// The body is either the proof bytes themselves (application/octet-stream; the circuit header says
// which proof: for the split one a 4-byte big-endian length of the signature half, that half, then the
// accumulator half) or, from older clients and the tests, JSON with the proofs in base64.
const PROOF_BODY_LIMIT = '1mb';
app.post('/widget/:id/verify/proof', express.raw({ type: 'application/octet-stream', limit: PROOF_BODY_LIMIT }), async (req, res) => {
  try {
    const session = getLiveSession(req.params.id);
    if (!session) {
      return res.status(400).json({ error: 'Session expired' });
    }
    const circuitVersion = parseCircuitVersion(req.get('x-pirsona-circuit'));
    const { proofType, proof, clientProofTimeMs } = Buffer.isBuffer(req.body)
      ? binaryProofBody(req.body, circuitVersion)
      : { ...req.body, proof: req.body.proof && base64ProofHalves(req.body.proof, req.body.proofType) };
    const handlerStart = performance.now();
    const result = await verifyInclusionProof({ proofType, proof, expectedChallenge: session.currentChallenge, clientProofTimeMs, circuitVersion });
    if (!result.ok) return res.status(result.status).json({ error: result.error });
    // The server's share of the submission (the benchmark splits it from the time on the link).
    res.set('Server-Timing', `verify;dur=${result.verifyMs}, total;dur=${(performance.now() - handlerStart).toFixed(1)}`);

    res.json({ verified: true, proof: markAuthenticated(session) });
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
// its stable leaf index (credentials.js). Returns the tree, the leaf commitments and public keys index-aligned
// with the tree (`leaves[i]`, `keys[i] = { id, x, y }` with x/y raw bytes or null for non-P-256 keys;
// `null` in `keys` marks a hole left by a deleted credential), and a map from credential ID to leaf
// index. Hashing is ~40µs per node, so the result is cached until a credential, its index or its key
// changes.
let merkleCache = null;
// Roots that were current recently, root → time they were replaced. A client that fetched its path
// from the PIR service just before a registration or deletion proves
// against the previous root; verifyInclusionProof accepts those for ROOT_WINDOW_MS.
const ROOT_WINDOW_MS = Number(process.env.ROOT_WINDOW_MS) || 10 * 60 * 1000;
const recentRoots = new Map();
async function buildCredentialMerkleTree() {
  const allCreds = await db.getAllCredentials();
  const fp = crypto.createHash('sha256');
  for (const c of allCreds) fp.update(`${c.id}:${c.leaf_index}:${crypto.createHash('sha256').update(c.public_key).digest('hex')}\n`);
  const fingerprint = fp.digest('hex');
  if (merkleCache && merkleCache.fingerprint === fingerprint) return merkleCache;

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
  merkleCache = { fingerprint, tree, leaves, keys, idToIndex };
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

// Where clients fetch their key and Merkle path privately (see pir/ and pir-sync.js), and how far
// the sync to the PIR service is.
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

// Widget done: the page that finished the check has shown its success state.
app.post('/widget/:id/done', (req, res) => {
  const session = getLiveSession(req.params.id);
  if (!session) {
    return res.status(400).json({ error: 'Session expired' });
  }
  if (session.status !== 'authenticated') {
    return res.status(400).json({ error: 'Session not authenticated' });
  }
  session.status = 'completed';
  res.json({ ok: true });
});

// Serve widget page with correct headers for iframe embedding
app.get('/widget', (req, res) => {
  res.set({
    'Permissions-Policy': 'publickey-credentials-get=(self), publickey-credentials-create=(self)',
    'Content-Security-Policy': "frame-ancestors *;",
  });
  res.sendFile('widget.html', { root: 'public' });
});

const PORT = process.env.PORT || 3000;
const server = app.listen(PORT, () => {
  console.log(`Pirsona server running on port ${PORT}`);
  // Start deriving the Vega verifier key in its worker so the first proof doesn't wait for it.
  getVegaWorker();
  // Bring the PIR service in line with the credential set (full snapshot if it is empty or disagrees),
  // then keep checking while idle. No-op unless PIR_INTERNAL_URL and PIR_ADMIN_TOKEN are set.
  pirSync.start({
    cachedRoot: () => (merkleCache ? merkleCache.tree.root : null),
    buildTree: async () => {
      const { tree, keys } = await buildCredentialMerkleTree();
      return { root: tree.root, keys };
    },
  });
});
// Node closes an idle connection after 5 s by default; a presence check has longer gaps than that
// between two requests to this server (the PIR rounds, proving), and every reconnect costs the
// client a handshake. Keep connections as long as a reverse proxy or load balancer would.
server.keepAliveTimeout = 65_000;
server.headersTimeout = 66_000;

