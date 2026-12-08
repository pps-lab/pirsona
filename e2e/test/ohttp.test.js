// The Oblivious HTTP gateway (ohttp.js): a client encrypts a request, posts it the way the relay does,
// and the existing routes answer through the encrypted response.
// Responses are decoded with the widget's own decoder (widget/src/core/bhttp-response.ts), and PIR
// routes reach a stand-in PIR service, so a 204 from /v1/pir/params is decoded the way the widget does.
// Runs the server against a throwaway SQLite database in a temp directory.
// Run: npm run test:ohttp
const assert = require('assert');
const crypto = require('crypto');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');
const { spawn } = require('child_process');

const root = path.join(__dirname, '..');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-ohttp-'));
// Not 4100-4199: fetch refuses port 4190 ("bad port").
const PORT = 4200 + Math.floor(Math.random() * 100);
const PIR_PORT = 5100 + Math.floor(Math.random() * 100);
const base = `http://localhost:${PORT}`;
const RELAY_SECRET = 'test-relay-secret';
const { subtle } = crypto.webcrypto;

process.chdir(dir); // db.js opens ./local.db

const utf8 = (s) => new TextEncoder().encode(s);
const concat = (...parts) => Buffer.concat(parts.map((p) => Buffer.from(p)));
const toArrayBuffer = (bytes) => Uint8Array.from(bytes).buffer;

async function createClient() {
  const { CipherSuite, DhkemP256HkdfSha256, HkdfSha256, Aes128Gcm } = await import('@hpke/core');
  const { BHttpEncoder } = await import('bhttp-js');
  const { decodeBhttpResponse } = await import(path.join(root, 'widget/src/core/bhttp-response.ts'));
  const suite = new CipherSuite({ kem: new DhkemP256HkdfSha256(), kdf: new HkdfSha256(), aead: new Aes128Gcm() });

  const { keys } = await (await fetch(`${base}/ohttp/config`)).json();
  const keyBytes = Buffer.from(keys, 'base64');
  const header = concat([keyBytes[2]], keyBytes.subarray(3, 5), [0, 1, 0, 1]);
  const recipientPublicKey = await suite.kem.deserializePublicKey(toArrayBuffer(keyBytes.subarray(5, 70)));

  async function seal(request) {
    const sender = await suite.createSenderContext({
      recipientPublicKey,
      info: toArrayBuffer(concat(utf8('message/bhttp request'), [0], header)),
    });
    const plaintext = await new BHttpEncoder().encodeRequest(request);
    const ciphertext = await sender.seal(toArrayBuffer(plaintext));
    return { sender, enc: new Uint8Array(sender.enc), message: concat(header, new Uint8Array(sender.enc), new Uint8Array(ciphertext)) };
  }

  async function open({ sender, enc }, message) {
    const secret = await sender.export(toArrayBuffer(utf8('message/bhttp response')), 16);
    const salt = concat(enc, message.subarray(0, 16));
    const ikm = await subtle.importKey('raw', secret, 'HKDF', false, ['deriveBits']);
    const expand = (info, bits) => subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt, info: utf8(info) }, ikm, bits);
    const key = await subtle.importKey('raw', await expand('key', 128), 'AES-GCM', false, ['decrypt']);
    const plaintext = await subtle.decrypt({ name: 'AES-GCM', iv: await expand('nonce', 96) }, key, message.subarray(16));
    return decodeBhttpResponse(new Uint8Array(plaintext));
  }

  async function post(message, secret = RELAY_SECRET) {
    return fetch(`${base}/ohttp/gateway`, {
      method: 'POST',
      headers: { 'Content-Type': 'message/ohttp-req', 'X-Relay-Secret': secret },
      body: message,
    });
  }

  async function send(request) {
    const sealed = await seal(request);
    const res = await post(sealed.message);
    assert.strictEqual(res.status, 200);
    assert.strictEqual(res.headers.get('content-type'), 'message/ohttp-res');
    return open(sealed, Buffer.from(await res.arrayBuffer()));
  }

  return { seal, post, send };
}

