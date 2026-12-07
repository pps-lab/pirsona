// Oblivious HTTP gateway (RFC 9458). Clients encrypt each API request to this gateway's key and send it
// through an independent relay: the relay sees the client's IP but only ciphertext, and this server sees
// the request but only the relay's address. Requests are decrypted here and replayed over loopback into
// the existing Express routes, so handlers don't know OHTTP exists.
//
// Off unless both OHTTP_SEED and OHTTP_RELAY_SECRET are set: the routes below then don't exist.
//   OHTTP_SEED          32 bytes of hex; the gateway's P-256 key pair is derived from it.
//   OHTTP_RELAY_SECRET  value of the X-Relay-Secret header the relay adds, so only our relay gets in.
//   OHTTP_RELAY_URL     where clients send requests, e.g. http://localhost:3101
//
// Suite: DHKEM(P-256, HKDF-SHA256), HKDF-SHA256, AES-128-GCM. P-256 is in every browser's WebCrypto,
// where X25519 needs Chrome 133, Firefox 130 or Safari 17.
const crypto = require('crypto');
const http = require('http');
const express = require('express');

const { subtle } = crypto.webcrypto;

const KEY_ID = 1;
const KEM_ID = 0x0010;
const KDF_ID = 0x0001;
const AEAD_ID = 0x0001;
const HEADER_LENGTH = 7; // key id (1), KEM (2), KDF (2), AEAD (2)
const ENC_LENGTH = 65; // uncompressed P-256 point
const RESPONSE_NONCE_LENGTH = 16; // max(Nn, Nk) for AES-128-GCM
// PIR uploads about 7 MB of public parameters (ahead of round 1, or with it); a retry re-sends them.
const MAX_REQUEST_BYTES = 12 * 1024 * 1024;

// The only routes reachable through the relay. Everything else (dashboard, auth, /v1/verify) stays out,
// so the gateway can't be used to reach anything a widget or the app has no business calling.
const SESSION_ID = '[0-9a-f]{32}';
const CREDENTIAL_ID = '[A-Za-z0-9_-]+';
const ALLOWED_ROUTES = {
  GET: new RegExp(`^/(widget/${SESSION_ID}/(config|status|mobile-status)|v1/(pubkeys|merkle-root|pir))$`),
  POST: new RegExp(`^/(widget/session|widget/${SESSION_ID}/(register/(start|complete|appattest/start|appattest/complete)|verify/(start|proof|appattest/proof)|done|mobile-session|metrics)|v1/credentials/${CREDENTIAL_ID}/delete(/start)?)$`),
};

// Served by the PIR service, not this app. Going through the relay keeps the visitor's IP from it too.
const PIR_ROUTES = /^\/v1\/pir\/(params|lookup|path)$/;

// Inner headers passed to the handlers. Notably not cookies, forwarding headers or Host.
// x-pirsona-circuit names the Vega circuit a proof was made for (server.js parseCircuitVersion).
const FORWARDED_REQUEST_HEADERS = ['accept', 'content-type', 'x-api-key', 'x-pirsona-circuit'];
const FORWARDED_RESPONSE_HEADERS = ['content-type', 'cache-control', 'server-timing'];

const utf8 = (s) => new TextEncoder().encode(s);

function concat(...parts) {
  return Buffer.concat(parts.map((p) => Buffer.from(p)));
}

// A standalone ArrayBuffer for a view, since Buffers can share a pooled one.
function toArrayBuffer(bytes) {
  return Uint8Array.from(bytes).buffer;
}

function equalSecrets(a, b) {
  const hash = (s) => crypto.createHash('sha256').update(String(s)).digest();
  return crypto.timingSafeEqual(hash(a), hash(b));
}

async function loadLibraries() {
  const [{ CipherSuite, DhkemP256HkdfSha256, HkdfSha256, Aes128Gcm }, { BHttpDecoder, BHttpEncoder }] = await Promise.all([
    import('@hpke/core'),
    import('bhttp-js'),
  ]);
  return {
    suite: new CipherSuite({ kem: new DhkemP256HkdfSha256(), kdf: new HkdfSha256(), aead: new Aes128Gcm() }),
    decoder: new BHttpDecoder(),
    encoder: new BHttpEncoder(),
  };
}

