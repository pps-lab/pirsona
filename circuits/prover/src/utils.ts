// P-256 curve order
const P256_ORDER = BigInt(
  '0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551',
);
const HALF_ORDER = P256_ORDER / 2n;

/**
 * Decode a DER-encoded ECDSA signature into raw r||s (64 bytes).
 * WebAuthn returns DER-encoded signatures for P-256.
 */
export function derToRawSignature(derSig: Uint8Array): Uint8Array {
  // DER format: 0x30 <len> 0x02 <r_len> <r> 0x02 <s_len> <s>
  let offset = 0;
  if (derSig[offset++] !== 0x30) throw new Error('Invalid DER signature');
  offset++; // skip total length

  // Parse r
  if (derSig[offset++] !== 0x02) throw new Error('Invalid DER: expected integer tag for r');
  const rLen = derSig[offset++];
  let r = derSig.slice(offset, offset + rLen);
  offset += rLen;
  // Strip leading zero (sign byte)
  if (r.length === 33 && r[0] === 0x00) r = r.slice(1);

  // Parse s
  if (derSig[offset++] !== 0x02) throw new Error('Invalid DER: expected integer tag for s');
  const sLen = derSig[offset++];
  let s = derSig.slice(offset, offset + sLen);
  // Strip leading zero
  if (s.length === 33 && s[0] === 0x00) s = s.slice(1);

  // Pad to exactly 32 bytes each
  const raw = new Uint8Array(64);
  raw.set(r.length <= 32 ? r : r.slice(r.length - 32), 32 - Math.min(r.length, 32));
  raw.set(s.length <= 32 ? s : s.slice(s.length - 32), 64 - Math.min(s.length, 32));
  return raw;
}

/**
 * Normalize ECDSA signature to low-S form (required by Noir/Barretenberg).
 * If s > order/2, replace s with order - s.
 * Input: 64-byte raw signature (r || s).
 */
export function normalizeLowS(rawSig: Uint8Array): Uint8Array {
  const s = bytesToBigInt(rawSig.slice(32, 64));
  if (s <= HALF_ORDER) return rawSig;

  const normalizedS = P256_ORDER - s;
  const result = new Uint8Array(64);
  result.set(rawSig.slice(0, 32)); // r unchanged
  result.set(bigIntToBytes(normalizedS, 32), 32);
  return result;
}

/**
 * Pad a Uint8Array to a fixed length with trailing zeros.
 */
export function padArray(arr: Uint8Array, length: number): number[] {
  const result = new Array(length).fill(0);
  for (let i = 0; i < arr.length && i < length; i++) {
    result[i] = arr[i];
  }
  return result;
}

function bytesToBigInt(bytes: Uint8Array): bigint {
  let result = 0n;
  for (const b of bytes) {
    result = (result << 8n) | BigInt(b);
  }
  return result;
}

function bigIntToBytes(n: bigint, length: number): Uint8Array {
  const hex = n.toString(16).padStart(length * 2, '0');
  const bytes = new Uint8Array(length);
  for (let i = 0; i < length; i++) {
    bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return bytes;
}
