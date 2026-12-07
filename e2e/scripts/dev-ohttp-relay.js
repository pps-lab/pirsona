#!/usr/bin/env node
// A stand-in Oblivious HTTP relay for local testing (not for deployment): it forwards each
// encapsulated request to a gateway with the relay secret, as the real relay does, and answers the
// browser's CORS preflight. It sees the client's address and the ciphertext, nothing else.
//
//   OHTTP_RELAY_SECRET=... node scripts/dev-ohttp-relay.js --port 3401 --gateway http://127.0.0.1:3400/ohttp/gateway
const http = require('http');

const option = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const port = Number(option('port', 3401));
const gateway = option('gateway', 'http://127.0.0.1:3400/ohttp/gateway');
const secret = process.env.OHTTP_RELAY_SECRET;
if (!secret) throw new Error('Set OHTTP_RELAY_SECRET');

const CORS = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Methods': 'POST',
  'Access-Control-Allow-Headers': 'Content-Type',
  'Access-Control-Max-Age': '600',
};

http.createServer((req, res) => {
  if (req.method === 'OPTIONS') return res.writeHead(204, CORS).end();
  if (req.method !== 'POST' || req.headers['content-type'] !== 'message/ohttp-req') return res.writeHead(415, CORS).end();
  const chunks = [];
  req.on('data', (c) => chunks.push(c));
  req.on('end', async () => {
    try {
      const upstream = await fetch(gateway, {
        method: 'POST',
        headers: { 'Content-Type': 'message/ohttp-req', 'x-relay-secret': secret },
        body: Buffer.concat(chunks),
      });
      const body = Buffer.from(await upstream.arrayBuffer());
      res.writeHead(upstream.status, { ...CORS, 'Content-Type': upstream.headers.get('content-type') || 'message/ohttp-res' }).end(body);
    } catch (e) {
      res.writeHead(502, CORS).end();
    }
  });
}).listen(port, '127.0.0.1', () => console.log(`dev relay on :${port} → ${gateway}`));
