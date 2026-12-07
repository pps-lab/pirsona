// Oblivious HTTP client (RFC 9458): encrypts API requests to the gateway in ohttp.js and sends them
// through the relay, so the server never gets them from the visitor's IP. See ohttp-plan.md.
import { Aes128Gcm, CipherSuite, DhkemP256HkdfSha256, HkdfSha256 } from '@hpke/core';
import { BHttpEncoder } from 'bhttp-js';
import { decodeBhttpResponse } from './bhttp-response';
import { timedPost } from './timed-post';

const KEM_ID = 0x0010;
const KDF_ID = 0x0001;
const AEAD_ID = 0x0001;
const PUBLIC_KEY_LENGTH = 65; // uncompressed P-256 point
const RESPONSE_NONCE_LENGTH = 16; // max(Nn, Nk) for AES-128-GCM

export interface RelayTiming {
  path: string;
  method: string;
  /** Wall-clock ms when the encrypted request went out. */
  startEpoch: number;
  uploadMs: number;
  /** Upload finished to first response byte: relay, gateway and handler. */
  waitMs: number;
  downloadMs: number;
  /** The encrypted messages, as sent to and received from the relay. */
  bytesUp: number;
  bytesDown: number;
  /** The Binary HTTP messages inside the encryption. */
  plainUp: number;
  plainDown?: number;
  /** Binary HTTP and HPKE on this side, before sending and after receiving. */
  encryptMs: number;
  decryptMs?: number;
  /** The inner response: its status and the handler's Server-Timing, if it sent one. */
  status?: number;
  serverTiming?: string | null;
}

interface RelayConfig {
  relayUrl: string;
  keyId: number;
  publicKey: CryptoKey;
}

const suite = new CipherSuite({ kem: new DhkemP256HkdfSha256(), kdf: new HkdfSha256(), aead: new Aes128Gcm() });
const utf8 = (s: string) => new TextEncoder().encode(s);

function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  return bytes.slice().buffer as ArrayBuffer;
}

function requestHeader(keyId: number): Uint8Array {
  const header = new Uint8Array(7);
  const view = new DataView(header.buffer);
  view.setUint8(0, keyId);
  view.setUint16(1, KEM_ID);
  view.setUint16(3, KDF_ID);
  view.setUint16(5, AEAD_ID);
  return header;
}

// Reads the first entry of an application/ohttp-keys blob: the gateway publishes one key at a time.
async function parseKeyConfig(keys: Uint8Array): Promise<{ keyId: number; publicKey: CryptoKey }> {
  const view = new DataView(keys.buffer, keys.byteOffset, keys.byteLength);
  const keyId = view.getUint8(2);
  if (view.getUint16(3) !== KEM_ID) throw new Error('Unsupported relay key');
  const publicKey = await suite.kem.deserializePublicKey(toArrayBuffer(keys.subarray(5, 5 + PUBLIC_KEY_LENGTH)));
  return { keyId, publicKey };
}

async function encapsulate(config: RelayConfig, plaintext: Uint8Array) {
  const header = requestHeader(config.keyId);
  const sender = await suite.createSenderContext({
    recipientPublicKey: config.publicKey,
    info: toArrayBuffer(concat(utf8('message/bhttp request'), new Uint8Array(1), header)),
  });
  const enc = new Uint8Array(sender.enc);
  const ciphertext = new Uint8Array(await sender.seal(toArrayBuffer(plaintext)));
  return { sender, enc, message: concat(header, enc, ciphertext) };
}

