/**
 * Vega proof strategy — the same WebAuthn + Merkle-membership statement as the Noir
 * strategy, proven with microsoft/vega-prover (vega/) in a module worker.
 *
 * The worker derives the prover key from the circuit (transparent setup) on init, so
 * calling init() early overlaps that work with the passkey prompt.
 */

import type { ProofStrategy, WebAuthnCredential, PirsonaProofResult } from './types';

export interface VegaTimings {
  wasmLoadMs: number;
  setupMs: number;
  /** The .wasm transfer as the worker saw it (null when resource timing is unavailable). */
  wasm?: { durationMs: number; transfer: number | null; body: number | null; cached: boolean } | null;
  /** When the wasm load and the setup began, wall-clock ms (worker timeOrigin + now). */
  wasmStart?: number;
  setupStart?: number;
}

export class VegaProofStrategy implements ProofStrategy {
  type = 'zk-webauthn-v2';
  /** Must match the circuit in vega/pkg/web (the worker's wasm); see server.js. */
  circuitVersion = 2;
  timings: VegaTimings | null = null;
  lastProveMs = 0;
  private worker: Worker | null = null;
  private nextId = 0;
  private pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
  private initPromise: Promise<void> | null = null;

  constructor(private workerUrl: string) {}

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
      this.initPromise = this.call({ type: 'init' }).then((t: VegaTimings) => {
        this.timings = t;
        console.log(`[pirsona] Vega prover ready (wasm ${t.wasmLoadMs}ms, setup ${t.setupMs}ms)`);
      });
      this.initPromise.catch(() => { this.initPromise = null; });
    }
    return this.initPromise;
  }

  async generateProof(credential: WebAuthnCredential): Promise<PirsonaProofResult> {
    await this.init();
    const inputs = {
      authenticatorData: bytesToBase64Url(credential.authenticatorData),
      clientDataJson: bytesToBase64Url(credential.clientDataJSON),
      signature: bytesToBase64Url(credential.signature),
      pubKeyX: bytesToBase64Url(credential.pubKeyX),
      pubKeyY: bytesToBase64Url(credential.pubKeyY),
      challenge: bytesToBase64Url(credential.challenge),
      pathElements: credential.merklePath,
      pathIndices: credential.merklePathIndices,
    };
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

export function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