// The key configuration clients encrypt to (RFC 9458 section 3), in application/ohttp-keys framing.
function encodeKeyConfig(publicKey) {
  const config = Buffer.alloc(3 + publicKey.length + 2 + 4);
  let offset = config.writeUInt8(KEY_ID, 0);
  offset = config.writeUInt16BE(KEM_ID, offset);
  offset += Buffer.from(publicKey).copy(config, offset);
  offset = config.writeUInt16BE(4, offset);
  offset = config.writeUInt16BE(KDF_ID, offset);
  config.writeUInt16BE(AEAD_ID, offset);
  const length = Buffer.alloc(2);
  length.writeUInt16BE(config.length);
  return concat(length, config);
}

async function loadGateway(seed) {
  const { suite, decoder, encoder } = await loadLibraries();
  const keyPair = await suite.kem.deriveKeyPair(toArrayBuffer(Buffer.from(seed, 'hex')));
  const publicKey = new Uint8Array(await suite.kem.serializePublicKey(keyPair.publicKey));
  return { suite, decoder, encoder, privateKey: keyPair.privateKey, keyConfig: encodeKeyConfig(publicKey) };
}

async function decapsulateRequest(gateway, message) {
  if (message.length <= HEADER_LENGTH + ENC_LENGTH) throw new Error('Request too short');
  const header = message.subarray(0, HEADER_LENGTH);
  if (header.readUInt8(0) !== KEY_ID || header.readUInt16BE(1) !== KEM_ID
    || header.readUInt16BE(3) !== KDF_ID || header.readUInt16BE(5) !== AEAD_ID) {
    throw new Error('Unknown key or cipher suite');
  }
  const enc = message.subarray(HEADER_LENGTH, HEADER_LENGTH + ENC_LENGTH);
  const context = await gateway.suite.createRecipientContext({
    recipientKey: gateway.privateKey,
    enc: toArrayBuffer(enc),
    info: toArrayBuffer(concat(utf8('message/bhttp request'), [0], header)),
  });
  const plaintext = await context.open(toArrayBuffer(message.subarray(HEADER_LENGTH + ENC_LENGTH)));
  return { plaintext: new Uint8Array(plaintext), context, enc };
}

async function encapsulateResponse({ context, enc }, plaintext) {
  const secret = await context.export(toArrayBuffer(utf8('message/bhttp response')), RESPONSE_NONCE_LENGTH);
  const nonce = crypto.randomBytes(RESPONSE_NONCE_LENGTH);
  const salt = concat(enc, nonce);
  const ikm = await subtle.importKey('raw', secret, 'HKDF', false, ['deriveBits']);
  const expand = (info, bits) => subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt, info: utf8(info) }, ikm, bits);
  const key = await subtle.importKey('raw', await expand('key', 128), 'AES-GCM', false, ['encrypt']);
  const iv = await expand('nonce', 96);
  const ciphertext = await subtle.encrypt({ name: 'AES-GCM', iv }, key, plaintext);
  return concat(nonce, new Uint8Array(ciphertext));
}

// Replays a decrypted request against this server. Host is the gateway's own, so the WebAuthn RP config
// resolves the same as for a direct request; the proto header matches what a TLS-terminating proxy would send.
function dispatch({ method, target, headers, body, host, port }) {
  return new Promise((resolve, reject) => {
    const request = http.request({
      host: '127.0.0.1',
      port,
      method,
      path: target,
      headers: { ...headers, host, 'x-forwarded-proto': 'https', 'content-length': body.length },
    }, (response) => {
      const chunks = [];
      response.on('data', (chunk) => chunks.push(chunk));
      response.on('error', reject);
      response.on('end', () => resolve({ status: response.statusCode, headers: response.headers, body: Buffer.concat(chunks) }));
    });
    request.on('error', reject);
    request.end(body);
  });
}

