// The widget's Binary HTTP response decoder (widget/src/core/bhttp-response.ts), which the
// Oblivious HTTP client uses in place of bhttp-js's: that one throws on null-body statuses such as
// the PIR service's 204 for /v1/pir/params, which made every relayed parameter upload "fail".
// Run: npm run test:bhttp
const assert = require('assert');
const path = require('path');

const vli = (n) => {
  if (n < 64) return [n];
  if (n < 16384) return [0x40 | (n >> 8), n & 0xff];
  return [0x80 | (n >>> 24), (n >> 16) & 0xff, (n >> 8) & 0xff, n & 0xff];
};
const str = (s) => [...vli(Buffer.byteLength(s)), ...Buffer.from(s)];
const field = (name, value) => [...str(name), ...str(value)];
const known = (lines) => [...vli(lines.length), ...lines];

async function main() {
  const { BHttpEncoder, BHttpDecoder } = await import('bhttp-js');
  const { decodeBhttpResponse } = await import(path.join(__dirname, '../widget/src/core/bhttp-response.ts'));
  const encoder = new BHttpEncoder();

  // What the gateway sends for the PIR service's 204 (ohttp.js encodeInnerResponse).
  const noContent = await encoder.encodeResponse(new Response(null, { status: 204, headers: { 'server-timing': 'store;dur=3' } }));
  assert.throws(() => new BHttpDecoder().decodeResponse(noContent), /204/, 'bhttp-js decoder no longer throws on 204: the workaround may be unneeded');
  const r204 = decodeBhttpResponse(noContent);
  assert.strictEqual(r204.status, 204);
  assert.strictEqual(r204.body, null);
  assert.strictEqual(r204.headers.get('server-timing'), 'store;dur=3');

  for (const status of [205, 304]) {
    const r = decodeBhttpResponse(await encoder.encodeResponse(new Response(null, { status })));
    assert.strictEqual(r.status, status);
    assert.strictEqual(r.body, null);
  }

  // A body, including one past the 2-byte length range, and an error status with a body (410).
  const big = new Uint8Array(70_000).map((_, i) => i % 251);
  const ok = decodeBhttpResponse(await encoder.encodeResponse(new Response(big, { status: 200, headers: { 'content-type': 'application/octet-stream' } })));
  assert.strictEqual(ok.status, 200);
  assert.strictEqual(ok.headers.get('content-type'), 'application/octet-stream');
  assert.deepStrictEqual(new Uint8Array(await ok.arrayBuffer()), big);
  const gone = decodeBhttpResponse(await encoder.encodeResponse(new Response(new Uint8Array([7, 8]), { status: 410 })));
  assert.strictEqual(gone.status, 410);
  assert.deepStrictEqual([...new Uint8Array(await gone.arrayBuffer())], [7, 8]);

  // Known length, by hand: a 103 first, trailers, and padding.
  const handKnown = Uint8Array.from([
    1,
    ...vli(103), ...known(field('link', '</a>; rel=preload')),
    ...vli(200), ...known([...field('content-type', 'text/plain'), ...field('x-a', '1')]),
    ...vli(2), ...Buffer.from('hi'),
    ...known(field('x-trailer', 't')),
    0, 0, 0,
  ]);
  const k = decodeBhttpResponse(handKnown);
  assert.strictEqual(k.status, 200);
  assert.strictEqual(k.headers.get('x-a'), '1');
  assert.strictEqual(k.headers.get('link'), null, 'informational headers stay out');
  assert.strictEqual(await k.text(), 'hi');

  // Indeterminate length: chunked content, terminated sections.
  const handIndeterminate = Uint8Array.from([
    3,
    ...vli(200), ...field('content-type', 'text/plain'), 0,
    ...vli(3), ...Buffer.from('abc'), ...vli(2), ...Buffer.from('de'), 0,
    0,
  ]);
  const ind = decodeBhttpResponse(handIndeterminate);
  assert.strictEqual(ind.status, 200);
  assert.strictEqual(ind.headers.get('content-type'), 'text/plain');
  assert.strictEqual(await ind.text(), 'abcde');

  // Truncated after the header section (RFC 9292 3.8): an empty body.
  const truncated = decodeBhttpResponse(Uint8Array.from([1, ...vli(204), 0]));
  assert.strictEqual(truncated.status, 204);

  // Malformed input is refused.
  assert.throws(() => decodeBhttpResponse(Uint8Array.from([0, 0])), /Not a binary HTTP response/);
  assert.throws(() => decodeBhttpResponse(Uint8Array.from([1, ...vli(200), 5, 1])), /Truncated/);
  assert.throws(() => decodeBhttpResponse(Uint8Array.from([1, ...vli(200), 0, 0, 0, 1])), /padding/);

  console.log('bhttp response decoder tests passed');
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
