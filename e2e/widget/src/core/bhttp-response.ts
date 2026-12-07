// Decodes a Binary HTTP response (RFC 9292) into a fetch Response, for the Oblivious HTTP client.
//
// bhttp-js's own decoder builds `new Response(content, { status })` with a non-null (empty) body for
// every status, and the Response constructor throws for the null-body statuses (101, 103, 204, 205,
// 304). The PIR service answers the early parameter upload with 204, so through the relay that upload
// always failed and round 1 sent the parameters again. This decoder gives those statuses a null body.
//
// No imports and only erasable TypeScript, so Node can load it directly in tests (test/ohttp.test.js).

const NULL_BODY_STATUSES = new Set([101, 103, 204, 205, 304]);

class Reader {
  p = 0;
  bytes: Uint8Array;
  constructor(bytes: Uint8Array) {
    this.bytes = bytes;
  }

  get done(): boolean {
    return this.p >= this.bytes.length;
  }

  private byte(): number {
    if (this.p >= this.bytes.length) throw new Error('Truncated binary HTTP message');
    return this.bytes[this.p++];
  }

  // QUIC variable-length integer (RFC 9000 section 16).
  vli(): number {
    const first = this.byte();
    const length = 1 << (first >> 6);
    let value = first & 0x3f;
    for (let i = 1; i < length; i++) value = value * 256 + this.byte();
    if (!Number.isSafeInteger(value)) throw new Error('Binary HTTP length too large');
    return value;
  }

  take(n: number): Uint8Array {
    if (this.p + n > this.bytes.length) throw new Error('Truncated binary HTTP message');
    const out = this.bytes.subarray(this.p, this.p + n);
    this.p += n;
    return out;
  }
}

const decoder = new TextDecoder();

function fieldLine(r: Reader, nameLength: number, into: Headers | null): void {
  const name = decoder.decode(r.take(nameLength));
  const value = decoder.decode(r.take(r.vli()));
  into?.append(name, value);
}

function readKnownLengthFields(r: Reader, into: Headers | null): void {
  const length = r.vli();
  const end = r.p + length;
  while (r.p < end) fieldLine(r, r.vli(), into);
  if (r.p !== end) throw new Error('Malformed binary HTTP field section');
}

function readIndeterminateFields(r: Reader, into: Headers | null): void {
  for (let nameLength = r.vli(); nameLength !== 0; nameLength = r.vli()) fieldLine(r, nameLength, into);
}

export function decodeBhttpResponse(message: Uint8Array): Response {
  const r = new Reader(message);
  const framing = r.vli();
  if (framing !== 1 && framing !== 3) throw new Error('Not a binary HTTP response');
  const known = framing === 1;
  const readFields = known ? readKnownLengthFields : readIndeterminateFields;

  // Informational (1xx) responses come first; skip them.
  let status = r.vli();
  while (status >= 100 && status < 200) {
    readFields(r, null);
    status = r.vli();
  }
  if (status < 200 || status > 599) throw new Error(`Invalid binary HTTP status ${status}`);

  const headers = new Headers();
  readFields(r, headers);

  // Content and trailers may be left off a truncated message (RFC 9292 section 3.8).
  let content = new Uint8Array(0);
  if (!r.done) {
    if (known) {
      content = r.take(r.vli()).slice();
    } else {
      const chunks: Uint8Array[] = [];
      for (let n = r.vli(); n !== 0; n = r.vli()) chunks.push(r.take(n));
      content = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
      let offset = 0;
      for (const c of chunks) {
        content.set(c, offset);
        offset += c.length;
      }
    }
  }
  if (!r.done) readFields(r, null); // trailers: nothing here uses them
  while (!r.done) if (r.take(1)[0] !== 0) throw new Error('Invalid binary HTTP padding');

  const body = NULL_BODY_STATUSES.has(status) ? null : content;
  return new Response(body as BodyInit | null, { status, headers });
}
