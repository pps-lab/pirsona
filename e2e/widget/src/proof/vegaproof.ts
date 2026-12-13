/**
 * Vega proof strategy — the same WebAuthn + Merkle-membership statement as the Noir
 * strategy, proven with microsoft/vega-prover (vega/) in a module worker.
 *
 * The worker derives the prover key from the circuit (transparent setup) on init, so
 * calling init() early overlaps that work with the passkey prompt.
 */

import type { ProofStrategy, WebAuthnCredential, PirsonaProofResult } from './types';

/**
 * Prover threads when none are asked for: 8 on a laptop or desktop and 4 on a phone or tablet,
 * as in the paper's measurements, and never more than the device's logical cores.
 */
export function defaultProverThreads(): number {
  const mobile = /iPhone|iPad|iPod|Android/.test(navigator.userAgent)
    || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  return Math.min(mobile ? 4 : 8, navigator.hardwareConcurrency || 1);
}

export interface VegaTimings {
  wasmLoadMs: number;
  setupMs: number;
  /** The .wasm transfer as the worker saw it (null when resource timing is unavailable). */
  wasm?: { durationMs: number; transfer: number | null; body: number | null; cached: boolean } | null;
  /** When the wasm load and the setup began, wall-clock ms (worker timeOrigin + now). */
  wasmStart?: number;
  setupStart?: number;
  /** Prover threads (1 unless the page is cross-origin isolated and more were asked for). */
  threads?: number;
  depth?: number;
}

/** One half of a split proof, with the worker's own timing (start as wall-clock ms). */
export interface ProofHalf {
  proof: Uint8Array;
  publicValues: string[];
  proveMs: number;
  start: number;
}

export class VegaProofStrategy implements ProofStrategy {
  type = 'zk-webauthn-v2';
  /** Must match the circuit in vega/pkg/web (the worker's wasm); see server.js. */
  circuitVersion = 2;
  /** The split proof: proofType and x-pirsona-circuit the server expects for it. */
  splitType = 'zk-webauthn-split';
  splitCircuitVersion = 3;
  timings: VegaTimings | null = null;
  lastProveMs = 0;
  private worker: Worker | null = null;
  private nextId = 0;
  private pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
  private initPromise: Promise<void> | null = null;

  /** `depth`: the tree height; `threads`: prover threads (needs a cross-origin isolated page). */
  constructor(private workerUrl: string, private depth = 20, private threads = 1) {}

  private call(msg: Record<string, unknown>, transfer: Transferable[] = []): Promise<any> {
    if (!this.worker) {
      this.worker = new Worker(this.workerUrl, { type: 'module' });
      this.worker.onmessage = ({ data }) => {
        const p = this.pending.get(data.id);
        if (!p) return;
        this.pending.delete(data.id);
        if (data.ok) p.resolve(data.result);
        else p.reject(new Error(data.error));
      };
      this.worker.onerror = (e) => {
        for (const p of this.pending.values()) p.reject(new Error(e.message || 'Vega worker failed'));
        this.pending.clear();
      };
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.worker!.postMessage({ id, ...msg }, transfer);
    });
  }

  init(): Promise<void> {
    if (!this.initPromise) {
      this.initPromise = this.call({ type: 'init', depth: this.depth, threads: this.threads }).then((t: VegaTimings) => {
        this.timings = t;
        console.log(`[pirsona] Vega prover ready (depth ${t.depth}, ${t.threads} thread${t.threads === 1 ? '' : 's'}; wasm ${t.wasmLoadMs}ms, setup ${t.setupMs}ms)`);
      });
      this.initPromise.catch(() => { this.initPromise = null; });
    }
    return this.initPromise;
  }

  /** A fresh blinding factor for one split proof (a field element below 2^248). */
  static newBlind(): string {
    const b = crypto.getRandomValues(new Uint8Array(31));
    return '0x' + Array.from(b, x => x.toString(16).padStart(2, '0')).join('');
  }

  /** The signature half: needs the assertion and the public key, not the Merkle path. */
  async proveSignature(credential: Omit<WebAuthnCredential, 'merkleRoot' | 'merklePath' | 'merklePathIndices'>, blind: string): Promise<ProofHalf> {
    await this.init();
    return this.call({ type: 'proveSignature', inputs: toInputs({ ...credential, merkleRoot: '', merklePath: [], merklePathIndices: [] }), blind });
  }

  /** The accumulator half, with the same blind as the signature half. */
  async proveAccumulator(credential: WebAuthnCredential, blind: string): Promise<ProofHalf> {
    await this.init();
    return this.call({ type: 'proveAccumulator', inputs: toInputs(credential), blind });
  }

  async generateProof(credential: WebAuthnCredential): Promise<PirsonaProofResult> {
    await this.init();
    const inputs = toInputs(credential);
    const result = await this.call({ type: 'prove', inputs });
    this.lastProveMs = result.proveMs;
    return { type: this.type, proof: result.proof, publicInputs: result.publicValues };
  }

  async destroy(): Promise<void> {
    this.worker?.terminate();
    this.worker = null;
    this.initPromise = null;
  }
}

function toInputs(credential: WebAuthnCredential) {
  return {
    authenticatorData: bytesToBase64Url(credential.authenticatorData),
    clientDataJson: bytesToBase64Url(credential.clientDataJSON),
    signature: bytesToBase64Url(credential.signature),
    pubKeyX: bytesToBase64Url(credential.pubKeyX),
    pubKeyY: bytesToBase64Url(credential.pubKeyY),
    challenge: bytesToBase64Url(credential.challenge),
    pathElements: credential.merklePath,
    pathIndices: credential.merklePathIndices,
  };
}

export function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