async function dispatchToPir({ target, headers, body }) {
  // The gateway's own way to the PIR service when it has one (PIR_INTERNAL_URL), else the public one.
  const response = await fetch((process.env.PIR_INTERNAL_URL || process.env.PIR_URL).replace(/\/+$/, '') + target, {
    method: 'POST',
    headers,
    body,
  });
  return {
    status: response.status,
    headers: Object.fromEntries(response.headers),
    body: Buffer.from(await response.arrayBuffer()),
  };
}

function notFound() {
  return { status: 404, headers: { 'content-type': 'application/json' }, body: Buffer.from('{"error":"Not found"}') };
}

async function handleInnerRequest(gateway, plaintext, { host, port }) {
  const request = gateway.decoder.decodeRequest(plaintext);
  const { pathname, search } = new URL(request.url);
  const isPir = request.method === 'POST' && PIR_ROUTES.test(pathname) && Boolean(process.env.PIR_URL);
  const allowed = ALLOWED_ROUTES[request.method];
  if (!isPir && !(allowed && allowed.test(pathname))) return notFound();

  const headers = {};
  for (const name of FORWARDED_REQUEST_HEADERS) {
    const value = request.headers.get(name);
    if (value !== null) headers[name] = value;
  }
  // Browsers won't let a script set Origin, so the widget sends the embedding site's origin here, read
  // from the postMessage event. Handlers then see a normal Origin (requireApiKey, sessions). Like Origin
  // on a direct request from outside a browser, a custom client can forge this: it isn't proof.
  const siteOrigin = request.headers.get('x-pirsona-origin');
  if (siteOrigin) headers.origin = siteOrigin;
  const body = Buffer.from(await request.arrayBuffer());
  if (isPir) return dispatchToPir({ target: pathname, headers, body });
  return dispatch({ method: request.method, target: pathname + search, headers, body, host, port });
}

async function encodeInnerResponse(gateway, { status, headers, body }) {
  const kept = {};
  for (const name of FORWARDED_RESPONSE_HEADERS) {
    if (headers[name] !== undefined) kept[name] = headers[name];
  }
  const noBody = status === 204 || status === 304;
  return gateway.encoder.encodeResponse(new Response(noBody ? null : body, { status, headers: kept }));
}

// Mount before the body parsers and session middleware: nothing here should see a cookie, and nothing
// here logs a request, because this code runs where an inner request and its timing are both visible.
function router({ port }) {
  const routes = express.Router();
  const { OHTTP_SEED: seed, OHTTP_RELAY_SECRET: relaySecret, OHTTP_RELAY_URL: relayUrl } = process.env;
  if (!seed || !relaySecret) return routes;

  const gatewayReady = loadGateway(seed);
  gatewayReady.catch((error) => console.error('[ohttp] gateway failed to start:', error.message));

  routes.get('/ohttp/healthz', (req, res) => res.status(204).end());

  routes.get('/ohttp/config', async (req, res) => {
    try {
      const { keyConfig } = await gatewayReady;
      res.set('Cache-Control', 'no-cache');
      res.json({ relayUrl: relayUrl || null, keys: keyConfig.toString('base64') });
    } catch (_) {
      res.status(503).json({ error: 'Gateway unavailable' });
    }
  });

  routes.post('/ohttp/gateway', express.raw({ type: 'message/ohttp-req', limit: MAX_REQUEST_BYTES }), async (req, res) => {
    if (!equalSecrets(req.get('x-relay-secret') || '', relaySecret)) return res.status(403).end();
    if (!Buffer.isBuffer(req.body)) return res.status(415).end();

    let gateway;
    let decapsulated;
    try {
      gateway = await gatewayReady;
      decapsulated = await decapsulateRequest(gateway, req.body);
    } catch (_) {
      return res.status(400).end(); // RFC 9458 section 5.2: no detail on why decryption failed
    }

    try {
      const inner = await handleInnerRequest(gateway, decapsulated.plaintext, { host: req.get('host'), port });
      const encoded = await encodeInnerResponse(gateway, inner);
      const message = await encapsulateResponse(decapsulated, encoded);
      res.type('message/ohttp-res').send(message);
    } catch (error) {
      console.error('[ohttp] gateway error:', error.message);
      res.status(500).end();
    }
  });

  return routes;
}

module.exports = { router };