async function main() {
  const db = require(path.join(root, 'db.js'));
  const siteKey = `site_${crypto.randomBytes(16).toString('hex')}`;
  const hash = (s) => crypto.createHash('sha256').update(s).digest('hex');
  await db.createUser('u1', 'test@example.com');
  await db.createApiKey('k1', 'u1', hash(siteKey), siteKey.slice(0, 8), hash('sk_test'), 'sk_test', 'test', 'https://shop.example');

  // Stand-in PIR service: 204 for the early parameter upload (like pir-server), 410 for a lookup
  // it has no parameters for, and the body size otherwise.
  const pirRequests = [];
  const pir = http.createServer((req, res) => {
    let size = 0;
    req.on('data', (chunk) => { size += chunk.length; });
    req.on('end', () => {
      pirRequests.push({ path: req.url, size });
      if (req.url === '/v1/pir/params') return res.writeHead(204, { 'Server-Timing': 'store;dur=1' }).end();
      if (req.url === '/v1/pir/lookup' && size < 1024) return res.writeHead(410, { 'Content-Type': 'application/octet-stream' }).end(Buffer.from([1, 2, 3]));
      res.writeHead(200, { 'Content-Type': 'application/octet-stream' }).end(Buffer.from(String(size)));
    });
  });
  await new Promise((resolve) => pir.listen(PIR_PORT, '127.0.0.1', resolve));
  const server = spawn('node', [path.join(root, 'server.js')], {
    cwd: dir,
    env: {
      ...process.env,
      PORT,
      NODE_ENV: 'test',
      OHTTP_SEED: 'ab'.repeat(32),
      OHTTP_RELAY_SECRET: RELAY_SECRET,
      OHTTP_RELAY_URL: 'https://relay.example/pirsona-test',
      PIR_URL: `http://127.0.0.1:${PIR_PORT}`,
    },
    stdio: ['ignore', 'ignore', 'inherit'],
  });

  try {
    for (let i = 0; i < 100; i++) {
      try {
        if ((await fetch(`${base}/ohttp/healthz`)).status === 204) break;
      } catch (_) { /* not up yet */ }
      await new Promise((r) => setTimeout(r, 100));
    }

    const config = await (await fetch(`${base}/ohttp/config`)).json();
    assert.strictEqual(config.relayUrl, 'https://relay.example/pirsona-test');

    const client = await createClient();
    const url = (p) => `https://dev.example${p}`;

    // A public route answers through the encrypted channel.
    const root_ = await client.send(new Request(url('/v1/merkle-root')));
    assert.strictEqual(root_.status, 200);
    assert.ok((await root_.json()).root !== undefined);

    // A POST body and an inner API key reach the handler. An unknown key is refused by requireApiKey.
    const session = await client.send(new Request(url('/widget/session'), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'x-api-key': 'site_unknown' },
      body: '{}',
    }));
    assert.strictEqual(session.status, 401);

    // The widget creates the session: x-pirsona-origin stands in for Origin, for the key's allowed origins.
    const createSession = (headers) => client.send(new Request(url('/widget/session'), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'x-api-key': siteKey, ...headers },
      body: JSON.stringify({ returnUrl: 'https://shop.example/page' }),
    }));
    assert.strictEqual((await createSession({})).status, 403);
    assert.strictEqual((await createSession({ 'x-pirsona-origin': 'https://other.example' })).status, 403);
    const created = await createSession({ 'x-pirsona-origin': 'https://shop.example' });
    assert.strictEqual(created.status, 200);
    const { sessionId } = await created.json();
    const widgetConfig = await (await client.send(new Request(url(`/widget/${sessionId}/config`)))).json();
    assert.strictEqual(widgetConfig.origin, 'https://shop.example');
    assert.strictEqual(widgetConfig.returnUrl, `https://shop.example/page?pirsona_session=${sessionId}`);

    // The widget's x-pirsona-circuit header reaches the proof handler: an unsupported version is refused
    // there (a dropped header would mean the legacy circuit, and a different error).
    const started = await client.send(new Request(url(`/widget/${sessionId}/verify/start`), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: '{}',
    }));
    assert.strictEqual(started.status, 200);
    const unsupported = await client.send(new Request(url(`/widget/${sessionId}/verify/proof`), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'x-pirsona-circuit': '9' },
      body: JSON.stringify({ proofType: 'vega', proof: 'AA', publicInputs: [] }),
    }));
    assert.strictEqual(unsupported.status, 400);
    assert.strictEqual((await unsupported.json()).error, 'Unsupported x-pirsona-circuit version');

    // The early PIR parameter upload (~7 MB) gets through, and the service's 204 decodes as a 204 with
    // no body. bhttp-js's decoder threw here, so the widget took the upload for failed and sent the
    // parameters again with round 1.
    const pirPost = (route, size) => client.send(new Request(url(route), {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: new Uint8Array(size),
    }));
    const params = await pirPost('/v1/pir/params', 7 * 1024 * 1024);
    assert.strictEqual(params.status, 204);
    assert.strictEqual(params.body, null);
    assert.strictEqual(params.headers.get('server-timing'), 'store;dur=1');
    assert.deepStrictEqual(pirRequests.at(-1), { path: '/v1/pir/params', size: 7 * 1024 * 1024 });

    // A round without parameters the service can match gets its 410 (the widget then re-sends them),
    // and a round carrying them its answer.
    const gone = await pirPost('/v1/pir/lookup', 100);
    assert.strictEqual(gone.status, 410);
    assert.deepStrictEqual([...new Uint8Array(await gone.arrayBuffer())], [1, 2, 3]);
    const lookup = await pirPost('/v1/pir/lookup', 7 * 1024 * 1024);
    assert.strictEqual(lookup.status, 200);
    assert.strictEqual(await lookup.text(), String(7 * 1024 * 1024));

    // A proof-sized body gets through to the handler rather than failing in the gateway.
    const large = await client.send(new Request(url(`/widget/${'0'.repeat(32)}/verify/proof`), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ proof: 'x'.repeat(200 * 1024) }),
    }));
    assert.strictEqual(large.status, 400);
    assert.strictEqual((await large.json()).error, 'Session expired');

    // The app's credential deletion reaches its handlers: this 404 is theirs, not the gateway's.
    for (const route of ['delete/start', 'delete']) {
      const deletion = await client.send(new Request(url(`/v1/credentials/AbC_d-1/${route}`), {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ challenge: 'c', authenticatorData: 'a', clientData: 'd', signature: 's' }),
      }));
      const expected = route === 'delete' ? 400 : 404; // an unknown challenge fails before the lookup
      assert.strictEqual(deletion.status, expected, route);
      assert.notStrictEqual((await deletion.json()).error, 'Not found', route);
    }

    // Routes off the allowlist don't exist through the relay, even real ones.
    for (const blocked of ['/auth/me', '/api/keys', '/v1/pubkey/abc', '/account']) {
      assert.strictEqual((await client.send(new Request(url(blocked)))).status, 404, blocked);
    }
    assert.strictEqual((await client.send(new Request(url('/v1/verify'), { method: 'POST', body: '{}' }))).status, 404);

    // Only the relay holding the shared secret gets in.
    const sealed = await client.seal(new Request(url('/v1/merkle-root')));
    assert.strictEqual((await client.post(sealed.message, 'wrong-secret')).status, 403);

    // A tampered request is refused without saying why.
    const tampered = Buffer.from(sealed.message);
    tampered[tampered.length - 1] ^= 1;
    assert.strictEqual((await client.post(tampered)).status, 400);
    assert.strictEqual((await client.post(Buffer.from('short'))).status, 400);

    console.log('ohttp gateway tests passed');
    void db;
  } finally {
    server.kill();
    pir.close();
  }
}

main().then(() => process.exit(0), (error) => {
  console.error(error);
  process.exit(1);
});