async function decapsulate(sender: { export(info: ArrayBuffer, length: number): Promise<ArrayBuffer> }, enc: Uint8Array, message: Uint8Array): Promise<Uint8Array> {
  const secret = await sender.export(toArrayBuffer(utf8('message/bhttp response')), RESPONSE_NONCE_LENGTH);
  const nonce = message.subarray(0, RESPONSE_NONCE_LENGTH);
  const salt = toArrayBuffer(concat(enc, nonce));
  const ikm = await crypto.subtle.importKey('raw', secret, 'HKDF', false, ['deriveBits']);
  const expand = (info: string, bits: number) => crypto.subtle.deriveBits({ name: 'HKDF', hash: 'SHA-256', salt, info: utf8(info) }, ikm, bits);
  const key = await crypto.subtle.importKey('raw', await expand('key', 128), 'AES-GCM', false, ['decrypt']);
  const iv = await expand('nonce', 96);
  const plaintext = await crypto.subtle.decrypt({ name: 'AES-GCM', iv }, key, toArrayBuffer(message.subarray(RESPONSE_NONCE_LENGTH)));
  return new Uint8Array(plaintext);
}

function createRelayFetch(directFetch: typeof fetch, onTiming?: (timing: RelayTiming) => void) {
  const encoder = new BHttpEncoder();

  let config: Promise<RelayConfig> | null = null;
  const loadConfig = async (): Promise<RelayConfig> => {
    const res = await directFetch('/ohttp/config');
    if (!res.ok) throw new Error('Could not load the relay configuration');
    const { relayUrl, keys } = await res.json();
    if (!relayUrl) throw new Error('No relay configured');
    const bytes = Uint8Array.from(atob(keys), (c) => c.charCodeAt(0));
    return { relayUrl, ...(await parseKeyConfig(bytes)) };
  };

  return async (request: Request): Promise<Response> => {
    config = config || loadConfig().catch((error) => {
      config = null;
      throw error;
    });
    const relay = await config;
    const t0 = performance.now();
    const plaintext = await encoder.encodeRequest(request);
    const { sender, enc, message } = await encapsulate(relay, plaintext);
    const t1 = performance.now();
    const res = await timedPost(relay.relayUrl, message, {
      headers: { 'Content-Type': 'message/ohttp-req' },
      signal: request.signal,
    });
    if (res.status !== 200) throw new Error(`Relay error ${res.status}`);
    const timing: RelayTiming = {
      path: new URL(request.url).pathname,
      method: request.method,
      startEpoch: performance.timeOrigin + t1,
      uploadMs: res.uploadMs,
      waitMs: res.waitMs,
      downloadMs: res.downloadMs,
      bytesUp: message.length,
      bytesDown: res.bytes.length,
      plainUp: plaintext.length,
      encryptMs: Math.round((t1 - t0) * 10) / 10,
    };
    let response: Response;
    try {
      const t2 = performance.now();
      const inner = await decapsulate(sender, enc, res.bytes);
      // Not bhttp-js's decoder: it throws on a 204, such as the PIR service's answer to /v1/pir/params.
      response = decodeBhttpResponse(inner);
      timing.plainDown = inner.length;
      timing.decryptMs = Math.round((performance.now() - t2) * 10) / 10;
      timing.status = response.status;
      timing.serverTiming = response.headers.get('server-timing');
    } finally {
      // Also when the answer could not be read: the transfer still happened.
      onTiming?.(timing);
    }
    (response as Response & { relayTiming?: RelayTiming }).relayTiming = timing;
    return response;
  };
}

// Sends this page's API calls through the relay by wrapping fetch, so call sites stay as they are.
// Fails closed: if the relay is unreachable the call fails instead of going out directly.
export function installRelayFetch(onTiming?: (timing: RelayTiming) => void): void {
  const directFetch = window.fetch.bind(window);
  const relayFetch = createRelayFetch(directFetch, onTiming);

  const isApiCall = (url: URL) => url.origin === location.origin && /^\/(widget\/|v1\/)/.test(url.pathname);

  window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    if (!isApiCall(url)) return directFetch(input, init);
    return relayFetch(new Request(url, init));
  };

  // sendBeacon can't set the relay's content type; returning false makes metrics.ts fall back to fetch.
  navigator.sendBeacon = () => false;
  console.info('[pirsona] API calls are going through the Oblivious HTTP relay');
}
