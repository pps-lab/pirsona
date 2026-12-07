/**
 * A software stand-in for a platform passkey, for the end-to-end benchmark (public/bench-e2e.html).
 *
 * A P-256 key made with WebCrypto and kept in this origin's localStorage, registered once through
 * /widget/:id/register/dev (ALLOW_UNATTESTED_REGISTRATION=1, or the BENCH_TOKEN secret). It signs real
 * WebAuthn assertions (authenticatorData with UP|UV, clientDataJSON in the spec's member order, a
 * DER signature), so everything after the prompt (PIR, proving, server verification) runs unchanged.
 * The widget only uses it with `?mockPasskey=1`.
 */

const STORAGE_KEY = 'pirsona:mock-passkey';

export interface MockPasskey {
  credentialId: string; // base64url, the server's canonical id: SHA-256 of the uncompressed point
  x: string; // base64url
  y: string; // base64url
  jwk: JsonWebKey; // private key
  createdAt: string;
}

const enc = new TextEncoder();

export function b64url(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function fromB64url(s: string): Uint8Array {
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/');
  const bin = atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4));
  return Uint8Array.from(bin, c => c.charCodeAt(0));
}

async function sha256(data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', data as BufferSource));
}

export function loadMockPasskey(): MockPasskey | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

export function saveMockPasskey(key: MockPasskey | null): void {
  try {
    if (key) localStorage.setItem(STORAGE_KEY, JSON.stringify(key));
    else localStorage.removeItem(STORAGE_KEY);
  } catch { /* storage blocked: the key lives for this page only */ }
}

export async function createMockPasskey(): Promise<MockPasskey> {
  const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const jwk = await crypto.subtle.exportKey('jwk', pair.privateKey);
  const x = fromB64url(jwk.x!);
  const y = fromB64url(jwk.y!);
  const point = new Uint8Array(65);
  point[0] = 0x04;
  point.set(x, 1);
  point.set(y, 33);
  return { credentialId: b64url(await sha256(point)), x: jwk.x!, y: jwk.y!, jwk, createdAt: new Date().toISOString() };
}

// WebCrypto signs as raw r||s; WebAuthn carries DER: SEQUENCE { INTEGER r, INTEGER s }.
function derInteger(b: Uint8Array): Uint8Array {
  let i = 0;
  while (i < b.length - 1 && b[i] === 0) i++;
  const v = b.subarray(i);
  const pad = v[0] & 0x80 ? 1 : 0;
  const out = new Uint8Array(2 + pad + v.length);
  out[0] = 0x02;
  out[1] = pad + v.length;
  out.set(v, 2 + pad);
  return out;
}

function rawToDer(raw: Uint8Array): Uint8Array {
  const r = derInteger(raw.subarray(0, 32));
  const s = derInteger(raw.subarray(32, 64));
  const out = new Uint8Array(2 + r.length + s.length);
  out[0] = 0x30;
  out[1] = r.length + s.length;
  out.set(r, 2);
  out.set(s, 2 + r.length);
  return out;
}

/** An assertion shaped like @simplewebauthn/browser's startAuthentication() result. */
export async function mockAuthenticate(key: MockPasskey, options: { challenge: string; rpId?: string }) {
  const rpId = options.rpId || location.hostname;
  const authenticatorData = new Uint8Array(37);
  authenticatorData.set(await sha256(enc.encode(rpId)), 0);
  authenticatorData[32] = 0x05; // UP | UV; BE/BS clear (device-bound); counter 0
  const clientDataJSON = enc.encode(JSON.stringify({
    type: 'webauthn.get',
    challenge: options.challenge,
    origin: location.origin,
    crossOrigin: window.self !== window.top,
  }));
  const signed = new Uint8Array(37 + 32);
  signed.set(authenticatorData);
  signed.set(await sha256(clientDataJSON), 37);
  const priv = await crypto.subtle.importKey('jwk', key.jwk, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign']);
  const raw = new Uint8Array(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, priv, signed as BufferSource));
  return {
    id: key.credentialId,
    rawId: key.credentialId,
    type: 'public-key' as const,
    clientExtensionResults: {},
    authenticatorAttachment: 'platform' as const,
    response: {
      authenticatorData: b64url(authenticatorData),
      clientDataJSON: b64url(clientDataJSON),
      signature: b64url(rawToDer(raw)),
    },
  };
}
